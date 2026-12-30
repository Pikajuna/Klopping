import { IconPlay, IconStop } from "./Icons";
import { gameLabel } from "../lib/clips";
import { formatBytes } from "../lib/tauri";
import type { KloppingConfig, PipelineStatus } from "../types/klopping";

interface ReplayStatusProps {
  config: KloppingConfig;
  status: PipelineStatus | null;
  armBusy: boolean;
  onToggleArm: () => void;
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

function codecName(codec: KloppingConfig["codec"]): string {
  return codec === "hevc" ? "HEVC" : codec === "av1" ? "AV1" : "H.264";
}

/** What replay is doing, and the button to start or stop it. Sits in the title bar. */
export function ReplayStatus({ config, status, armBusy, onToggleArm }: ReplayStatusProps) {
  const armed = Boolean(status?.running);
  const headline = !armed
    ? "Replay is off"
    : status?.idle
      ? "Waiting for a game"
      : `Recording ${status?.activeApp ? gameLabel(status.activeApp.replace(/\.exe$/i, "")) : targetLabel(config)}`;
  // Everything technical lives in one tooltip instead of on screen.
  const details = [
    status?.running ? `${status.outputWidth}x${status.outputHeight}` : null,
    `${codecName(config.codec)}, ${(config.container ?? "mp4").toUpperCase()}, ${config.fps} fps`,
    armed && status ? `${Math.round(status.measuredFps)} of ${status.targetFps} fps measured` : null,
    armed && status
      ? `Buffer in ${status.buffer.onDisk ? "temporary files" : "memory"}: ${formatBytes(status.buffer.memoryBytes)} of about ${formatBytes(status.buffer.estimatedFullBytes)}`
      : null,
  ]
    .filter(Boolean)
    .join("\n");

  return (
    <div className="replay-status" role="group" aria-label="Replay">
      <span
        className="live-dot"
        data-armed={armed && !status?.idle ? "true" : "false"}
        aria-hidden="true"
      />
      <div className="replay-status-text" title={details}>
        <span className="replay-status-primary" aria-live="polite">
          {headline}
        </span>
        {armed && status?.lastError ? (
          <span className="replay-status-error" role="status" title={status.lastError}>
            {status.lastError}
          </span>
        ) : armed && status?.overloaded ? (
          <span
            className="replay-status-warning"
            role="status"
            title="The video encoder cannot keep up, so clips will look choppy. Lower the resolution or framerate in Settings, or close other apps that record or stream."
          >
            Skipping frames: lower resolution or fps
          </span>
        ) : null}
      </div>
      <button
        type="button"
        className="stl-btn btn-secondary"
        aria-disabled={armBusy || undefined}
        onClick={() => {
          if (!armBusy) onToggleArm();
        }}
      >
        {armed ? <IconStop size={13} className="stop-icon" /> : <IconPlay size={13} />}
        <span>
          {armBusy ? (armed ? "Stopping…" : "Starting…") : armed ? "Stop" : "Start replay"}
        </span>
      </button>
    </div>
  );
}
