import { useEffect, useRef, useState } from "react";
import { DitherCanvas } from "./DitherCanvas";
import { SettingsBackdrop } from "./SettingsBackdrop";
import { PixelFolder } from "./PixelIcons";
import { ToggleRow } from "./PixelSwitch";
import { HotkeyRecorder } from "./HotkeyRecorder";
import { UpdatesRow } from "./UpdatesRow";
import {
  api,
  formatBytes,
  formatDurationCompact,
  MAX_FPS,
  MIN_FPS,
  parseCustomFps,
  parseDurationSecs,
} from "../lib/tauri";
import type {
  BufferStorage,
  ClipQuality,
  EncoderSupport,
  KloppingConfig,
  MonitorInfo,
  QualityPreset,
  VideoCodec,
  VideoContainer,
} from "../types/klopping";

interface QualityPresetPanelProps {
  config: KloppingConfig;
  monitors: MonitorInfo[];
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

/** Bitrate levels; factors match the backend's ClipQuality. */
const QUALITIES: Array<{ value: ClipQuality; label: string; note: string; factor: number }> = [
  { value: "compact", label: "Compact", note: "Small files, softer in fast motion", factor: 0.6 },
  { value: "balanced", label: "Balanced", note: "Good quality at a moderate size", factor: 1 },
  { value: "high", label: "High", note: "Cleaner fast motion", factor: 1.6 },
  { value: "maximum", label: "Max", note: "Best for editing, large files", factor: 2.4 },
];
const DEFAULT_QUALITY: ClipQuality = "balanced";
const MAX_MBPS = 150;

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

const LARGE_BUFFER_BYTES = 4 * 1024 * 1024 * 1024;
/** Matches the backend: Auto storage moves buffers above this size to disk. */
const AUTO_DISK_BUFFER_BYTES = 2 * 1024 * 1024 * 1024;

const CODECS: Array<{ value: VideoCodec; label: string; note: string }> = [
  { value: "h264", label: "H.264", note: "Plays everywhere" },
  { value: "hevc", label: "HEVC", note: "Smaller files, needs HEVC support to play" },
  { value: "av1", label: "AV1", note: "~30% smaller at the same quality" },
];
const STORAGE_OPTIONS: Array<{ value: BufferStorage; label: string; note: string }> = [
  { value: "auto", label: "Auto", note: "RAM for short buffers, disk once it would pass 2 GB" },
  { value: "memory", label: "RAM", note: "Fastest; uses memory for the whole buffer" },
  { value: "disk", label: "Disk", note: "Temporary files; Windows keeps what fits in RAM" },
];

/** Pixels per second above which many GPUs' video encoders fall behind (about 4K at 80 fps). */
const HEAVY_PIXELS_PER_SEC = 3840 * 2160 * 80;

const PRESET_SIZES: Partial<Record<QualityPreset["type"], { width: number; height: number }>> = {
  hd720: { width: 1280, height: 720 },
  fullHd1080: { width: 1920, height: 1080 },
  qhd2k: { width: 2560, height: 1440 },
  uhd4k: { width: 3840, height: 2160 },
};

/** The display being captured; for windows and games, the largest one they could be on. */
function sourceDisplay(config: KloppingConfig, monitors: MonitorInfo[]): MonitorInfo | undefined {
  const target = config.captureTarget;
  if (target.kind === "monitor") return monitors.find((m) => m.index === target.index);
  return [...monitors].sort((a, b) => b.width * b.height - a.width * a.height)[0];
}

function codecLabel(codec: VideoCodec): string {
  return CODECS.find((c) => c.value === codec)?.label ?? "H.264";
}

/** Which codecs this PC can encode in hardware (null while unknown). */
function useEncoderSupport(): EncoderSupport | null {
  const [support, setSupport] = useState<EncoderSupport | null>(null);
  useEffect(() => {
    let live = true;
    api
      .getEncoderSupport()
      .then((s) => live && setSupport(s))
      .catch(() => live && setSupport(null));
    return () => {
      live = false;
    };
  }, []);
  return support;
}

/** Ask the backend how big the replay buffer will get with this config. */
function useBufferEstimate(config: KloppingConfig): number | null {
  const [bytes, setBytes] = useState<number | null>(null);
  const key = JSON.stringify([
    config.qualityPreset,
    config.fps,
    config.codec,
    config.clipQuality,
    config.customBitrateKbps,
    config.replayDurationSecs,
    config.audioSources.filter((s) => s.enabled).length,
  ]);
  useEffect(() => {
    let live = true;
    const t = window.setTimeout(() => {
      api
        .estimateBufferMemory(config)
        .then((b) => live && setBytes(b))
        .catch(() => live && setBytes(null));
    }, 150);
    return () => {
      live = false;
      window.clearTimeout(t);
    };
  }, [key]);
  return bytes;
}

function calcAutoMbps(
  presetType: QualityPreset["type"],
  fps: number,
  codec: VideoCodec,
  qualityFactor: number,
  display: MonitorInfo | undefined,
): number {
  let base = PRESETS.find((p) => p.preset.type === presetType)?.baseMbps ?? 20;
  if (presetType === "native" && display) {
    // Native follows the source's size (matches the backend).
    const pixels = display.width * display.height;
    base =
      pixels >= 3840 * 2160 ? 60 : pixels >= 2560 * 1440 ? 36 : pixels >= 1920 * 1080 ? 20 : 12;
  }
  const factor =
    fps <= 35 ? 0.72 : fps <= 65 ? 1.0 : fps <= 125 ? 1.45 : fps <= 155 ? 1.65 : 1.9;
  // AV1 reaches the same quality with less bitrate (matches the backend's codec factor).
  const codecFactor = codec === "av1" ? 0.7 : 1.0;
  return Math.min(MAX_MBPS, Math.round(base * factor * codecFactor * qualityFactor));
}

export function QualityPresetPanel({
  config,
  monitors,
  onUpdateConfig,
  onPickFolder,
  onOpenFolder,
}: QualityPresetPanelProps) {
  const activePreset = PRESETS.find((p) => p.preset.type === config.qualityPreset.type);
  const encoderSupport = useEncoderSupport();
  const display = sourceDisplay(config, monitors);
  const quality =
    QUALITIES.find((q) => q.value === config.clipQuality) ??
    QUALITIES.find((q) => q.value === DEFAULT_QUALITY)!;
  const autoMbps = calcAutoMbps(
    config.qualityPreset.type,
    config.fps,
    config.codec,
    quality.factor,
    display,
  );
  const activeMbps = config.customBitrateKbps
    ? Math.round(config.customBitrateKbps / 1000)
    : autoMbps;
  const outputSize =
    config.qualityPreset.type === "custom"
      ? config.qualityPreset
      : (PRESET_SIZES[config.qualityPreset.type] ?? display);
  const upscales =
    display !== undefined &&
    outputSize !== undefined &&
    outputSize.width > display.width &&
    outputSize.height > display.height;
  const heavy =
    outputSize !== undefined &&
    outputSize.width * outputSize.height * config.fps > HEAVY_PIXELS_PER_SEC;
  const bufferStorage: BufferStorage = config.bufferStorage ?? "auto";
  const keyframeSecs = config.keyframeIntervalSecs ?? 1;
  const currentContainer: VideoContainer = config.container ?? "mp4";
  const isPresetFps = FPS_OPTIONS.includes(config.fps);
  const [customFpsText, setCustomFpsText] = useState(isPresetFps ? "" : String(config.fps));
  const [customFpsError, setCustomFpsError] = useState(false);
  const [customFpsSaved, setCustomFpsSaved] = useState(false);
  const skipFpsBlurCommitRef = useRef(false);
  const customFpsSavedTimerRef = useRef<number | null>(null);
  const customFpsInputRef = useRef<HTMLInputElement>(null);
  const isPresetDuration = DURATION_OPTIONS.some((d) => d.secs === config.replayDurationSecs);
  const [customDurationText, setCustomDurationText] = useState(
    isPresetDuration ? "" : formatDurationCompact(config.replayDurationSecs),
  );
  const [customDurationError, setCustomDurationError] = useState(false);
  const estimateBytes = useBufferEstimate(config);
  const [storageText, setStorageText] = useState(
    config.maxStorageGb ? String(config.maxStorageGb) : "",
  );

  useEffect(() => {
    setStorageText(config.maxStorageGb ? String(config.maxStorageGb) : "");
  }, [config.maxStorageGb]);

  const commitStorageLimit = () => {
    const raw = storageText.trim();
    const gb = raw === "" ? 0 : Math.max(0, Math.min(10000, Math.round(Number(raw))));
    if (!Number.isFinite(gb)) {
      setStorageText(config.maxStorageGb ? String(config.maxStorageGb) : "");
      return;
    }
    setStorageText(gb ? String(gb) : "");
    if (gb !== config.maxStorageGb) {
      void onUpdateConfig({ ...config, maxStorageGb: gb });
    }
  };

  useEffect(() => {
    return () => {
      if (customFpsSavedTimerRef.current !== null) {
        window.clearTimeout(customFpsSavedTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    const matchesPreset = FPS_OPTIONS.includes(config.fps);
    setCustomFpsText(matchesPreset ? "" : String(config.fps));
    setCustomFpsError(false);
  }, [config.fps]);

  const commitCustomFps = (fromSubmit = false) => {
    const trimmed = customFpsText.trim();
    if (!trimmed) {
      setCustomFpsError(false);
      if (!FPS_OPTIONS.includes(config.fps)) {
        setCustomFpsText(String(config.fps));
      }
      return;
    }
    const parsed = parseCustomFps(trimmed);
    if (parsed === null) {
      setCustomFpsError(true);
      if (fromSubmit) {
        customFpsInputRef.current?.focus();
      }
      return;
    }
    setCustomFpsError(false);
    setCustomFpsText(FPS_OPTIONS.includes(parsed) ? "" : String(parsed));
    if (parsed !== config.fps) {
      void onUpdateConfig({ ...config, fps: parsed });
      if (!FPS_OPTIONS.includes(parsed)) {
        if (customFpsSavedTimerRef.current !== null) {
          window.clearTimeout(customFpsSavedTimerRef.current);
        }
        setCustomFpsSaved(true);
        customFpsSavedTimerRef.current = window.setTimeout(() => {
          customFpsSavedTimerRef.current = null;
          setCustomFpsSaved(false);
        }, 320);
      }
    }
    if (fromSubmit) {
      skipFpsBlurCommitRef.current = true;
      customFpsInputRef.current?.blur();
    }
  };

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
              Settings
            </h1>
            <p className="studio-banner-meta mono">
              {activePreset?.label ?? "Custom"}, {config.fps} fps, {codecLabel(config.codec)},
              keeps the last {formatDurationCompact(config.replayDurationSecs)}
            </p>
          </div>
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
                  {activePreset?.dims ?? "Custom"}
                </span>
                {upscales && (
                  <span className="pref-hint" data-tone="warning">
                    Larger than your {display.width}x{display.height} display: more GPU load, no
                    extra detail
                  </span>
                )}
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
                <span className="pref-label">Quality</span>
                <span className="pref-hint" aria-live="polite">
                  {config.customBitrateKbps
                    ? "Custom bitrate set below. Pick a level to go back to automatic"
                    : quality.value === DEFAULT_QUALITY
                      ? `${quality.note} (default)`
                      : quality.note}
                </span>
                <span className="pref-hint mono">
                  {activeMbps} Mbps · ~{formatBytes((activeMbps * 1e6 * 60) / 8)} per minute
                </span>
              </div>
              <div className="segmented" role="group" aria-label="Clip quality">
                {QUALITIES.map((q) => (
                  <button
                    key={q.value}
                    type="button"
                    className="stl-btn seg-btn"
                    aria-pressed={!config.customBitrateKbps && quality.value === q.value}
                    title={q.note}
                    onClick={() =>
                      onUpdateConfig({ ...config, clipQuality: q.value, customBitrateKbps: null })
                    }
                  >
                    {q.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="pref-row">
              <div className="pref-label-group">
                <label htmlFor="custom-fps-input" className="pref-label">
                  Framerate
                </label>
                <span
                  id="custom-fps-hint"
                  className="pref-hint mono"
                  data-tone={customFpsError ? "warning" : undefined}
                  role={customFpsError ? "alert" : undefined}
                >
                  {customFpsError
                    ? `Error: Enter a framerate from ${MIN_FPS} to ${MAX_FPS} fps.`
                    : `Active: ${config.fps} fps · Custom: ${MIN_FPS}–${MAX_FPS}`}
                </span>
                {heavy && (
                  <span className="pref-hint" data-tone="warning">
                    May be too much for your GPU at this resolution: clips can skip frames
                  </span>
                )}
              </div>
              <div className="segmented" role="group" aria-label="Framerate">
                {FPS_OPTIONS.map((fps) => (
                  <button
                    key={fps}
                    type="button"
                    className="stl-btn seg-btn mono"
                    aria-pressed={config.fps === fps}
                    onPointerDown={() => {
                      skipFpsBlurCommitRef.current = true;
                    }}
                    onClick={() => {
                      skipFpsBlurCommitRef.current = false;
                      setCustomFpsError(false);
                      setCustomFpsText("");
                      void onUpdateConfig({ ...config, fps });
                    }}
                  >
                    {fps}
                  </button>
                ))}
                <form
                  className="seg-custom-form"
                  onClick={() => customFpsInputRef.current?.focus()}
                  onSubmit={(e) => {
                    e.preventDefault();
                    commitCustomFps(true);
                  }}
                >
                  <input
                    ref={customFpsInputRef}
                    id="custom-fps-input"
                    name="customFps"
                    type="text"
                    inputMode="numeric"
                    autoComplete="off"
                    autoCorrect="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    enterKeyHint="done"
                    maxLength={8}
                    className="seg-input mono"
                    data-active={!isPresetFps ? "true" : "false"}
                    data-state={
                      customFpsError ? "error" : customFpsSaved ? "saved" : "idle"
                    }
                    aria-invalid={customFpsError ? "true" : "false"}
                    aria-describedby="custom-fps-hint"
                    placeholder="Custom"
                    value={customFpsText}
                    onFocus={(e) => {
                      if (!isPresetFps) {
                        e.currentTarget.select();
                      }
                    }}
                    onChange={(e) => {
                      setCustomFpsText(e.target.value);
                      if (customFpsError) setCustomFpsError(false);
                    }}
                    onKeyDown={(e) => {
                      if (e.nativeEvent.isComposing) return;
                      if (e.key === "Escape") {
                        e.preventDefault();
                        skipFpsBlurCommitRef.current = true;
                        setCustomFpsError(false);
                        setCustomFpsText(isPresetFps ? "" : String(config.fps));
                        e.currentTarget.blur();
                      }
                    }}
                    onBlur={() => {
                      if (skipFpsBlurCommitRef.current) {
                        skipFpsBlurCommitRef.current = false;
                        return;
                      }
                      commitCustomFps(false);
                    }}
                  />
                </form>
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
                <span
                  className="pref-hint"
                  data-tone={encoderSupport && !encoderSupport[config.codec] ? "warning" : undefined}
                >
                  {encoderSupport && !encoderSupport[config.codec]
                    ? `No ${codecLabel(config.codec)} hardware encoder found on this PC`
                    : `${CODECS.find((c) => c.value === config.codec)?.note} · BT.709 Peak VBR`}
                  {encoderSupport && !encoderSupport.av1
                    ? " · AV1 needs an RTX 40, RX 7000 or Arc GPU"
                    : ""}
                </span>
              </div>
              <div className="segmented" role="group" aria-label="Video codec">
                {CODECS.map((c) => {
                  const unsupported = encoderSupport !== null && !encoderSupport[c.value];
                  return (
                    <button
                      key={c.value}
                      type="button"
                      className="stl-btn seg-btn mono"
                      aria-pressed={config.codec === c.value}
                      disabled={unsupported && config.codec !== c.value}
                      title={unsupported ? `No ${c.label} hardware encoder on this PC` : c.note}
                      onClick={() => onUpdateConfig({ ...config, codec: c.value })}
                    >
                      {c.label}
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="pref-row">
              <div className="pref-label-group">
                <span className="pref-label">Keyframe Interval</span>
                <span className="pref-hint">
                  {keyframeSecs === 2
                    ? "Slightly smaller files · clips and trims start on 2s steps"
                    : "Clips and trims start within 1s of where you ask"}
                </span>
              </div>
              <div className="segmented" role="group" aria-label="Keyframe interval">
                {[1, 2].map((secs) => (
                  <button
                    key={secs}
                    type="button"
                    className="stl-btn seg-btn mono"
                    aria-pressed={keyframeSecs === secs}
                    onClick={() => onUpdateConfig({ ...config, keyframeIntervalSecs: secs })}
                  >
                    {secs}s
                  </button>
                ))}
              </div>
            </div>

            <div className="pref-row">
              <div className="pref-label-group">
                <label htmlFor="custom-bitrate" className="pref-label">
                  Bitrate (Mbps)
                </label>
                <span className="pref-hint">Overrides Quality. Blank uses {quality.label} ({autoMbps} Mbps)</span>
              </div>
              <input
                id="custom-bitrate"
                type="number"
                min={2}
                max={MAX_MBPS}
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
                {estimateBytes !== null && (() => {
                  const onDisk =
                    bufferStorage === "disk" ||
                    (bufferStorage === "auto" && estimateBytes > AUTO_DISK_BUFFER_BYTES);
                  const warn = !onDisk && estimateBytes >= LARGE_BUFFER_BYTES;
                  return (
                    <span className="pref-hint mono" data-tone={warn ? "warning" : undefined}>
                      {onDisk ? "Disk" : "RAM"} when full: ~{formatBytes(estimateBytes)}
                      {warn
                        ? " · large — use Disk storage or lower length, resolution or bitrate"
                        : ""}
                    </span>
                  );
                })()}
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
                <span className="pref-label">Buffer Storage</span>
                <span className="pref-hint">
                  {STORAGE_OPTIONS.find((o) => o.value === bufferStorage)?.note}
                </span>
              </div>
              <div className="segmented" role="group" aria-label="Replay buffer storage">
                {STORAGE_OPTIONS.map((o) => (
                  <button
                    key={o.value}
                    type="button"
                    className="stl-btn seg-btn mono"
                    aria-pressed={bufferStorage === o.value}
                    onClick={() => onUpdateConfig({ ...config, bufferStorage: o.value })}
                  >
                    {o.label}
                  </button>
                ))}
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
                  key={config.outputDir}
                  defaultValue={config.outputDir}
                  onBlur={(e) => {
                    const dir = e.target.value.trim();
                    if (dir && dir !== config.outputDir) onUpdateConfig({ ...config, outputDir: dir });
                  }}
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
            <div className="pref-row">
              <div className="pref-label-group">
                <label htmlFor="storage-limit-input" className="pref-label">
                  Storage Limit (GB)
                </label>
                <span className="pref-hint">
                  Deletes the oldest clips past this size. Favorites are kept. Empty = off.
                </span>
              </div>
              <form
                className="custom-duration-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  commitStorageLimit();
                }}
              >
                <input
                  id="storage-limit-input"
                  type="number"
                  min={0}
                  max={10000}
                  className="studio-input mono custom-duration-input"
                  placeholder="Off"
                  value={storageText}
                  onChange={(e) => setStorageText(e.target.value)}
                  onBlur={commitStorageLimit}
                />
                <button type="submit" className="stl-btn btn-secondary custom-duration-btn">
                  Set
                </button>
              </form>
            </div>
          </div>
        </section>

        <section className="prefs-section" aria-labelledby="behavior-settings-heading">
          <div className="prefs-section-head">
            <h2 id="behavior-settings-heading" className="prefs-section-title">
              Behavior
            </h2>
          </div>

          <div className="prefs-list">
            <ToggleRow
              label="Start replay on launch"
              hint="Start buffering as soon as Klopping opens"
              on={config.autoStartBuffer}
              onToggle={(v) => void onUpdateConfig({ ...config, autoStartBuffer: v })}
            />
            <ToggleRow
              label="Start with Windows"
              hint="Launch minimized to the tray when you sign in"
              on={config.launchOnStartup}
              onToggle={(v) => void onUpdateConfig({ ...config, launchOnStartup: v })}
            />
            <ToggleRow
              label="Fresh buffer after save"
              hint={
                config.clearBufferAfterSave
                  ? "Each clip starts where the last one ended (no repeated footage)"
                  : "Back-to-back saves can overlap and repeat footage"
              }
              on={config.clearBufferAfterSave}
              onToggle={(v) => void onUpdateConfig({ ...config, clearBufferAfterSave: v })}
            />
            <ToggleRow
              label="Save sound"
              hint="Short blip when a clip is saved"
              on={config.playSaveSound}
              onToggle={(v) => void onUpdateConfig({ ...config, playSaveSound: v })}
            />
          </div>
        </section>

        <section className="prefs-section" aria-labelledby="updates-settings-heading">
          <div className="prefs-section-head">
            <h2 id="updates-settings-heading" className="prefs-section-title">
              Updates
            </h2>
          </div>
          <div className="prefs-list">
            <UpdatesRow />
          </div>
        </section>
      </div>
      </div>
    </div>
  );
}
