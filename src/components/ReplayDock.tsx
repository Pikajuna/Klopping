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
      return "fullscreen game";
    case "monitor":
      return `display ${config.captureTarget.index + 1}`;
    case "window":
      return config.captureTarget.processName;
  }
}

const PRESET_LABELS: Record<KloppingConfig["qualityPreset"]["type"], string> = {
  hd720: "720p",
  fullHd1080: "1080p",
  qhd2k: "1440p",
  uhd4k: "4K",
  native: "Native size",
  custom: "Custom size",
};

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
  const headline = !armed
    ? "Replay is off"
    : status?.idle
      ? "Waiting for a game"
      : `Recording ${status?.activeApp?.replace(/\.exe$/i, "") ?? targetLabel(config)}`;
  // Everything technical lives in one tooltip instead of on screen.
  const details = [
    status?.running ? `${status.outputWidth}x${status.outputHeight}` : null,
    `${codecName(config.codec)}, ${(config.container ?? "mp4").toUpperCase()}`,
    armed && status ? `${Math.round(status.measuredFps)} of ${status.targetFps} fps measured` : null,
    armed && status
      ? `Buffer in ${status.buffer.onDisk ? "temporary files" : "memory"}: ${formatBytes(status.buffer.memoryBytes)} of about ${formatBytes(status.buffer.estimatedFullBytes)}`
      : null,
  ]
    .filter(Boolean)
    .join("\n");
  const canSave = armed && saveState !== "saving";

  return (
    <footer
      className="replay-dock"
      role="toolbar"
      aria-label="Replay controls"
      {...({ focusgroup: "toolbar wrap" } as Record<string, string>)}
    >
      <div className="dock-status" title={details}>
        <span
          className="live-dot"
          data-armed={armed && !status?.idle ? "true" : "false"}
          aria-hidden="true"
        />
        <div className="dock-status-text">
          <span className="dock-status-primary" aria-live="polite">
            {headline}
          </span>
          {armed && status?.lastError ? (
            <span className="dock-status-error" role="status" title={status.lastError}>
              {status.lastError}
            </span>
          ) : armed && status?.overloaded ? (
            <span
              className="dock-status-warning"
              role="status"
              title="The video encoder cannot keep up, so clips will look choppy. Lower the resolution or framerate in Settings, or close other apps that record or stream."
            >
              Skipping frames: lower resolution or fps
            </span>
          ) : (
            <span className="dock-status-specs">
              {PRESET_LABELS[config.qualityPreset.type]}, {config.fps} fps
            </span>
          )}
        </div>
      </div>

      {armed && (
        <div className="dock-buffer">
          <span className="dock-buffer-head">
            {fillFraction >= 1
              ? `Last ${formatDurationCompact(targetSecs)} ready`
              : `${formatDurationCompact(bufferedSecs)} of ${formatDurationCompact(targetSecs)} ready`}
          </span>
          <div
            className="buffer-track"
            role="progressbar"
            aria-label="Replay buffer"
            aria-valuemin={0}
            aria-valuemax={targetSecs}
            aria-valuenow={bufferedSecs}
          >
            <div className="buffer-fill" style={{ transform: `scaleX(${fillFraction})` }} />
          </div>
        </div>
      )}

      <div className="dock-actions" role="group" aria-label="Capture actions">
        <button
          type="button"
          className="stl-btn btn-secondary"
          aria-disabled={armBusy || undefined}
          onClick={() => {
            if (!armBusy) onToggleArm();
          }}
        >
          {armed ? <PixelStop size={13} className="stop-icon" /> : <PixelPlay size={13} />}
          <span>{armBusy ? (armed ? "Stopping…" : "Starting…") : armed ? "Stop" : "Start replay"}</span>
        </button>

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
                : `Save last ${formatDurationCompact(config.replayDurationSecs)}`}
          </span>
          <kbd className="kbd-cap">{config.clipHotkey}</kbd>
        </button>
      </div>
    </footer>
  );
}
