import { Clapperboard, Play, Square } from "lucide-react";
import { formatBytes } from "../lib/tauri";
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
    case "monitor":
      return `Display ${config.captureTarget.index + 1}`;
    case "window":
      return config.captureTarget.processName;
    case "gameHook":
      return `${config.captureTarget.exeName} (Hook)`;
  }
}

function presetDimensions(config: KloppingConfig, status: PipelineStatus | null): string {
  if (status?.running) {
    return `${status.outputWidth}×${status.outputHeight}`;
  }
  switch (config.qualityPreset.type) {
    case "hd720":
      return "1280×720";
    case "fullHd1080":
      return "1920×1080";
    case "qhd2k":
      return "2560×1440";
    case "uhd4k":
      return "3840×2160";
    case "native":
      return "Native";
    case "custom":
      return `${config.qualityPreset.width}×${config.qualityPreset.height}`;
  }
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
  const fillPct = armed ? Math.min(100, Math.round((bufferedSecs / Math.max(1, targetSecs)) * 100)) : 0;
  const containerLabel = (config.container ?? "mp4").toUpperCase();
  const codecLabel = config.codec === "hevc" ? "HEVC" : "H.264";
  const canSave = armed && saveState !== "saving";

  return (
    <footer
      className="replay-dock"
      role="toolbar"
      aria-label="Replay controls"
      {...({ focusgroup: "toolbar wrap" } as Record<string, string>)}
    >
      <div className="dock-status" aria-live="polite">
        <span className="live-dot" data-armed={armed ? "true" : "false"} aria-hidden="true" />
        <div className="dock-status-text">
          <span className="dock-status-primary">
            {armed
              ? `Live · ${targetLabel(config)} · ${Math.round(status?.measuredFps ?? config.fps)} FPS`
              : `Standby · ${targetLabel(config)}`}
          </span>
          <span className="dock-status-specs mono">
            {presetDimensions(config, status)} · {config.fps}fps · {codecLabel}/{containerLabel}
            {armed ? ` · ${formatBytes(status?.buffer.memoryBytes ?? 0)}` : ""}
          </span>
        </div>
      </div>

      <div className="dock-buffer">
        <div className="dock-buffer-head mono">
          <span>Buffer</span>
          <span>
            {armed ? `${bufferedSecs}s / ${targetSecs}s` : `0s / ${targetSecs}s`}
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
          {armed ? <Square size={14} aria-hidden="true" /> : <Play size={14} aria-hidden="true" />}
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
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" aria-hidden="true">
              <path
                className="stl-check-path"
                d="M5 13l4 4L19 7"
                stroke="currentColor"
                strokeWidth="2.6"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </svg>
          ) : (
            <Clapperboard size={15} className="stl-icon-nudge" aria-hidden="true" />
          )}
          <span>
            {saveState === "saving"
              ? "Saving…"
              : saveState === "saved"
                ? "Saved"
                : `Save ${config.replayDurationSecs}s`}
          </span>
          <kbd className="kbd-cap">{config.clipHotkey}</kbd>
        </button>
      </div>
    </footer>
  );
}
