import { useEffect, useMemo, useRef, useState } from "react";
import { DitherCanvas } from "./DitherCanvas";
import { SettingsBackdrop } from "./SettingsBackdrop";
import {
  PixelHeadphones,
  PixelMic,
  PixelRefresh,
  PixelVolumeOff,
  PixelVolumeOn,
  PixelWindow,
} from "./PixelIcons";
import { PixelSwitch, ToggleRow } from "./PixelSwitch";
import { getMeter, subscribeMeters, useMeterFeed, useMeterStates } from "../lib/meters";
import { normalizeSearch } from "../lib/tauri";
import type {
  AudioSourceConfig,
  AudioSourceKind,
  DeviceConnectionState,
  DiscoveredAudioSource,
} from "../types/klopping";

interface AudioMixerPanelProps {
  configured: AudioSourceConfig[];
  discovered: DiscoveredAudioSource[];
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
      return "Output";
    case "deviceCapture":
      return "Mic";
    case "processLoopback":
      return "App";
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

/** Level bar for one source, moved directly so 25 updates a second never re-render the list. */
function LevelMeter({ id, silent }: { id: string; silent: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const draw = () => {
      const level = silent ? 0 : Math.min(1, getMeter(id)?.level ?? 0);
      if (!ref.current) return;
      ref.current.style.transform = `scaleX(${level})`;
      ref.current.dataset.zone = level >= 0.94 ? "clip" : level >= 0.78 ? "warn" : "normal";
    };
    draw();
    return subscribeMeters(draw);
  }, [id, silent]);
  return (
    <div className="vu-track" aria-hidden="true">
      <div ref={ref} className="vu-fill" />
    </div>
  );
}

interface MergedAudioItem {
  source: AudioSourceConfig;
  isDefault: boolean;
  connection: DeviceConnectionState;
}

export function AudioMixerPanel({
  configured,
  discovered,
  autoEnableOutputs,
  onToggleAutoEnableOutputs,
  onRefresh,
  onGainChange,
  onMuteToggle,
  onSourceToggle,
}: AudioMixerPanelProps) {
  const [filterText, setFilterText] = useState("");
  useMeterFeed();
  const meterStates = useMeterStates();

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
      const meterState = meterStates[source.id];
      let connection: DeviceConnectionState;
      if (source.enabled) {
        if (meterState) {
          connection = meterState;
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
  }, [configured, discovered, meterStates, filterText]);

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
                {activeCount} recording
                {offlineEnabledCount > 0 ? `, ${offlineEnabledCount} unplugged` : ""}
              </p>
            </div>
            <button type="button" className="stl-btn btn-secondary" onClick={onRefresh}>
              <PixelRefresh size={14} />
              <span>Scan</span>
            </button>
          </div>

          <section className="prefs-section" aria-label="Automatic audio routing">
            <div className="prefs-list">
              <ToggleRow
                label="Turn on new outputs automatically"
                hint="Adds headphones or speakers when they become the Windows default or start playing sound."
                on={autoEnableOutputs}
                onToggle={onToggleAutoEnableOutputs}
              />
            </div>
          </section>

          <section className="prefs-section" aria-labelledby="audio-mixer-heading">
            <div className="mixer-toolbar">
              <input
                type="search"
                className="studio-input"
                style={{ maxWidth: 320 }}
                placeholder="Search devices and apps"
                aria-label="Filter audio sources"
                value={filterText}
                onChange={(e) => setFilterText(e.target.value)}
              />
            </div>

            <div className="mixer-list">
              {mergedSources.length === 0 ? (
                <div className="rail-empty" style={{ border: 0 }}>
                  No devices or apps match.
                </div>
              ) : (
                mergedSources.map(({ source: src, isDefault, connection }) => {
                  const pct = Math.round(src.volume * 100);
                  const isOnline = connection === "connected";

                  return (
                    <div
                      key={src.id}
                      className="audio-strip"
                      data-enabled={src.enabled ? "true" : "false"}
                      data-connection={connection}
                    >
                      <PixelSwitch
                        on={src.enabled}
                        label={`Record ${src.name}`}
                        onToggle={(enabled) => onSourceToggle({ ...src, enabled })}
                      />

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
                                Default
                              </span>
                            )}
                            {connection === "reconnecting" && (
                              <span
                                className="tag-chip audio-status-chip"
                                data-status="reconnecting"
                                role="status"
                              >
                                <span className="status-pulse-dot" aria-hidden="true" />
                                Reconnecting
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
                                Unplugged
                              </span>
                            )}
                          </div>
                          <span
                            className="mono"
                            style={{
                              fontSize: 13,
                              fontWeight: 700,
                              color: src.muted
                                ? "var(--text-secondary)"
                                : pct > 100
                                  ? "var(--warning-text)"
                                  : "var(--text-secondary)",
                            }}
                          >
                            {src.muted ? "Muted" : `${pct}%`}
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
                              ? "Reconnecting…"
                              : "Unplugged. Records again when it is back."}
                          </div>
                        ) : (
                          <LevelMeter id={src.id} silent={!src.enabled || src.muted || !isOnline} />
                        )}
                      </div>

                      <button
                        type="button"
                        className={`stl-btn ${src.muted ? "btn-primary" : "btn-secondary"}`}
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
