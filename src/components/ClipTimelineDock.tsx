import { useCallback, useRef, useState, useSyncExternalStore } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, PointerEvent as ReactPointerEvent } from "react";
import { AudioTrackWaveform } from "./AudioTrackWaveform";
import {
  PixelFullscreen,
  PixelLoop,
  PixelPause,
  PixelPlay,
  PixelReset,
  PixelTracks,
  PixelTrim,
  PixelVolumeOff,
  PixelVolumeOn,
} from "./PixelIcons";
import { PixelSwitch } from "./PixelSwitch";
import { PlayheadLine } from "./PlayheadLine";
import type { ClipAudioEngine } from "../hooks/useClipAudioEngine";
import type { Playhead } from "../lib/playhead";

const MIN_TRIM_SPAN = 0.5;

export function formatTimecode(secs: number): string {
  const safe = Math.max(0, Number.isFinite(secs) ? secs : 0);
  const m = Math.floor(safe / 60);
  const s = safe - m * 60;
  return `${m}:${s.toFixed(1).padStart(4, "0")}`;
}

const SPEEDS = [0.25, 0.5, 1, 1.5, 2];

/** Current position as text; re-renders ten times a second at most. */
function PlayheadTime({ playhead }: { playhead: Playhead }) {
  return <>{useSyncExternalStore(playhead.subscribe, () => formatTimecode(playhead.get()))}</>;
}

interface ClipTimelineDockProps {
  playhead: Playhead;
  duration: number;
  isPlaying: boolean;
  loopSelection: boolean;
  trimOpen: boolean;
  tracksOpen: boolean;
  trimStart: number;
  trimEnd: number;
  trimBusy: boolean;
  speed: number;
  fullscreen: boolean;
  audio: ClipAudioEngine;
  onTogglePlay: () => void;
  onSeek: (secs: number) => void;
  onToggleLoop: () => void;
  onToggleTrimOpen: () => void;
  onToggleTracksOpen: () => void;
  onChangeTrimStart: (secs: number) => void;
  onChangeTrimEnd: (secs: number) => void;
  onResetTrim: () => void;
  onChangeSpeed: (speed: number) => void;
  onToggleFullscreen: () => void;
  onSave: (options: { includeMix: boolean; deleteOriginal: boolean }) => void;
}

type DragTarget = "playhead" | "start" | "end" | null;

export function ClipTimelineDock({
  playhead,
  duration,
  isPlaying,
  loopSelection,
  trimOpen,
  tracksOpen,
  trimStart,
  trimEnd,
  trimBusy,
  speed,
  fullscreen,
  audio,
  onTogglePlay,
  onSeek,
  onToggleLoop,
  onToggleTrimOpen,
  onToggleTracksOpen,
  onChangeTrimStart,
  onChangeTrimEnd,
  onResetTrim,
  onChangeSpeed,
  onToggleFullscreen,
  onSave,
}: ClipTimelineDockProps) {
  const [deleteOriginal, setDeleteOriginal] = useState(false);
  // Edited mixes are saved unless the user says otherwise.
  const [skipMix, setSkipMix] = useState(false);
  const includeMix = audio.isMixModified && !skipMix;
  const trackBarRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<DragTarget>(null);
  const [draggingHandle, setDraggingHandle] = useState<DragTarget>(null);

  const safeDur = Math.max(0.5, duration);
  const clampedStart = Math.max(0, Math.min(trimStart, Math.max(0, safeDur - MIN_TRIM_SPAN)));
  const clampedEnd = Math.max(clampedStart + MIN_TRIM_SPAN, Math.min(trimEnd, safeDur));
  const trimValid = trimEnd - trimStart >= MIN_TRIM_SPAN && trimStart >= 0 && trimEnd <= safeDur + 0.2;
  const trimSpan = Math.max(0, trimEnd - trimStart);
  const isTrimmed = trimStart > 0.05 || (duration > 0 && trimEnd < duration - 0.15);

  const startPct = Math.max(0, Math.min(100, (clampedStart / safeDur) * 100));
  const endPct = Math.max(startPct, Math.min(100, (clampedEnd / safeDur) * 100));

  const clientXToSecs = useCallback(
    (clientX: number) => {
      const el = trackBarRef.current;
      if (!el) return 0;
      const rect = el.getBoundingClientRect();
      const frac = Math.max(0, Math.min(1, (clientX - rect.left) / Math.max(1, rect.width)));
      return Math.round(frac * safeDur * 10) / 10;
    },
    [safeDur],
  );

  const applyDrag = useCallback(
    (target: DragTarget, clientX: number) => {
      if (!target) return;
      const secs = clientXToSecs(clientX);
      if (target === "playhead") {
        onSeek(secs);
      } else if (target === "start") {
        const next = Math.max(0, Math.min(secs, trimEnd - MIN_TRIM_SPAN));
        onChangeTrimStart(Math.round(next * 10) / 10);
        onSeek(next);
      } else if (target === "end") {
        const next = Math.min(safeDur, Math.max(secs, trimStart + MIN_TRIM_SPAN));
        onChangeTrimEnd(Math.round(next * 10) / 10);
        onSeek(next);
      }
    },
    [clientXToSecs, onChangeTrimEnd, onChangeTrimStart, onSeek, safeDur, trimEnd, trimStart],
  );

  const beginDrag = (target: DragTarget, e: ReactPointerEvent<HTMLElement>) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    dragRef.current = target;
    setDraggingHandle(target);
    e.currentTarget.setPointerCapture(e.pointerId);
    applyDrag(target, e.clientX);
  };

  const moveDrag = (e: ReactPointerEvent<HTMLElement>) => {
    if (!dragRef.current) return;
    e.stopPropagation();
    applyDrag(dragRef.current, e.clientX);
  };

  const endDrag = (e: ReactPointerEvent<HTMLElement>) => {
    if (!dragRef.current) return;
    e.stopPropagation();
    dragRef.current = null;
    setDraggingHandle(null);
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      // Already released
    }
  };

  const handleTrimKeyDown = (which: "start" | "end", e: ReactKeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? 1.0 : 0.1;
    if (e.key === "ArrowLeft" || e.key === "ArrowDown") {
      e.preventDefault();
      if (which === "start") {
        const next = Math.max(0, Math.round((trimStart - step) * 10) / 10);
        onChangeTrimStart(next);
        onSeek(next);
      } else {
        const next = Math.max(trimStart + MIN_TRIM_SPAN, Math.round((trimEnd - step) * 10) / 10);
        onChangeTrimEnd(next);
        onSeek(next);
      }
    } else if (e.key === "ArrowRight" || e.key === "ArrowUp") {
      e.preventDefault();
      if (which === "start") {
        const next = Math.min(trimEnd - MIN_TRIM_SPAN, Math.round((trimStart + step) * 10) / 10);
        onChangeTrimStart(next);
        onSeek(next);
      } else {
        const next = Math.min(safeDur, Math.round((trimEnd + step) * 10) / 10);
        onChangeTrimEnd(next);
        onSeek(next);
      }
    } else if (e.key === "Home") {
      e.preventDefault();
      if (which === "start") {
        onChangeTrimStart(0);
        onSeek(0);
      } else {
        const next = Math.min(safeDur, trimStart + MIN_TRIM_SPAN);
        onChangeTrimEnd(next);
        onSeek(next);
      }
    } else if (e.key === "End") {
      e.preventDefault();
      if (which === "start") {
        const next = Math.max(0, trimEnd - MIN_TRIM_SPAN);
        onChangeTrimStart(next);
        onSeek(next);
      } else {
        const next = Math.round(safeDur * 10) / 10;
        onChangeTrimEnd(next);
        onSeek(next);
      }
    }
  };

  const trackCount = audio.analysis?.tracks.length ?? 0;
  const showTrim = trimOpen || isTrimmed;
  const silent = audio.previewMuted || audio.previewVolume === 0;

  return (
    <div className="timeline-dock" data-tracks-open={tracksOpen ? "true" : "false"}>
      {/* Scrub bar; trim handles appear once trimming starts */}
      <div className="timeline-ruler-row" data-aligned={tracksOpen ? "true" : "false"}>
        {tracksOpen && <span className="timeline-gutter">All tracks</span>}

        <div
          ref={trackBarRef}
          className="timeline-track"
          data-dragging={draggingHandle ?? "none"}
          onPointerDown={(e) => beginDrag("playhead", e)}
          onPointerMove={moveDrag}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
        >
          {showTrim && (
            <>
              <div className="timeline-mask timeline-mask--left" style={{ width: `${startPct}%` }} />
              <div
                className="timeline-mask timeline-mask--right"
                style={{ left: `${endPct}%`, width: `${100 - endPct}%` }}
              />
              <div
                className="timeline-selection"
                style={{ left: `${startPct}%`, width: `${Math.max(0, endPct - startPct)}%` }}
              />
            </>
          )}

          <PlayheadLine playhead={playhead} durationSecs={safeDur} className="timeline-playhead">
            <span className="timeline-playhead-cap" />
          </PlayheadLine>

          {showTrim && (
            <>
              <div
                role="slider"
                tabIndex={0}
                className="trim-handle trim-handle--start"
                data-dragging={draggingHandle === "start" ? "true" : "false"}
                style={{ left: `${startPct}%` }}
                aria-label="Trim start point"
                aria-valuemin={0}
                aria-valuemax={Math.max(0, Math.round((clampedEnd - MIN_TRIM_SPAN) * 10) / 10)}
                aria-valuenow={Math.round(clampedStart * 10) / 10}
                aria-valuetext={formatTimecode(clampedStart)}
                title="Drag to adjust trim start (or use Arrow keys)"
                onPointerDown={(e) => beginDrag("start", e)}
                onPointerMove={moveDrag}
                onPointerUp={endDrag}
                onPointerCancel={endDrag}
                onKeyDown={(e) => handleTrimKeyDown("start", e)}
              >
                <span className="trim-handle-grip" aria-hidden="true" />
                {draggingHandle === "start" && (
                  <span className="trim-drag-tooltip mono">{formatTimecode(clampedStart)}</span>
                )}
              </div>
              <div
                role="slider"
                tabIndex={0}
                className="trim-handle trim-handle--end"
                data-dragging={draggingHandle === "end" ? "true" : "false"}
                style={{ left: `${endPct}%` }}
                aria-label="Trim end point"
                aria-valuemin={Math.round((clampedStart + MIN_TRIM_SPAN) * 10) / 10}
                aria-valuemax={Math.round(safeDur * 10) / 10}
                aria-valuenow={Math.round(clampedEnd * 10) / 10}
                aria-valuetext={formatTimecode(clampedEnd)}
                title="Drag to adjust trim end (or use Arrow keys)"
                onPointerDown={(e) => beginDrag("end", e)}
                onPointerMove={moveDrag}
                onPointerUp={endDrag}
                onPointerCancel={endDrag}
                onKeyDown={(e) => handleTrimKeyDown("end", e)}
              >
                <span className="trim-handle-grip" aria-hidden="true" />
                {draggingHandle === "end" && (
                  <span className="trim-drag-tooltip mono">{formatTimecode(clampedEnd)}</span>
                )}
              </div>
            </>
          )}
        </div>
      </div>

      <div className="transport-bar" role="toolbar" aria-label="Clip playback controls">
        <div className="transport-group">
          <button
            type="button"
            className="stl-btn btn-primary transport-play-btn"
            aria-label={isPlaying ? "Pause clip" : "Play clip"}
            title={isPlaying ? "Pause (Space)" : "Play (Space)"}
            onClick={onTogglePlay}
          >
            {isPlaying ? <PixelPause size={16} /> : <PixelPlay size={16} />}
          </button>
          <span className="transport-timecode mono">
            <PlayheadTime playhead={playhead} />
            <span className="transport-time-dur"> / {formatTimecode(safeDur)}</span>
          </span>
          <button
            type="button"
            className="win-btn"
            aria-pressed={audio.previewMuted}
            aria-label={silent ? "Unmute" : "Mute"}
            title={silent ? "Unmute (M)" : "Mute (M)"}
            onClick={() => {
              if (audio.previewVolume === 0) audio.setPreviewVolume(1);
              else audio.setPreviewMuted(!audio.previewMuted);
            }}
          >
            {silent ? <PixelVolumeOff size={16} /> : <PixelVolumeOn size={16} />}
          </button>
          <input
            type="range"
            className="studio-slider transport-volume"
            min={0}
            max={100}
            value={silent ? 0 : Math.round(audio.previewVolume * 100)}
            aria-label="Player volume"
            style={{
              ["--attr-max" as string]: 100,
              ["--control-value" as string]: silent ? 0 : Math.round(audio.previewVolume * 100),
            }}
            onChange={(e) => audio.setPreviewVolume(Number(e.target.value) / 100)}
          />
        </div>

        <div className="transport-group">
          <select
            className="studio-input transport-speed"
            aria-label="Playback speed"
            title="Playback speed"
            value={speed}
            onChange={(e) => onChangeSpeed(Number(e.target.value))}
          >
            {SPEEDS.map((s) => (
              <option key={s} value={s}>
                {s}x
              </option>
            ))}
          </select>
          <button
            type="button"
            className="stl-btn transport-toggle"
            aria-expanded={tracksOpen}
            aria-controls="clip-audio-tracks-drawer"
            onClick={onToggleTracksOpen}
          >
            <PixelTracks size={14} />
            <span>Audio</span>
            {audio.isMixModified && (
              <span className="mix-dirty-dot" role="img" aria-label="Mix changed" />
            )}
          </button>
          <button
            type="button"
            className="stl-btn transport-toggle"
            aria-expanded={trimOpen}
            aria-controls="trim-panel"
            onClick={onToggleTrimOpen}
          >
            <PixelTrim size={14} />
            <span>Trim</span>
          </button>
          <button
            type="button"
            className="win-btn"
            aria-pressed={fullscreen}
            aria-label={fullscreen ? "Leave fullscreen" : "Fullscreen"}
            title={fullscreen ? "Leave fullscreen (F)" : "Fullscreen (F)"}
            onClick={onToggleFullscreen}
          >
            <PixelFullscreen size={16} />
          </button>
        </div>
      </div>

      {/* Audio tracks: waveforms and mixer */}
      <div
        id="clip-audio-tracks-drawer"
        className="tracks-drawer"
        data-state={tracksOpen ? "open" : "closed"}
        hidden={!tracksOpen}
        aria-label="Saved audio tracks"
      >
        {audio.loading ? (
          <div className="tracks-empty" role="status">
            Reading audio tracks…
          </div>
        ) : audio.error ? (
          <div className="tracks-empty" role="status">
            Could not read the audio tracks: {audio.error}
          </div>
        ) : !audio.analysis || audio.analysis.tracks.length === 0 ? (
          <div className="tracks-empty">This clip has no audio.</div>
        ) : (
          <>
            <div className="tracks-list">
              {audio.analysis.tracks.map((track) => {
                const st = audio.mixStates.find((s) => s.trackIndex === track.index) ?? {
                  trackIndex: track.index,
                  volume: 1,
                  muted: false,
                  solo: false,
                };
                const pct = Math.round(st.volume * 100);
                const audible = audio.isTrackAudible(track.index);

                return (
                  <div
                    key={track.index}
                    className="track-lane-row"
                    data-audible={audible ? "true" : "false"}
                    data-solo={st.solo ? "true" : "false"}
                    data-muted={st.muted ? "true" : "false"}
                  >
                    <div className="track-lane-controls">
                      <div className="track-lane-head">
                        <span className="track-lane-name" title={track.name}>
                          {track.name}
                        </span>
                        <span
                          className="track-lane-pct mono"
                          data-tone={
                            !audible
                              ? "muted"
                              : st.solo
                                ? "solo"
                                : pct > 100
                                  ? "boost"
                                  : "normal"
                          }
                        >
                          {st.muted && !st.solo ? "Muted" : `${pct}%`}
                        </span>
                      </div>

                      <div className="track-lane-actions">
                        <button
                          type="button"
                          className="stl-btn track-sm-btn track-solo-btn"
                          aria-pressed={st.solo}
                          aria-label={st.solo ? `Unsolo ${track.name}` : `Solo ${track.name}`}
                          title={st.solo ? "Disable Solo" : "Solo this track"}
                          onClick={() => audio.toggleTrackSolo(track.index)}
                        >
                          S
                        </button>
                        <button
                          type="button"
                          className="stl-btn track-sm-btn track-mute-btn"
                          aria-pressed={st.muted}
                          aria-label={st.muted ? `Unmute ${track.name}` : `Mute ${track.name}`}
                          title={st.muted ? "Unmute this track" : "Mute this track"}
                          onClick={() => audio.toggleTrackMute(track.index)}
                        >
                          M
                        </button>
                        <input
                          type="range"
                          className="studio-slider track-vol-slider"
                          min={0}
                          max={200}
                          step={1}
                          value={pct}
                          aria-label={`${track.name} volume`}
                          aria-valuetext={
                            st.muted && !st.solo ? "Muted" : `${pct} percent volume`
                          }
                          title="Drag to adjust track volume (double-click to reset to 100%)"
                          style={{
                            ["--attr-min" as string]: 0,
                            ["--attr-max" as string]: 200,
                            ["--control-value" as string]: pct,
                            ["--slider-fill-color" as string]: !audible
                              ? "var(--border-strong)"
                              : st.solo
                                ? "var(--warning-text)"
                                : pct > 125
                                  ? "var(--warning-text)"
                                  : "var(--accent)",
                          }}
                          onChange={(e) =>
                            audio.setTrackVolume(track.index, Number(e.target.value) / 100)
                          }
                          onDoubleClick={() => audio.setTrackVolume(track.index, 1.0)}
                        />
                      </div>
                    </div>

                    <AudioTrackWaveform
                      peaks={track.peaks}
                      durationSecs={safeDur}
                      playhead={playhead}
                      trimStart={clampedStart}
                      trimEnd={clampedEnd}
                      volume={st.volume}
                      audible={audible}
                      solo={st.solo}
                      trackName={track.name}
                      onSeek={onSeek}
                    />
                  </div>
                );
              })}
            </div>

            {audio.isMixModified ? (
              <div className="tracks-footer">
                <span className="tracks-footer-hint">
                  You hear the new mix now. Save a copy to keep it.
                </span>
                <button type="button" className="stl-btn btn-ghost" onClick={audio.resetMix}>
                  <PixelReset size={12} />
                  <span>Reset mix</span>
                </button>
                <button type="button" className="stl-btn btn-secondary" onClick={onToggleTrimOpen}>
                  Save…
                </button>
              </div>
            ) : (
              trackCount > 1 && (
                <p className="tracks-footer-hint">
                  The first track is the full mix. It starts muted so you don't hear everything twice.
                </p>
              )
            )}
          </>
        )}
      </div>

      {trimOpen && (
        <form
          id="trim-panel"
          className="trim-panel"
          aria-label="Trim clip"
          onSubmit={(e) => {
            e.preventDefault();
            if (trimValid && !trimBusy) onSave({ includeMix, deleteOriginal });
          }}
        >
          <div className="trim-row">
            {(
              [
                { id: "trim-start", label: "Start", value: trimStart, set: onChangeTrimStart, key: "I" },
                { id: "trim-end", label: "End", value: trimEnd, set: onChangeTrimEnd, key: "O" },
              ] as const
            ).map((f) => (
              <div key={f.id} className="trim-field">
                <label htmlFor={f.id}>{f.label}</label>
                <input
                  id={f.id}
                  type="number"
                  min={0}
                  max={safeDur}
                  step={0.1}
                  className="studio-input mono trim-input"
                  value={f.value}
                  onChange={(e) => f.set(Math.max(0, Number(e.target.value) || 0))}
                />
                <button
                  type="button"
                  className="stl-btn btn-secondary"
                  title={`Use the current position (${f.key})`}
                  onClick={() => f.set(Math.round(playhead.get() * 10) / 10)}
                >
                  Set here
                </button>
              </div>
            ))}
            <button
              type="button"
              className="stl-btn transport-toggle"
              aria-pressed={loopSelection}
              title="Repeat the selected part (L)"
              onClick={onToggleLoop}
            >
              <PixelLoop size={14} />
              <span>Loop</span>
            </button>
            {isTrimmed && (
              <button type="button" className="stl-btn btn-ghost" onClick={onResetTrim}>
                <PixelReset size={12} />
                <span>Reset</span>
              </button>
            )}
          </div>

          <div className="trim-row">
            <div className="trim-option">
              <PixelSwitch
                on={deleteOriginal}
                label="Delete the original after saving"
                onToggle={setDeleteOriginal}
              />
              <span>Delete original</span>
            </div>
            {audio.isMixModified && (
              <div className="trim-option">
                <PixelSwitch
                  on={!skipMix}
                  label="Save the new audio mix"
                  onToggle={(on) => setSkipMix(!on)}
                />
                <span>Use new mix</span>
              </div>
            )}
            <span className="trim-hint" aria-live="polite">
              {trimValid
                ? `New clip: ${formatTimecode(trimSpan)}. May start slightly early.`
                : "End must be at least 0.5 s after start."}
            </span>
            <button
              type="submit"
              className="stl-btn btn-primary"
              disabled={!trimValid || trimBusy || (!isTrimmed && !includeMix)}
            >
              {trimBusy ? "Saving…" : "Save clip"}
            </button>
          </div>
        </form>
      )}
    </div>
  );
}
