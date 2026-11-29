import { buildAsciiMeter } from "./DitherCanvas";
import { PixelClapper, PixelPlay, PixelStop } from "./PixelIcons";
import { formatBytes, formatDurationCompact } from "../lib/tauri";
import type { KloppingConfig, PipelineStatus } from "../types/klopping";

interface ReplayDockProps {
  config: KloppingConfig;
  status: PipelineStatus | null;
  saveState: "idle" | "saving" | "saved" | "error";
  armBusy: boolean;
  onToggleArm: () => void;
  onSaveClip: () => void;
}

function targetLabel(config: KloppingConfig): string {
  switch (config.captureTarget.kind) {
    case "autoFullscreen":
      return "Auto Fullscreen";
    case "monitor":
      return `Display ${config.captureTarget.index + 1}`;
    case "window":
      return config.captureTarget.processName;
  }
}

function presetDimensions(config: KloppingConfig, status: PipelineStatus | null): string {
  if (status?.running) {
    return `${status.outputWidth}x${status.outputHeight}`;
  }
  switch (config.qualityPreset.type) {
    case "hd720":
      return "1280x720";
    case "fullHd1080":
      return "1920x1080";
    case "qhd2k":
      return "2560x1440";
    case "uhd4k":
      return "3840x2160";
    case "native":
      return "NATIVE";
    case "custom":
      return `${config.qualityPreset.width}x${config.qualityPreset.height}`;
  }
}

function codecName(codec: KloppingConfig["codec"]): string {
  return codec === "hevc" ? "HEVC" : codec === "av1" ? "AV1" : "H.264";
}

export function ReplayDock({
  config,
  status,
  saveState,
  armBusy,
  onToggleArm,
  onSaveClip,
}: ReplayDockProps) {
  const armed = Boolean(status?.running);
  const bufferedSecs = Math.round(status?.buffer.bufferedSecs ?? 0);
  const targetSecs = status?.buffer.targetSecs ?? config.replayDurationSecs;
  const fillFraction = armed ? Math.min(1, bufferedSecs / Math.max(1, targetSecs)) : 0;
  const fillPct = Math.round(fillFraction * 100);
  const asciiBuffer = buildAsciiMeter(fillFraction, 12);
  const containerLabel = (config.container ?? "mp4").toUpperCase();
  const codecLabel = codecName(config.codec);
  const storageLabel = status?.buffer.onDisk ? "DISK" : "RAM";
  const canSave = armed && saveState !== "saving";

  return (
    <footer
      className="replay-dock"
      role="toolbar"
      aria-label="Replay controls"
      {...({ focusgroup: "toolbar wrap" } as Record<string, string>)}
    >
      <div className="dock-status" aria-live="polite">
        <span className="live-badge" data-armed={armed ? "true" : "false"}>
          <span className="live-dot" data-armed={armed ? "true" : "false"} aria-hidden="true" />
          <span>{armed ? "REC" : "STBY"}</span>
        </span>
        <div className="dock-status-text">
          <span className="dock-status-primary">
            {armed
              ? status?.idle
                ? "Waiting for a game · recording paused"
                : `${status?.activeApp ?? targetLabel(config)} · ${Math.round(status?.measuredFps ?? config.fps)} FPS`
              : targetLabel(config)}
          </span>
          <span className="dock-status-specs mono">
            {presetDimensions(config, status)} · {config.fps}fps · {codecLabel}/{containerLabel}
            {armed && status ? (
              <span
                title={`Replay buffer ${status.buffer.onDisk ? "on disk" : "in RAM"} now / estimated when the buffer is full`}
              >{` · ${storageLabel} ${formatBytes(status.buffer.memoryBytes)} / ~${formatBytes(status.buffer.estimatedFullBytes)}`}</span>
            ) : null}
          </span>
          {armed && status?.lastError ? (
            <span className="dock-status-error mono" role="status" title={status.lastError}>
              ! {status.lastError}
            </span>
          ) : null}
        </div>
      </div>

      <div className="dock-buffer">
        <div className="dock-buffer-head mono">
          <span>BUF [{asciiBuffer}]</span>
          <span>
            {armed
              ? `${formatDurationCompact(bufferedSecs)}/${formatDurationCompact(targetSecs)}`
              : `0s/${formatDurationCompact(targetSecs)}`}
          </span>
        </div>
        <div
          className="buffer-track"
          role="progressbar"
          aria-label="Replay buffer fill"
          aria-valuemin={0}
          aria-valuemax={targetSecs}
          aria-valuenow={armed ? bufferedSecs : 0}
        >
          <div className="buffer-fill" style={{ width: `${fillPct}%` }} />
        </div>
      </div>

      <div className="dock-actions" role="group" aria-label="Capture actions">
        <button
          type="button"
          className={`stl-btn ${armed ? "btn-live" : "btn-secondary"}`}
          aria-pressed={armed}
          aria-disabled={armBusy || undefined}
          onClick={() => {
            if (!armBusy) onToggleArm();
          }}
        >
          {armed ? <PixelStop size={13} /> : <PixelPlay size={13} />}
          <span>{armBusy ? (armed ? "Stopping" : "Arming") : armed ? "Stop" : "Arm Replay"}</span>
        </button>

        <span className="dock-sep" role="separator" aria-orientation="vertical" />

        <button
          type="button"
          className="stl-btn btn-primary"
          data-state={saveState}
          aria-disabled={!canSave || undefined}
          onClick={() => {
            if (canSave) onSaveClip();
          }}
        >
          {saveState === "saved" ? (
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true">
              <path
                className="stl-check-path"
                d="M5 13l4 4L19 7"
                stroke="currentColor"
                strokeWidth="3"
                strokeLinecap="square"
                strokeLinejoin="miter"
              />
            </svg>
          ) : (
            <PixelClapper size={15} className="stl-icon-nudge" />
          )}
          <span>
            {saveState === "saving"
              ? "Saving…"
              : saveState === "saved"
                ? "Saved"
                : `Save ${formatDurationCompact(config.replayDurationSecs)}`}
          </span>
          <kbd className="kbd-cap">{config.clipHotkey}</kbd>
        </button>
      </div>
    </footer>
  );
}
