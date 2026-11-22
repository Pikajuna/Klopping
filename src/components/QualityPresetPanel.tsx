import { useEffect, useState } from "react";
import { DitherCanvas } from "./DitherCanvas";
import { SettingsBackdrop } from "./SettingsBackdrop";
import { PixelFolder } from "./PixelIcons";
import { HotkeyRecorder } from "./HotkeyRecorder";
import { formatDurationCompact, parseDurationSecs } from "../lib/tauri";
import type {
  KloppingConfig,
  QualityPreset,
  VideoCodec,
  VideoContainer,
} from "../types/klopping";

interface QualityPresetPanelProps {
  config: KloppingConfig;
  onUpdateConfig: (next: KloppingConfig) => Promise<boolean>;
  onPickFolder: () => void;
  onOpenFolder: () => void;
}

const PRESETS: Array<{ preset: QualityPreset; label: string; dims: string; baseMbps: number }> = [
  { preset: { type: "hd720" }, label: "720p", dims: "1280x720", baseMbps: 10 },
  { preset: { type: "fullHd1080" }, label: "1080p", dims: "1920x1080", baseMbps: 20 },
  { preset: { type: "qhd2k" }, label: "2K", dims: "2560x1440", baseMbps: 36 },
  { preset: { type: "uhd4k" }, label: "4K", dims: "3840x2160", baseMbps: 60 },
  { preset: { type: "native" }, label: "Native", dims: "Source", baseMbps: 36 },
];

const FPS_OPTIONS = [30, 60, 120, 144];
const CONTAINERS: Array<{ value: VideoContainer; label: string; note: string }> = [
  { value: "mp4", label: "MP4", note: "Universal" },
  { value: "mkv", label: "MKV", note: "Matroska" },
  { value: "mov", label: "MOV", note: "QuickTime" },
];
const DURATION_OPTIONS = [
  { secs: 15, label: "15s" },
  { secs: 30, label: "30s" },
  { secs: 60, label: "1m" },
  { secs: 120, label: "2m" },
  { secs: 300, label: "5m" },
  { secs: 600, label: "10m" },
];

function calcAutoMbps(presetType: QualityPreset["type"], fps: number): number {
  const base = PRESETS.find((p) => p.preset.type === presetType)?.baseMbps ?? 20;
  const factor = fps <= 35 ? 0.72 : fps <= 65 ? 1.0 : fps <= 125 ? 1.45 : 1.65;
  return Math.round(base * factor);
}

export function QualityPresetPanel({
  config,
  onUpdateConfig,
  onPickFolder,
  onOpenFolder,
}: QualityPresetPanelProps) {
  const activePreset = PRESETS.find((p) => p.preset.type === config.qualityPreset.type);
  const autoMbps = calcAutoMbps(config.qualityPreset.type, config.fps);
  const currentContainer: VideoContainer = config.container ?? "mp4";
  const mbpsDisplay = config.customBitrateKbps
    ? `${Math.round(config.customBitrateKbps / 1000)} MBPS`
    : `${autoMbps} MBPS AUTO`;
  const isPresetDuration = DURATION_OPTIONS.some((d) => d.secs === config.replayDurationSecs);
  const [customDurationText, setCustomDurationText] = useState(
    isPresetDuration ? "" : formatDurationCompact(config.replayDurationSecs),
  );
  const [customDurationError, setCustomDurationError] = useState(false);

  useEffect(() => {
    const matchesPreset = DURATION_OPTIONS.some((d) => d.secs === config.replayDurationSecs);
    setCustomDurationText(matchesPreset ? "" : formatDurationCompact(config.replayDurationSecs));
    setCustomDurationError(false);
  }, [config.replayDurationSecs]);

  const commitCustomDuration = () => {
    const trimmed = customDurationText.trim();
    if (!trimmed) {
      setCustomDurationError(false);
      return;
    }
    const parsed = parseDurationSecs(trimmed);
    if (parsed === null) {
      setCustomDurationError(true);
      return;
    }
    setCustomDurationError(false);
    setCustomDurationText(
      DURATION_OPTIONS.some((d) => d.secs === parsed) ? "" : formatDurationCompact(parsed),
    );
    if (parsed !== config.replayDurationSecs) {
      void onUpdateConfig({ ...config, replayDurationSecs: parsed });
    }
  };

  return (
    <div className="prefs-stage">
      <SettingsBackdrop variant="settings" />
      <div className="scroll-pane prefs-scroll">
        <div className="prefs-container">
        <div className="studio-banner">
          <DitherCanvas motif="emblem" width={144} height={64} className="studio-banner-art" />
          <div className="studio-banner-body">
            <h1 id="video-settings-heading" className="studio-banner-title">
              Encoder &amp; Storage
            </h1>
            <p className="studio-banner-meta mono">
              [SPEC] {(activePreset?.label ?? "CUSTOM").toUpperCase()} · {config.fps}FPS ·{" "}
              {config.codec === "hevc" ? "HEVC" : "H.264"}/{currentContainer.toUpperCase()} ·{" "}
              {mbpsDisplay}
            </p>
          </div>
          <span className="tag-chip">{formatDurationCompact(config.replayDurationSecs).toUpperCase()} BUF</span>
        </div>

        <section className="prefs-section" aria-labelledby="video-settings-heading">
          <div className="prefs-section-head">
            <h2 className="prefs-section-title">Video</h2>
          </div>

          <div className="prefs-list">
            <div className="pref-row">
              <div className="pref-label-group">
                <span className="pref-label">Resolution</span>
                <span className="pref-hint mono">
                  {activePreset?.dims ?? "Custom"} ·{" "}
                  {config.customBitrateKbps
                    ? `${Math.round(config.customBitrateKbps / 1000)} Mbps`
                    : `${autoMbps} Mbps auto`}
                </span>
              </div>
              <div className="segmented" role="group" aria-label="Resolution">
                {PRESETS.map((item) => (
                  <button
                    key={item.preset.type}
                    type="button"
                    className="stl-btn seg-btn"
                    aria-pressed={config.qualityPreset.type === item.preset.type}
                    onClick={() => onUpdateConfig({ ...config, qualityPreset: item.preset })}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="pref-row">
              <div className="pref-label-group">
                <span className="pref-label">Framerate</span>
              </div>
              <div className="segmented" role="group" aria-label="Framerate">
                {FPS_OPTIONS.map((fps) => (
                  <button
                    key={fps}
                    type="button"
                    className="stl-btn seg-btn mono"
                    aria-pressed={config.fps === fps}
                    onClick={() => onUpdateConfig({ ...config, fps })}
                  >
                    {fps}
                  </button>
                ))}
              </div>
            </div>

            <div className="pref-row">
              <div className="pref-label-group">
                <span className="pref-label">Format</span>
                <span className="pref-hint">
                  {CONTAINERS.find((c) => c.value === currentContainer)?.note}
                </span>
              </div>
              <div className="segmented" role="group" aria-label="Video container format">
                {CONTAINERS.map((c) => (
                  <button
                    key={c.value}
                    type="button"
                    className="stl-btn seg-btn mono"
                    aria-pressed={currentContainer === c.value}
                    onClick={() => onUpdateConfig({ ...config, container: c.value })}
                  >
                    {c.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="pref-row">
              <div className="pref-label-group">
                <span className="pref-label">Codec</span>
                <span className="pref-hint">BT.709 Peak VBR</span>
              </div>
              <div className="segmented" role="group" aria-label="Video codec">
                {(["h264", "hevc"] as VideoCodec[]).map((codec) => (
                  <button
                    key={codec}
                    type="button"
                    className="stl-btn seg-btn mono"
                    aria-pressed={config.codec === codec}
                    onClick={() => onUpdateConfig({ ...config, codec })}
                  >
                    {codec === "h264" ? "H.264" : "HEVC"}
                  </button>
                ))}
              </div>
            </div>

            <div className="pref-row">
              <div className="pref-label-group">
                <label htmlFor="custom-bitrate" className="pref-label">
                  Bitrate (Mbps)
                </label>
                <span className="pref-hint">Blank uses preset auto ({autoMbps} Mbps)</span>
              </div>
              <input
                id="custom-bitrate"
                type="number"
                min={2}
                max={150}
                className="studio-input mono"
                style={{ width: 140 }}
                placeholder={`Auto (${autoMbps})`}
                value={config.customBitrateKbps ? Math.round(config.customBitrateKbps / 1000) : ""}
                onChange={(e) => {
                  const raw = e.target.value.trim();
                  onUpdateConfig({
                    ...config,
                    customBitrateKbps: raw ? Number(raw) * 1000 : null,
                  });
                }}
              />
            </div>
          </div>
        </section>

        <section className="prefs-section" aria-labelledby="storage-settings-heading">
          <div className="prefs-section-head">
            <h2 id="storage-settings-heading" className="prefs-section-title">
              Replay &amp; Storage
            </h2>
          </div>

          <div className="prefs-list">
            <div className="pref-row">
              <div className="pref-label-group">
                <label htmlFor="custom-duration-input" className="pref-label">
                  Buffer Length
                </label>
                <span className="pref-hint mono">
                  Active: {formatDurationCompact(config.replayDurationSecs)} · Custom: 45s, 7m, 2:30 (5s–30m)
                </span>
              </div>
              <div className="duration-controls">
                <div className="segmented" role="group" aria-label="Replay buffer length">
                  {DURATION_OPTIONS.map((d) => (
                    <button
                      key={d.secs}
                      type="button"
                      className="stl-btn seg-btn mono"
                      aria-pressed={config.replayDurationSecs === d.secs}
                      onClick={() => onUpdateConfig({ ...config, replayDurationSecs: d.secs })}
                    >
                      {d.label}
                    </button>
                  ))}
                </div>
                <form
                  className="custom-duration-form"
                  onSubmit={(e) => {
                    e.preventDefault();
                    commitCustomDuration();
                  }}
                >
                  <input
                    id="custom-duration-input"
                    type="text"
                    inputMode="text"
                    className="studio-input mono custom-duration-input"
                    data-state={customDurationError ? "error" : undefined}
                    aria-invalid={customDurationError || undefined}
                    aria-label="Custom replay buffer length"
                    placeholder="Custom…"
                    value={customDurationText}
                    onChange={(e) => {
                      setCustomDurationText(e.target.value);
                      if (customDurationError) setCustomDurationError(false);
                    }}
                    onBlur={commitCustomDuration}
                  />
                  <button type="submit" className="stl-btn btn-secondary custom-duration-btn">
                    Set
                  </button>
                </form>
              </div>
            </div>

            <div className="pref-row">
              <div className="pref-label-group">
                <label htmlFor="clip-hotkey-btn" className="pref-label">
                  Save Hotkey
                </label>
                <span id="clip-hotkey-hint" className="pref-hint">
                  Click and press any key or combination (Esc cancels)
                </span>
              </div>
              <HotkeyRecorder
                id="clip-hotkey-btn"
                describedBy="clip-hotkey-hint"
                value={config.clipHotkey}
                onCommit={(nextHotkey) =>
                  onUpdateConfig({ ...config, clipHotkey: nextHotkey })
                }
              />
            </div>

            <div className="pref-row">
              <div className="pref-label-group" style={{ flex: "1 1 220px" }}>
                <label htmlFor="output-dir-input" className="pref-label">
                  Save Folder
                </label>
              </div>
              <div style={{ display: "flex", gap: 8, flex: "2 1 320px", alignItems: "center" }}>
                <input
                  id="output-dir-input"
                  type="text"
                  className="studio-input mono"
                  value={config.outputDir}
                  onChange={(e) => onUpdateConfig({ ...config, outputDir: e.target.value })}
                />
                <button type="button" className="stl-btn btn-secondary" onClick={onPickFolder}>
                  <PixelFolder size={14} />
                  <span>Browse</span>
                </button>
                <button type="button" className="stl-btn btn-secondary" onClick={onOpenFolder}>
                  <span>Open</span>
                </button>
              </div>
            </div>
          </div>
        </section>
      </div>
      </div>
    </div>
  );
}
