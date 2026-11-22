import { useMemo, useState } from "react";
import {
  Headphones,
  Mic,
  AppWindow,
  Volume2,
  VolumeX,
  Plus,
  RefreshCw,
  Check,
} from "lucide-react";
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
      return "Desktop Audio";
    case "deviceCapture":
      return "Microphone";
    case "processLoopback":
      return "Per-App Audio";
  }
}

function KindIcon({ kind }: { kind: AudioSourceKind }) {
  switch (kind) {
    case "deviceRender":
      return <Headphones size={18} aria-hidden="true" />;
    case "deviceCapture":
      return <Mic size={18} aria-hidden="true" />;
    case "processLoopback":
      return <AppWindow size={18} aria-hidden="true" />;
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
    for (const c of configured) {
      byId.set(c.id, c);
    }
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
    <section
      className="apple-card stl-stagger"
      style={{ ["--stl-index" as string]: 0 }}
      aria-labelledby="audio-mixer-heading"
    >
      <div className="section-header">
        <div>
          <h1 id="audio-mixer-heading" className="section-title">
            Multi-Source Audio Mixer
          </h1>
          <p className="section-subtitle">
            Mix speakers, microphones, and individual Windows 11 apps (Game, Discord, Spotify) with
            per-source volume up to 200% boost and soft-clipping protection.
          </p>
        </div>
        <button type="button" className="stl-btn btn-secondary" onClick={onRefresh}>
          <RefreshCw size={16} aria-hidden="true" />
          <span>Scan Apps &amp; Devices</span>
        </button>
      </div>

      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          marginBottom: 16,
          flexWrap: "wrap",
        }}
      >
        <input
          type="search"
          className="apple-input"
          style={{ maxWidth: 320 }}
          placeholder="Filter devices or running apps..."
          aria-label="Filter audio sources"
          value={filterText}
          onChange={(e) => setFilterText(e.target.value)}
        />
        <span className="telemetry-chip">
          {activeCount} active {activeCount === 1 ? "track" : "tracks"} mixed to 48 kHz Stereo AAC
        </span>
      </div>

      <div className="mixer-list">
        {mergedSources.map((src, index) => {
          const pct = Math.round(src.volume * 100);
          const meter = meters[src.id];
          const level = src.enabled && !src.muted ? Math.min(1, meter?.level ?? 0) : 0;

          return (
            <div
              key={src.id}
              className="audio-strip stl-stagger"
              style={{ ["--stl-index" as string]: Math.min(index, 5) }}
              data-enabled={src.enabled ? "true" : "false"}
            >
              <button
                type="button"
                className="stl-btn"
                aria-pressed={src.enabled}
                aria-label={src.enabled ? `Stop recording ${src.name}` : `Record ${src.name}`}
                onClick={() => onSourceToggle({ ...src, enabled: !src.enabled })}
                style={{
                  padding: "0 14px",
                  background: src.enabled ? "var(--accent)" : "var(--surface-1)",
                  color: src.enabled ? "#ffffff" : "var(--text-primary)",
                }}
              >
                {src.enabled ? <Check size={16} aria-hidden="true" /> : <Plus size={16} aria-hidden="true" />}
                <span>{src.enabled ? "Recording" : "Include"}</span>
              </button>

              <div className="audio-strip-main">
                <div className="audio-strip-header">
                  <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                    <KindIcon kind={src.kind} />
                    <label
                      htmlFor={`slider-${src.id}`}
                      style={{
                        fontWeight: 650,
                        fontSize: 14.5,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {src.name}
                    </label>
                    <span className="audio-kind-pill">{kindLabel(src.kind)}</span>
                  </div>
                  <span
                    style={{
                      fontSize: 13.5,
                      fontWeight: 700,
                      fontVariantNumeric: "tabular-nums",
                      color: pct > 100 ? "var(--warning)" : "var(--text-primary)",
                    }}
                  >
                    {src.muted ? "Muted" : `${pct}%`}
                  </span>
                </div>

                {/* Native accessible range slider — modern-web-guidance: slider */}
                <input
                  id={`slider-${src.id}`}
                  type="range"
                  className="apple-slider"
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
                      ? "rgba(142, 142, 147, 0.4)"
                      : pct > 125
                        ? "var(--warning)"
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
                  <div className="vu-fill" style={{ transform: `scaleX(${level})` }} />
                </div>
              </div>

              <button
                type="button"
                className="stl-btn btn-secondary"
                aria-pressed={src.muted}
                aria-label={src.muted ? `Unmute ${src.name}` : `Mute ${src.name}`}
                onClick={() => onMuteToggle(src.id, !src.muted)}
                style={
                  src.muted
                    ? { color: "var(--danger)", borderColor: "rgba(255, 69, 58, 0.42)" }
                    : undefined
                }
              >
                {src.muted ? <VolumeX size={18} aria-hidden="true" /> : <Volume2 size={18} aria-hidden="true" />}
              </button>
            </div>
          );
        })}
      </div>
    </section>
  );
}
