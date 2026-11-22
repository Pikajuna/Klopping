import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "./lib/tauri";
import { TitleBar, type StudioView } from "./components/TitleBar";
import { ReplayDock } from "./components/ReplayDock";
import { CaptureSourceCard } from "./components/CaptureSourceCard";
import { AudioMixerPanel } from "./components/AudioMixerPanel";
import { QualityPresetPanel } from "./components/QualityPresetPanel";
import { ClipLibraryView } from "./components/ClipLibraryView";
import { ToastOverlay } from "./components/ToastOverlay";
import type {
  AudioMeterLevel,
  AudioSourceConfig,
  CaptureSourcesPayload,
  CaptureTarget,
  ClipMetadata,
  DiscoveredAudioSource,
  KloppingConfig,
  PipelineStatus,
  ToastMessage,
} from "./types/klopping";

type ThemeMode = "dark" | "light";

function readInitialTheme(): ThemeMode {
  try {
    const stored = window.localStorage.getItem("color-scheme");
    if (stored === "light" || stored === "dark") {
      return stored;
    }
  } catch {
    // Ignore storage restrictions
  }
  return "dark";
}

function applyThemeToDocument(mode: ThemeMode) {
  const meta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]');
  if (meta) {
    meta.content = mode;
  }
  document.documentElement.dataset.theme = mode;
}

export default function App() {
  const [view, setView] = useState<StudioView>("clips");
  const [theme, setTheme] = useState<ThemeMode>(readInitialTheme);
  const [config, setConfig] = useState<KloppingConfig | null>(null);
  const [status, setStatus] = useState<PipelineStatus | null>(null);
  const [sources, setSources] = useState<CaptureSourcesPayload>({ monitors: [], windows: [] });
  const [audioDiscovered, setAudioDiscovered] = useState<DiscoveredAudioSource[]>([]);
  const [meters, setMeters] = useState<Record<string, AudioMeterLevel>>({});
  const [clips, setClips] = useState<ClipMetadata[]>([]);
  const [saveState, setSaveState] = useState<"idle" | "saving" | "saved" | "error">("idle");
  const [armBusy, setArmBusy] = useState(false);
  const [refreshingSources, setRefreshingSources] = useState(false);
  const [toasts, setToasts] = useState<ToastMessage[]>([]);

  const pushToast = useCallback((tone: ToastMessage["tone"], text: string) => {
    const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    setToasts((prev) => [...prev.slice(-3), { id, tone, text }]);
    window.setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, 3200);
  }, []);

  useEffect(() => {
    applyThemeToDocument(theme);
    try {
      window.localStorage.setItem("color-scheme", theme);
    } catch {
      // Theme still applies even when storage is unavailable
    }
  }, [theme]);

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === "color-scheme" && (event.newValue === "light" || event.newValue === "dark")) {
        setTheme(event.newValue);
      }
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, []);

  const loadAll = useCallback(async () => {
    try {
      const [cfg, st, cap, aud, clipList] = await Promise.all([
        api.getConfig(),
        api.getPipelineStatus(),
        api.listCaptureSources(),
        api.listAudioSources(),
        api.listClips(),
      ]);
      setConfig(cfg);
      setStatus(st);
      setSources(cap);
      setAudioDiscovered(aud);
      setClips(clipList);
    } catch (err) {
      pushToast("error", `Startup load error: ${String(err)}`);
    }
  }, [pushToast]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    (async () => {
      const u1 = await listen<AudioMeterLevel[]>("klopping://audio-meters", (ev) => {
        if (!active) return;
        const map: Record<string, AudioMeterLevel> = {};
        for (const m of ev.payload) map[m.id] = m;
        setMeters(map);
      });
      const u2 = await listen<PipelineStatus>("klopping://pipeline-status", (ev) => {
        if (active) setStatus(ev.payload);
      });
      const u3 = await listen<ClipMetadata>("klopping://clip-saved", (ev) => {
        if (!active) return;
        setClips((prev) => [ev.payload, ...prev.filter((c) => c.id !== ev.payload.id)]);
        setSaveState("saved");
        pushToast("success", `Saved ${ev.payload.fileName}`);
        window.setTimeout(() => setSaveState("idle"), 1600);
      });
      const u4 = await listen<string>("klopping://error", (ev) => {
        if (active) pushToast("error", ev.payload);
      });
      unlisteners.push(u1, u2, u3, u4);
    })();

    return () => {
      active = false;
      for (const u of unlisteners) u();
    };
  }, [pushToast]);

  const handleUpdateConfig = async (next: KloppingConfig): Promise<boolean> => {
    const prev = config;
    setConfig(next);
    try {
      const saved = await api.updateConfig(next);
      setConfig(saved);
      return true;
    } catch (err) {
      if (prev) setConfig(prev);
      pushToast("error", String(err));
      return false;
    }
  };

  const handleToggleArm = async () => {
    setArmBusy(true);
    try {
      const nextStatus = status?.running
        ? await api.stopReplayBuffer()
        : await api.startReplayBuffer();
      setStatus(nextStatus);
      pushToast(
        "info",
        nextStatus.running ? `Replay armed · ${nextStatus.encoderName}` : "Replay paused",
      );
    } catch (err) {
      pushToast("error", String(err));
    } finally {
      setArmBusy(false);
    }
  };

  const handleSaveClip = async () => {
    setSaveState("saving");
    try {
      await api.saveClip();
    } catch (err) {
      setSaveState("error");
      pushToast("error", String(err));
      window.setTimeout(() => setSaveState("idle"), 1200);
    }
  };

  const handleRefreshCapture = async () => {
    setRefreshingSources(true);
    try {
      const cap = await api.listCaptureSources();
      setSources(cap);
    } finally {
      setRefreshingSources(false);
    }
  };

  const handleSelectTarget = (target: CaptureTarget) => {
    if (!config) return;
    void handleUpdateConfig({ ...config, captureTarget: target });
  };

  const handleAttachHook = async (pid: number, exeName: string) => {
    if (!config) return;
    try {
      const msg = await api.attachGameHook(pid);
      pushToast("success", msg);
      await handleUpdateConfig({
        ...config,
        captureTarget: { kind: "gameHook", pid, exeName },
      });
    } catch (err) {
      pushToast("error", String(err));
    }
  };

  const handleGainChange = (id: string, volume: number) => {
    if (!config) return;
    setConfig({
      ...config,
      audioSources: config.audioSources.map((s) => (s.id === id ? { ...s, volume } : s)),
    });
    void api.setAudioSourceGain(id, volume);
  };

  const handleMuteToggle = (id: string, muted: boolean) => {
    if (!config) return;
    setConfig({
      ...config,
      audioSources: config.audioSources.map((s) => (s.id === id ? { ...s, muted } : s)),
    });
    void api.setAudioSourceMuted(id, muted);
  };

  const handleAudioToggle = async (source: AudioSourceConfig) => {
    if (!config) return;
    try {
      const updated = await api.setAudioSourceEnabled(source);
      setConfig({ ...config, audioSources: updated });
    } catch (err) {
      pushToast("error", String(err));
    }
  };

  const handlePickFolder = async () => {
    if (!config) return;
    const picked = await api.pickOutputDirectory(config.outputDir);
    if (picked) {
      await handleUpdateConfig({ ...config, outputDir: picked });
      const refreshed = await api.listClips();
      setClips(refreshed);
      pushToast("success", `Folder set to ${picked}`);
    }
  };

  const handleDeleteClip = async (clip: ClipMetadata) => {
    try {
      await api.deleteClip(clip.filePath);
      setClips((prev) => prev.filter((c) => c.id !== clip.id));
      pushToast("info", `Deleted ${clip.fileName}`);
    } catch (err) {
      pushToast("error", String(err));
    }
  };

  const activeAudioCount = config
    ? config.audioSources.filter((s) => s.enabled && !s.muted).length
    : 0;

  return (
    <div className="app-shell">
      <TitleBar
        view={view}
        clipCount={clips.length}
        activeAudioCount={activeAudioCount}
        theme={theme}
        onChangeView={(next) => {
          setView(next);
          if (next === "clips") {
            void api.listClips().then(setClips);
          }
        }}
        onToggleTheme={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
      />

      <main className="main-content">
        {config && view === "clips" && (
          <ClipLibraryView
            clips={clips}
            outputDir={config.outputDir}
            armed={Boolean(status?.running)}
            onToggleArm={() => void handleToggleArm()}
            onRefresh={() => void api.listClips().then(setClips)}
            onDelete={(c) => void handleDeleteClip(c)}
            onOpenFolder={() => void api.openOutputFolder()}
          />
        )}

        {config && view === "sources" && (
          <CaptureSourceCard
            config={config}
            sources={sources}
            refreshing={refreshingSources}
            onRefresh={() => void handleRefreshCapture()}
            onSelectTarget={handleSelectTarget}
            onToggleOverlay={(enabled) =>
              void handleUpdateConfig({ ...config, overlayEnabled: enabled })
            }
            onToggleHookMode={(enabled) =>
              void handleUpdateConfig({ ...config, hookModeEnabled: enabled })
            }
            onAttachHook={(pid, exeName) => void handleAttachHook(pid, exeName)}
          />
        )}

        {config && view === "audio" && (
          <AudioMixerPanel
            configured={config.audioSources}
            discovered={audioDiscovered}
            meters={meters}
            onRefresh={() => void api.listAudioSources().then(setAudioDiscovered)}
            onGainChange={handleGainChange}
            onMuteToggle={handleMuteToggle}
            onSourceToggle={(s) => void handleAudioToggle(s)}
          />
        )}

        {config && view === "settings" && (
          <QualityPresetPanel
            config={config}
            onUpdateConfig={handleUpdateConfig}
            onPickFolder={() => void handlePickFolder()}
            onOpenFolder={() => void api.openOutputFolder()}
          />
        )}
      </main>

      {config && (
        <ReplayDock
          config={config}
          status={status}
          saveState={saveState}
          armBusy={armBusy}
          onToggleArm={() => void handleToggleArm()}
          onSaveClip={() => void handleSaveClip()}
        />
      )}

      <ToastOverlay toasts={toasts} />
    </div>
  );
}
