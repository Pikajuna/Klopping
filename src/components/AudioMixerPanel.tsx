import { useMemo, useState } from "react";
import { buildAsciiMeter, DitherCanvas } from "./DitherCanvas";
import { SettingsBackdrop } from "./SettingsBackdrop";
import {
  PixelHeadphones,
  PixelMic,
  PixelRefresh,
  PixelVolumeOff,
  PixelVolumeOn,
  PixelWindow,
} from "./PixelIcons";
import { normalizeSearch } from "../lib/tauri";
import type {
  AudioMeterLevel,
  AudioSourceConfig,
  AudioSourceKind,
  DeviceConnectionState,
  DiscoveredAudioSource,
} from "../types/klopping";

interface AudioMixerPanelProps {
  configured: AudioSourceConfig[];
  discovered: DiscoveredAudioSource[];
  meters: Record<string, AudioMeterLevel>;
  autoEnableOutputs: boolean;
  onToggleAutoEnableOutputs: (enabled: boolean) => void;
  onRefresh: () => void;
  onGainChange: (id: string, volume: number) => void;
  onMuteToggle: (id: string, muted: boolean) => void;
  onSourceToggle: (source: AudioSourceConfig) => void;
}

function kindLabel(kind: AudioSourceKind): string {
  switch (kind) {
    case "deviceRender":
      return "DESKTOP";
    case "deviceCapture":
      return "MIC";
    case "processLoopback":
      return "APP";
  }
}

function KindIcon({ kind }: { kind: AudioSourceKind }) {
  switch (kind) {
    case "deviceRender":
      return <PixelHeadphones size={15} />;
    case "deviceCapture":
      return <PixelMic size={15} />;
    case "processLoopback":
      return <PixelWindow size={15} />;
  }
}

interface MergedAudioItem {
  source: AudioSourceConfig;
  isDefault: boolean;
  connection: DeviceConnectionState;
}

export function AudioMixerPanel({
  configured,
  discovered,
  meters,
  autoEnableOutputs,
  onToggleAutoEnableOutputs,
  onRefresh,
  onGainChange,
  onMuteToggle,
  onSourceToggle,
}: AudioMixerPanelProps) {
  const [filterText, setFilterText] = useState("");

  const { mergedSources, activeCount, offlineEnabledCount } = useMemo(() => {
    const discoveredById = new Map<string, DiscoveredAudioSource>();
    for (const d of discovered) discoveredById.set(d.id, d);

    const byId = new Map<string, AudioSourceConfig>();
    for (const c of configured) {
      const live = discoveredById.get(c.id);
      byId.set(c.id, live ? { ...c, name: live.name } : c);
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

    const items: MergedAudioItem[] = Array.from(byId.values()).map((source) => {
      const live = discoveredById.get(source.id);
      const meter = meters[source.id];
      let connection: DeviceConnectionState;
      if (source.enabled) {
        if (meter) {
          connection = meter.state;
        } else {
          connection = live ? "connected" : "disconnected";
        }
      } else {
        connection = live ? "connected" : "disconnected";
      }
      return {
        source,
        isDefault: Boolean(live?.isDefault),
        connection,
      };
    });

    const active = items.filter(
      (i) => i.source.enabled && !i.source.muted && i.connection === "connected",
    ).length;
    const offlineEnabled = items.filter(
      (i) => i.source.enabled && i.connection !== "connected",
    ).length;

    const q = normalizeSearch(filterText);
    const filtered = items
      .filter((item) => {
        if (!q) return true;
        const statusWords =
          item.connection === "disconnected"
            ? "offline disconnected"
            : item.connection === "reconnecting"
              ? "reconnecting"
              : "online connected";
        const defaultWord = item.isDefault ? "default" : "";
        return normalizeSearch(
          `${item.source.name} ${kindLabel(item.source.kind)} ${statusWords} ${defaultWord}`,
        ).includes(q);
      })
      .sort((a, b) => {
        // Priority: enabled+online -> enabled+offline -> disabled+online (default first) -> disabled+offline
        const rank = (x: MergedAudioItem) => {
          if (x.source.enabled && x.connection === "connected") return 0;
          if (x.source.enabled) return 1;
          if (x.connection === "connected" && x.isDefault) return 2;
          if (x.connection === "connected") return 3;
          return 4;
        };
        return rank(a) - rank(b) || a.source.name.localeCompare(b.source.name);
      });

    return {
      mergedSources: filtered,
      activeCount: active,
      offlineEnabledCount: offlineEnabled,
    };
  }, [configured, discovered, meters, filterText]);

  return (
    <div className="prefs-stage">
      <SettingsBackdrop variant="audio" />
      <div className="scroll-pane prefs-scroll">
        <div className="prefs-container">
          <div className="studio-banner">
            <DitherCanvas motif="scope" width={144} height={64} className="studio-banner-art" />
            <div className="studio-banner-body">
              <h1 id="audio-mixer-heading" className="studio-banner-title">
                Audio Mixer
              </h1>
              <p className="studio-banner-meta mono">
                [BUS] {activeCount} ACTIVE
                {offlineEnabledCount > 0 ? ` · ${offlineEnabledCount} OFFLINE` : ""} · 48 KHZ AAC ·{" "}
                {mergedSources.length} CHANNELS
              </p>
            </div>
            <button type="button" className="stl-btn btn-secondary" onClick={onRefresh}>
              <PixelRefresh size={14} />
              <span>Scan</span>
            </button>
          </div>

          <section className="prefs-section" aria-label="Automatic audio routing">
            <div className="prefs-list">
              <div className="pref-row">
                <div className="pref-label-group">
                  <span className="pref-label">Auto-Enable Active Outputs</span>
                  <span className="pref-hint">
                    Automatically enable headphones or speakers when set as Windows default or
                    playing sustained audio. Existing enabled devices stay on.
                  </span>
                </div>
                <button
                  type="button"
                  className={`stl-btn ${autoEnableOutputs ? "btn-primary" : "btn-secondary"}`}
                  aria-pressed={autoEnableOutputs}
                  aria-label="Auto-Enable Active Outputs"
                  onClick={() => onToggleAutoEnableOutputs(!autoEnableOutputs)}
                >
                  {autoEnableOutputs ? "[ON]" : "[OFF]"}
                </button>
              </div>
            </div>
          </section>

          <section className="prefs-section" aria-labelledby="audio-mixer-heading">
            <div className="mixer-toolbar">
              <input
                type="search"
                className="studio-input"
                style={{ maxWidth: 320 }}
                placeholder="Filter devices, status, or apps…"
                aria-label="Filter audio sources"
                value={filterText}
                onChange={(e) => setFilterText(e.target.value)}
              />
            </div>

            <div className="mixer-list">
              {mergedSources.length === 0 ? (
                <div className="rail-empty-ascii mono" style={{ border: 0 }}>
                  [ NO AUDIO CHANNELS MATCH FILTER ]
                </div>
              ) : (
                mergedSources.map(({ source: src, isDefault, connection }) => {
                  const pct = Math.round(src.volume * 100);
                  const meter = meters[src.id];
                  const isOnline = connection === "connected";
                  const level =
                    src.enabled && !src.muted && isOnline ? Math.min(1, meter?.level ?? 0) : 0;
                  const vuZone = level >= 0.94 ? "clip" : level >= 0.78 ? "warn" : "normal";
                  const asciiVu = buildAsciiMeter(level, 14);

                  return (
                    <div
                      key={src.id}
                      className="audio-strip"
                      data-enabled={src.enabled ? "true" : "false"}
                      data-connection={connection}
                    >
                      <button
                        type="button"
                        className={`stl-btn ${src.enabled ? "btn-primary" : "btn-secondary"}`}
                        aria-pressed={src.enabled}
                        aria-label={src.enabled ? `Disable ${src.name}` : `Enable ${src.name}`}
                        onClick={() => onSourceToggle({ ...src, enabled: !src.enabled })}
                      >
                        {src.enabled ? "[ON]" : "[OFF]"}
                      </button>

                      <div className="audio-strip-main">
                        <div className="audio-strip-header">
                          <div className="audio-strip-title-row">
                            <KindIcon kind={src.kind} />
                            <label htmlFor={`slider-${src.id}`} className="audio-strip-name">
                              {src.name}
                            </label>
                            <span className="tag-chip">{kindLabel(src.kind)}</span>
                            {isDefault && (
                              <span className="tag-chip audio-status-chip" data-status="default">
                                DEFAULT
                              </span>
                            )}
                            {connection === "reconnecting" && (
                              <span
                                className="tag-chip audio-status-chip"
                                data-status="reconnecting"
                                role="status"
                              >
                                <span className="status-pulse-dot" aria-hidden="true" />
                                RECONNECTING
                              </span>
                            )}
                            {connection === "disconnected" && (
                              <span
                                className="tag-chip audio-status-chip"
                                data-status="disconnected"
                                title={
                                  src.enabled
                                    ? "Device is unplugged or inactive — Klopping will reconnect automatically when it returns"
                                    : "Device is currently unplugged or inactive"
                                }
                              >
                                OFFLINE
                              </span>
                            )}
                          </div>
                          <span
                            className="mono"
                            style={{
                              fontSize: 11.5,
                              fontWeight: 700,
                              color: src.muted
                                ? "var(--danger)"
                                : pct > 100
                                  ? "var(--warning-text)"
                                  : "var(--text-secondary)",
                            }}
                          >
                            {src.muted ? "[MUTED]" : `${pct}%`}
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

                        {src.enabled && !isOnline ? (
                          <div className="audio-offline-note mono" role="status">
                            {connection === "reconnecting"
                              ? "[ RECONNECTING TO WINDOWS AUDIO… ]"
                              : "[ UNPLUGGED · WAITING FOR DEVICE TO RETURN ]"}
                          </div>
                        ) : (
                          <div className="vu-ascii-row" aria-hidden="true">
                            <span
                              className="vu-ascii-meter"
                              data-zone={vuZone}
                              data-idle={level <= 0.01 ? "true" : "false"}
                            >
                              [{asciiVu}]
                            </span>
                            <div className="vu-track">
                              <div
                                className="vu-fill"
                                data-zone={vuZone}
                                style={{ transform: `scaleX(${level})` }}
                              />
                            </div>
                          </div>
                        )}
                      </div>

                      <button
                        type="button"
                        className={`stl-btn ${src.muted ? "btn-destructive" : "btn-secondary"}`}
                        aria-pressed={src.muted}
                        aria-label={src.muted ? `Unmute ${src.name}` : `Mute ${src.name}`}
                        onClick={() => onMuteToggle(src.id, !src.muted)}
                      >
                        {src.muted ? <PixelVolumeOff size={15} /> : <PixelVolumeOn size={15} />}
                      </button>
                    </div>
                  );
                })
              )}
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
