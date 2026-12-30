import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "./lib/tauri";
import { clipTitle, reconcileClips } from "./lib/clips";
import type { ShareRequest } from "./components/ClipDialogs";
import { TitleBar, type StudioView } from "./components/TitleBar";
import { ReplayDock } from "./components/ReplayDock";
import { ReplayStatus } from "./components/ReplayStatus";
import { CaptureSourceCard } from "./components/CaptureSourceCard";
import { AudioMixerPanel } from "./components/AudioMixerPanel";
import { QualityPresetPanel } from "./components/QualityPresetPanel";
import { ClipLibraryView } from "./components/ClipLibraryView";
import { ToastOverlay } from "./components/ToastOverlay";
import type {
  AudioAutoEnabledPayload,
  AudioSourceConfig,
  CaptureSourcesPayload,
  CaptureTarget,
  ClipMetadata,
  DiscoveredAudioSource,
  KloppingConfig,
  PipelineStatus,
  ToastMessage,
  TrimClipOptions,
  UpdateInfo,
} from "./types/klopping";

type ThemeMode = "dark" | "light";

/** Time to undo a delete before the files go to the Recycle Bin. */
const UNDO_MS = 6000;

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
  const [clips, setClips] = useState<ClipMetadata[]>([]);
  const [clipsLoaded, setClipsLoaded] = useState(false);
  /** Deleted by the user but still undoable: hidden here, untouched on disk. */
  const [hiddenIds, setHiddenIds] = useState<ReadonlySet<string>>(new Set());
  const [saveState, setSaveState] = useState<"idle" | "saving" | "saved" | "error">("idle");
  const [armBusy, setArmBusy] = useState(false);
  const [refreshingSources, setRefreshingSources] = useState(false);
  const [toasts, setToasts] = useState<ToastMessage[]>([]);
  const saveResetTimerRef = useRef<number | null>(null);
  const lastHandledClipIdRef = useRef<string | null>(null);

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  /** Errors stay until dismissed; messages with a button stay long enough to use it. */
  const pushToast = useCallback(
    (tone: ToastMessage["tone"], text: string, action?: ToastMessage["action"]) => {
      const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      setToasts((prev) => [
        // A repeated error replaces its earlier copy instead of stacking up.
        ...prev.filter((t) => t.tone !== "error" || t.text !== text).slice(-3),
        { id, tone, text, action },
      ]);
      if (tone !== "error") {
        window.setTimeout(() => dismissToast(id), action ? UNDO_MS : 3200);
      }
    },
    [dismissToast],
  );

  const refreshClips = useCallback(async () => {
    try {
      const list = await api.listClips();
      setClips((prev) => reconcileClips(prev, list));
      setClipsLoaded(true);
      const secs = await api.probeClipDurations();
      setClips((prev) =>
        reconcileClips(
          prev,
          prev.map((c) => (secs[c.id] ? { ...c, durationHintSecs: secs[c.id] } : c)),
        ),
      );
    } catch (err) {
      setClipsLoaded(true);
      pushToast("error", `Could not list clips: ${String(err)}`);
    }
  }, [pushToast]);

  const scheduleSaveStateReset = useCallback((delayMs: number) => {
    if (saveResetTimerRef.current !== null) {
      window.clearTimeout(saveResetTimerRef.current);
    }
    saveResetTimerRef.current = window.setTimeout(() => {
      saveResetTimerRef.current = null;
      setSaveState("idle");
    }, delayMs);
  }, []);

  const handleClipSavedResult = useCallback(
    (clip: ClipMetadata) => {
      if (lastHandledClipIdRef.current === clip.id) {
        setSaveState("saved");
        scheduleSaveStateReset(1600);
        return;
      }
      lastHandledClipIdRef.current = clip.id;
      setClips((prev) => [clip, ...prev.filter((c) => c.id !== clip.id)]);
      setSaveState("saved");
      pushToast("success", `Saved ${clipTitle(clip)}`);
      scheduleSaveStateReset(1600);
    },
    [pushToast, scheduleSaveStateReset],
  );

  useEffect(() => {
    return () => {
      if (saveResetTimerRef.current !== null) {
        window.clearTimeout(saveResetTimerRef.current);
      }
    };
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
    const failed = (err: unknown) => pushToast("error", `Startup problem: ${String(err)}`);
    // Each part shows as soon as it is ready; a big clips folder does not hold up the rest.
    void refreshClips();
    void api.listCaptureSources().then(setSources).catch(failed);
    void api.listAudioSources().then(setAudioDiscovered).catch(failed);
    try {
      const [cfg, st] = await Promise.all([api.getConfig(), api.getPipelineStatus()]);
      setConfig(cfg);
      setStatus(st);
      const warning = await api.takeStartupWarning();
      if (warning) pushToast("error", warning);
    } catch (err) {
      failed(err);
    }
  }, [pushToast, refreshClips]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    (async () => {
      const u2 = await listen<PipelineStatus>("klopping://pipeline-status", (ev) => {
        if (active) setStatus(ev.payload);
      });
      const u3 = await listen<ClipMetadata>("klopping://clip-saved", (ev) => {
        if (!active) return;
        handleClipSavedResult(ev.payload);
      });
      const u4 = await listen<string>("klopping://error", (ev) => {
        if (!active) return;
        setSaveState((prev) => (prev === "saving" ? "error" : prev));
        scheduleSaveStateReset(1200);
        pushToast("error", ev.payload);
      });
      const u5 = await listen<string[]>("klopping://clips-cleaned", (ev) => {
        if (!active) return;
        const removed = new Set(ev.payload);
        setClips((prev) => prev.filter((c) => !removed.has(c.fileName)));
        pushToast(
          "info",
          `Storage limit: removed ${ev.payload.length} old clip${ev.payload.length === 1 ? "" : "s"}`,
        );
      });
      const u6 = await listen<UpdateInfo>("klopping://update-available", (ev) => {
        if (!active) return;
        pushToast("info", `Klopping ${ev.payload.version} is available. Install it from Settings › Updates.`);
      });
      const u7 = await listen<DiscoveredAudioSource[]>("klopping://audio-sources-changed", (ev) => {
        if (!active) return;
        setAudioDiscovered(ev.payload);
      });
      const u8 = await listen<AudioAutoEnabledPayload>("klopping://audio-auto-enabled", (ev) => {
        if (!active) return;
        setConfig((prev) => (prev ? { ...prev, audioSources: ev.payload.audioSources } : prev));
        const why =
          ev.payload.reason === "windowsDefault" ? "Windows default" : "active audio";
        pushToast("info", `Auto-enabled ${ev.payload.source.name} (${why})`);
      });
      unlisteners.push(u2, u3, u4, u5, u6, u7, u8);
    })();

    return () => {
      active = false;
      for (const u of unlisteners) u();
    };
  }, [handleClipSavedResult, pushToast, scheduleSaveStateReset]);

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
        nextStatus.running ? "Replay is on" : "Replay is off",
      );
    } catch (err) {
      pushToast("error", String(err));
    } finally {
      setArmBusy(false);
    }
  };

  const handleSaveClip = async () => {
    if (saveResetTimerRef.current !== null) {
      window.clearTimeout(saveResetTimerRef.current);
      saveResetTimerRef.current = null;
    }
    setSaveState("saving");
    try {
      const clip = await api.saveClip();
      handleClipSavedResult(clip);
    } catch (err) {
      setSaveState("error");
      pushToast("error", String(err));
      scheduleSaveStateReset(1200);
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

  /** Hide clips now and move them to the Recycle Bin once the time to undo has passed. */
  const deleteClips = useCallback(
    (list: ClipMetadata[], message?: string) => {
      const ids = list.map((c) => c.id);
      const setHidden = (hide: boolean) =>
        setHiddenIds((prev) => {
          const next = new Set(prev);
          for (const id of ids) {
            if (hide) next.add(id);
            else next.delete(id);
          }
          return next;
        });
      setHidden(true);

      const timer = window.setTimeout(async () => {
        const deleted = new Set<string>();
        for (const clip of list) {
          try {
            await api.deleteClip(clip.filePath);
            deleted.add(clip.id);
          } catch (err) {
            pushToast("error", `${clipTitle(clip)}: ${String(err)}`);
          }
        }
        setClips((prev) => prev.filter((c) => !deleted.has(c.id)));
        setHidden(false);
      }, UNDO_MS);

      pushToast(
        "info",
        message ?? (list.length === 1 ? `Deleted ${clipTitle(list[0])}` : `Deleted ${list.length} clips`),
        {
          label: "Undo",
          run: () => {
            window.clearTimeout(timer);
            setHidden(false);
          },
        },
      );
    },
    [pushToast],
  );

  const addClip = useCallback((clip: ClipMetadata) => {
    setClips((prev) => [clip, ...prev.filter((c) => c.id !== clip.id)]);
  }, []);

  const handleFavorite = useCallback(
    (list: ClipMetadata[], favorite: boolean) => {
      const mark = (ids: Set<string>, value: boolean) =>
        setClips((prev) => prev.map((c) => (ids.has(c.id) ? { ...c, favorite: value } : c)));
      mark(new Set(list.map((c) => c.id)), favorite);
      for (const clip of list) {
        api.setClipFavorite(clip.filePath, favorite).catch((err) => {
          mark(new Set([clip.id]), !favorite);
          pushToast("error", `Could not update favorite: ${String(err)}`);
        });
      }
    },
    [pushToast],
  );

  const handleRename = useCallback(
    async (clip: ClipMetadata, title: string) => {
      try {
        const stored = await api.setClipTitle(clip.filePath, title);
        setClips((prev) => prev.map((c) => (c.id === clip.id ? { ...c, title: stored } : c)));
      } catch (err) {
        pushToast("error", `Could not rename the clip: ${String(err)}`);
      }
    },
    [pushToast],
  );

  const handleTrimClip = useCallback(
    async (
      clip: ClipMetadata,
      startSecs: number,
      endSecs: number,
      options: TrimClipOptions,
    ): Promise<ClipMetadata | null> => {
      try {
        const trimmed = await api.trimClip(clip.filePath, startSecs, endSecs, options.audioMix);
        addClip(trimmed);
        if (options.deleteOriginal) {
          if (clip.favorite) handleFavorite([trimmed], true);
          deleteClips([clip], "Saved new clip, deleted original");
        } else {
          pushToast("success", "Saved new clip");
        }
        return trimmed;
      } catch (err) {
        pushToast("error", String(err));
        return null;
      }
    },
    [addClip, deleteClips, handleFavorite, pushToast],
  );

  const handleShare = useCallback(
    async (request: ShareRequest, maxMb: number): Promise<boolean> => {
      try {
        const made = await api.exportClipForSharing(
          request.clip.filePath,
          request.startSecs,
          request.endSecs,
          maxMb,
        );
        addClip(made);
        pushToast("success", "Copy is ready to share", {
          label: "Show file",
          run: () => void api.revealClipInExplorer(made.filePath),
        });
        return true;
      } catch (err) {
        pushToast("error", String(err));
        return false;
      }
    },
    [addClip, pushToast],
  );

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
      await refreshClips();
      pushToast("success", `Folder set to ${picked}`);
    }
  };

  const visibleClips = useMemo(
    () => (hiddenIds.size === 0 ? clips : clips.filter((c) => !hiddenIds.has(c.id))),
    [clips, hiddenIds],
  );

  // The clip view is memoized; give it handlers that never change.
  const toggleArmRef = useRef(handleToggleArm);
  toggleArmRef.current = handleToggleArm;
  const toggleArm = useCallback(() => void toggleArmRef.current(), []);
  const refresh = useCallback(() => void refreshClips(), [refreshClips]);
  const openFolder = useCallback(() => void api.openOutputFolder(), []);
  const renameClip = useCallback(
    (clip: ClipMetadata, title: string) => void handleRename(clip, title),
    [handleRename],
  );
  const removeClips = useCallback((list: ClipMetadata[]) => deleteClips(list), [deleteClips]);

  return (
    <div className="app-shell" data-view={view}>
      <TitleBar
        view={view}
        theme={theme}
        onChangeView={(next) => {
          setView(next);
          if (next === "clips") {
            refresh();
          } else if (next === "audio") {
            void api.listAudioSources().then(setAudioDiscovered);
          }
        }}
        onToggleTheme={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
      >
        {config && (
          <ReplayStatus
            config={config}
            status={status}
            armBusy={armBusy}
            onToggleArm={() => void handleToggleArm()}
          />
        )}
      </TitleBar>

      <main className="main-content">
        {config && view === "clips" && (
          <ClipLibraryView
            clips={visibleClips}
            loading={!clipsLoaded}
            armed={Boolean(status?.running)}
            hotkey={config.clipHotkey}
            replaySecs={config.replayDurationSecs}
            onToggleArm={toggleArm}
            onRefresh={refresh}
            onDelete={removeClips}
            onRename={renameClip}
            onFavorite={handleFavorite}
            onOpenFolder={openFolder}
            onTrim={handleTrimClip}
            onShare={handleShare}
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
          />
        )}

        {config && view === "audio" && (
          <AudioMixerPanel
            configured={config.audioSources}
            discovered={audioDiscovered}
            autoEnableOutputs={config.autoEnableAudioOutputs}
            onToggleAutoEnableOutputs={(enabled) =>
              void handleUpdateConfig({ ...config, autoEnableAudioOutputs: enabled })
            }
            onRefresh={() => void api.listAudioSources().then(setAudioDiscovered)}
            onGainChange={handleGainChange}
            onMuteToggle={handleMuteToggle}
            onSourceToggle={(s) => void handleAudioToggle(s)}
          />
        )}

        {config && view === "settings" && (
          <QualityPresetPanel
            config={config}
            monitors={sources.monitors}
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
          floating={view === "clips"}
          onSaveClip={() => void handleSaveClip()}
        />
      )}

      <ToastOverlay toasts={toasts} onDismiss={dismissToast} />
    </div>
  );
}
