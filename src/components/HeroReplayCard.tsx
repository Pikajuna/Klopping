import { Clapperboard, Play, Square, Cpu, HardDrive, Sparkles } from "lucide-react";
import { formatBytes } from "../lib/tauri";
import type { KloppingConfig, PipelineStatus } from "../types/klopping";

interface HeroReplayCardProps {
  config: KloppingConfig;
  status: PipelineStatus | null;
  saveState: "idle" | "saving" | "saved" | "error";
  armBusy: boolean;
  onToggleArm: () => void;
  onSaveClip: () => void;
}

export function HeroReplayCard({
  config,
  status,
  saveState,
  armBusy,
  onToggleArm,
  onSaveClip,
}: HeroReplayCardProps) {
  const armed = Boolean(status?.running);
  const bufferedSecs = status?.buffer.bufferedSecs ?? 0;
  const targetSecs = status?.buffer.targetSecs ?? config.replayDurationSecs;
  const fillPct = Math.min(100, Math.round((bufferedSecs / Math.max(1, targetSecs)) * 100));

  return (
    <section
      className="apple-card hero-card stl-stagger"
      style={{ ["--stl-index" as string]: 0 }}
      aria-labelledby="hero-replay-heading"
    >
      <div>
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <span className="live-dot" data-armed={armed ? "true" : "false"} aria-hidden="true" />
          <h1 id="hero-replay-heading" className="section-title">
            Instant Replay Buffer
          </h1>
        </div>
        <p className="section-subtitle">
          {armed
            ? `Continuously encoding the last ${targetSecs}s in RAM via GPU hardware encoding. Hit ${config.clipHotkey} anytime in-game to save.`
            : "Arm the circular buffer to capture exclusive-fullscreen games or your desktop with near-zero overhead."}
        </p>

        <div
          className="buffer-meter-track"
          role="progressbar"
          aria-label="Replay buffer fill"
          aria-valuemin={0}
          aria-valuemax={targetSecs}
          aria-valuenow={Math.round(bufferedSecs)}
        >
          <div className="buffer-meter-fill" style={{ width: `${armed ? fillPct : 0}%` }} />
        </div>

        <div className="telemetry-strip">
          <span className="telemetry-chip">
            <Sparkles size={13} aria-hidden="true" />
            {status?.outputWidth ?? 2560}×{status?.outputHeight ?? 1440} @ {config.fps} FPS
          </span>
          <span className="telemetry-chip">
            <Cpu size={13} aria-hidden="true" />
            {status?.encoderName ?? "Media Foundation NVENC"}
          </span>
          <span className="telemetry-chip">
            <HardDrive size={13} aria-hidden="true" />
            RAM {formatBytes(status?.buffer.memoryBytes ?? 0)}
          </span>
        </div>
      </div>

      <div className="hero-actions">
        <button
          type="button"
          className="stl-btn btn-hero-save"
          data-state={saveState}
          disabled={!armed || saveState === "saving"}
          onClick={onSaveClip}
        >
          {saveState === "saved" ? (
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" aria-hidden="true">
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
            <Clapperboard size={20} className="stl-icon-nudge" aria-hidden="true" />
          )}
          <span>
            {saveState === "saving"
              ? "Saving Clip..."
              : saveState === "saved"
                ? "Clip Saved!"
                : `Save Last ${config.replayDurationSecs}s`}
          </span>
          <kbd className="kbd-cap">{config.clipHotkey}</kbd>
        </button>

        <button
          type="button"
          className="stl-btn btn-hero-arm"
          data-armed={armed ? "true" : "false"}
          disabled={armBusy}
          aria-pressed={armed}
          onClick={onToggleArm}
        >
          {armed ? <Square size={17} aria-hidden="true" /> : <Play size={17} aria-hidden="true" />}
          <span>
            {armBusy
              ? armed
                ? "Stopping..."
                : "Arming..."
              : armed
                ? "Pause Replay Buffer"
                : "Arm Instant Replay"}
          </span>
        </button>
      </div>
    </section>
  );
}
