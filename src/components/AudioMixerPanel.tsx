import { useMemo, useState } from "react";
import { Headphones, Mic, AppWindow, Volume2, VolumeX, RefreshCw } from "lucide-react";
import { normalizeSearch } from "../lib/tauri";
import type {
  AudioMeterLevel,
  AudioSourceConfig,
  AudioSourceKind,
  DiscoveredAudioSource,
} from "../types/klopping";

interface AudioMixerPanelProps {
  configured: AudioSourceConfig[];
  discovered: DiscoveredAudioSource[];
  meters: Record<string, AudioMeterLevel>;
  onRefresh: () => void;
  onGainChange: (id: string, volume: number) => void;
  onMuteToggle: (id: string, muted: boolean) => void;
  onSourceToggle: (source: AudioSourceConfig) => void;
}

function kindLabel(kind: AudioSourceKind): string {
  switch (kind) {
    case "deviceRender":
      return "Desktop";
    case "deviceCapture":
      return "Mic";
    case "processLoopback":
      return "App";
  }
}

function KindIcon({ kind }: { kind: AudioSourceKind }) {
  switch (kind) {
    case "deviceRender":
      return <Headphones size={15} aria-hidden="true" />;
    case "deviceCapture":
      return <Mic size={15} aria-hidden="true" />;
    case "processLoopback":
      return <AppWindow size={15} aria-hidden="true" />;
  }
}

export function AudioMixerPanel({
  configured,
  discovered,
  meters,
  onRefresh,
  onGainChange,
  onMuteToggle,
  onSourceToggle,
}: AudioMixerPanelProps) {
  const [filterText, setFilterText] = useState("");

  const mergedSources = useMemo(() => {
    const byId = new Map<string, AudioSourceConfig>();
    for (const c of configured) byId.set(c.id, c);
    for (const d of discovered) {
      if (!byId.has(d.id)) {
        byId.set(d.id, {
          id: d.id,
          kind: d.kind,
          name: d.name,
          processId: d.processId,
          enabled: false,
          volume: 1.0,
          muted: false,
        });
      }
    }
    const q = normalizeSearch(filterText);
    return Array.from(byId.values())
      .filter((s) => !q || normalizeSearch(`${s.name} ${kindLabel(s.kind)}`).includes(q))
      .sort((a, b) => Number(b.enabled) - Number(a.enabled) || a.name.localeCompare(b.name));
  }, [configured, discovered, filterText]);

  const activeCount = mergedSources.filter((s) => s.enabled && !s.muted).length;

  return (
    <div className="scroll-pane">
      <div className="prefs-container">
        <section className="prefs-section" aria-labelledby="audio-mixer-heading">
          <div className="prefs-section-head">
            <h1 id="audio-mixer-heading" className="prefs-section-title">
              Audio Mixer · {activeCount} active · 48 kHz AAC
            </h1>
            <button type="button" className="stl-btn btn-secondary" onClick={onRefresh}>
              <RefreshCw size={14} aria-hidden="true" />
              <span>Scan</span>
            </button>
          </div>

          <div className="mixer-toolbar">
            <input
              type="search"
              className="studio-input"
              style={{ maxWidth: 300 }}
              placeholder="Filter devices or apps…"
              aria-label="Filter audio sources"
              value={filterText}
              onChange={(e) => setFilterText(e.target.value)}
            />
          </div>

          <div className="mixer-list">
            {mergedSources.map((src) => {
              const pct = Math.round(src.volume * 100);
              const meter = meters[src.id];
              const level = src.enabled && !src.muted ? Math.min(1, meter?.level ?? 0) : 0;
              const vuZone = level >= 0.94 ? "clip" : level >= 0.78 ? "warn" : "normal";

              return (
                <div
                  key={src.id}
                  className="audio-strip"
                  data-enabled={src.enabled ? "true" : "false"}
                >
                  <button
                    type="button"
                    className={`stl-btn ${src.enabled ? "btn-primary" : "btn-secondary"}`}
                    aria-pressed={src.enabled}
                    aria-label={src.enabled ? `Disable ${src.name}` : `Enable ${src.name}`}
                    onClick={() => onSourceToggle({ ...src, enabled: !src.enabled })}
                  >
                    {src.enabled ? "Active" : "Off"}
                  </button>

                  <div className="audio-strip-main">
                    <div className="audio-strip-header">
                      <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                        <KindIcon kind={src.kind} />
                        <label
                          htmlFor={`slider-${src.id}`}
                          style={{
                            fontWeight: 600,
                            fontSize: 13,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {src.name}
                        </label>
                        <span className="tag-chip">{kindLabel(src.kind)}</span>
                      </div>
                      <span
                        className="mono"
                        style={{
                          fontSize: 12,
                          fontWeight: 600,
                          color: pct > 100 ? "var(--warning-text)" : "var(--text-secondary)",
                        }}
                      >
                        {src.muted ? "MUTED" : `${pct}%`}
                      </span>
                    </div>

                    <input
                      id={`slider-${src.id}`}
                      type="range"
                      className="studio-slider"
                      min={0}
                      max={200}
                      step={1}
                      value={pct}
                      aria-valuetext={src.muted ? "Muted" : `${pct} percent volume`}
                      style={{
                        ["--attr-min" as string]: 0,
                        ["--attr-max" as string]: 200,
                        ["--control-value" as string]: pct,
                        ["--slider-fill-color" as string]: src.muted
                          ? "var(--border-strong)"
                          : pct > 125
                            ? "var(--warning-text)"
                            : "var(--accent)",
                      }}
                      onChange={(e) => {
                        const nextVol = Number(e.target.value) / 100;
                        if (!src.enabled) {
                          onSourceToggle({ ...src, enabled: true, volume: nextVol });
                        } else {
                          onGainChange(src.id, nextVol);
                        }
                      }}
                    />

                    <div className="vu-track" aria-hidden="true">
                      <div
                        className="vu-fill"
                        data-zone={vuZone}
                        style={{ transform: `scaleX(${level})` }}
                      />
                    </div>
                  </div>

                  <button
                    type="button"
                    className={`stl-btn ${src.muted ? "btn-destructive" : "btn-secondary"}`}
                    aria-pressed={src.muted}
                    aria-label={src.muted ? `Unmute ${src.name}` : `Mute ${src.name}`}
                    onClick={() => onMuteToggle(src.id, !src.muted)}
                  >
                    {src.muted ? (
                      <VolumeX size={16} aria-hidden="true" />
                    ) : (
                      <Volume2 size={16} aria-hidden="true" />
                    )}
                  </button>
                </div>
              );
            })}
          </div>
        </section>
      </div>
    </div>
  );
}
