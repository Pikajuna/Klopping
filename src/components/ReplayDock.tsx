import type { CSSProperties } from "react";
import { formatDurationCompact } from "../lib/tauri";
import type { KloppingConfig, PipelineStatus } from "../types/klopping";

interface ReplayDockProps {
  config: KloppingConfig;
  status: PipelineStatus | null;
  saveState: "idle" | "saving" | "saved" | "error";
  /** Over the player: only the save button with a slim buffer bar, in the corner. */
  floating: boolean;
  onSaveClip: () => void;
}

/** The buffer bar shows one cell per second, up to this many. */
const MAX_BUFFER_CELLS = 30;

/** The save button and how much of the replay is ready to save. */
export function ReplayDock({ config, status, saveState, floating, onSaveClip }: ReplayDockProps) {
  const armed = Boolean(status?.running);
  const bufferedSecs = Math.round(status?.buffer.bufferedSecs ?? 0);
  const targetSecs = status?.buffer.targetSecs ?? config.replayDurationSecs;
  const fillFraction = armed ? Math.min(1, bufferedSecs / Math.max(1, targetSecs)) : 0;
  const bufferText =
    fillFraction >= 1
      ? `Last ${formatDurationCompact(targetSecs)} ready`
      : `${formatDurationCompact(bufferedSecs)} of ${formatDurationCompact(targetSecs)} ready`;
  const canSave = armed && saveState !== "saving";

  return (
    <footer className="replay-dock" data-floating={floating ? "true" : undefined}>
      {armed && (
        <div className="dock-buffer" title={bufferText}>
          {!floating && <span className="dock-buffer-head">{bufferText}</span>}
          <div
            className="buffer-track"
            style={{ "--cells": Math.min(MAX_BUFFER_CELLS, targetSecs) } as CSSProperties}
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

      <button
        type="button"
        className="stl-btn btn-primary dock-save"
        data-state={saveState}
        aria-disabled={!canSave || undefined}
        onClick={() => {
          if (canSave) onSaveClip();
        }}
      >
        {saveState === "saved" && (
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
            <path
              className="stl-check-path"
              d="M5 13l4 4L19 7"
              stroke="currentColor"
              strokeWidth="3"
              strokeLinecap="square"
              strokeLinejoin="miter"
            />
          </svg>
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
    </footer>
  );
}
