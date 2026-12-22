import { useCallback, useEffect, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, PointerEvent as ReactPointerEvent } from "react";
import { AudioTrackWaveform } from "./AudioTrackWaveform";
import {
  PixelChevronDown,
  PixelLoop,
  PixelPause,
  PixelPlay,
  PixelReset,
  PixelTracks,
  PixelTrash,
  PixelTrim,
  PixelVolumeOff,
  PixelVolumeOn,
} from "./PixelIcons";
import type { ClipAudioEngine } from "../hooks/useClipAudioEngine";
import type { ClipMetadata } from "../types/klopping";

const MIN_TRIM_SPAN = 0.5;

export function formatTimecode(secs: number): string {
  const safe = Math.max(0, Number.isFinite(secs) ? secs : 0);
  const m = Math.floor(safe / 60);
  const s = safe - m * 60;
  return `${m}:${s.toFixed(1).padStart(4, "0")}`;
}

interface ClipTimelineDockProps {
  clip: ClipMetadata;
  duration: number;
  currentTime: number;
  isPlaying: boolean;
  loopSelection: boolean;
  trimOpen: boolean;
  tracksOpen: boolean;
  trimStart: number;
  trimEnd: number;
  trimBusy: boolean;
  trimActionLabel: string | null;
  audio: ClipAudioEngine;
  onTogglePlay: () => void;
  onSeek: (secs: number) => void;
  onToggleLoop: () => void;
  onToggleTrimOpen: () => void;
  onToggleTracksOpen: () => void;
  onChangeTrimStart: (secs: number, openBar?: boolean) => void;
  onChangeTrimEnd: (secs: number, openBar?: boolean) => void;
  onResetTrim: () => void;
  onSaveTrimCopy: () => void;
  onExportWithMix: () => void;
  onRequestSaveAndDelete: () => void;
}

type DragTarget = "playhead" | "start" | "end" | null;

export function ClipTimelineDock({
  clip,
  duration,
  currentTime,
  isPlaying,
  loopSelection,
  trimOpen,
  tracksOpen,
  trimStart,
  trimEnd,
  trimBusy,
  trimActionLabel,
  audio,
  onTogglePlay,
  onSeek,
  onToggleLoop,
  onToggleTrimOpen,
  onToggleTracksOpen,
  onChangeTrimStart,
  onChangeTrimEnd,
  onResetTrim,
  onSaveTrimCopy,
  onExportWithMix,
  onRequestSaveAndDelete,
}: ClipTimelineDockProps) {
  const trackBarRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<DragTarget>(null);
  const [draggingHandle, setDraggingHandle] = useState<DragTarget>(null);

  const safeDur = Math.max(0.5, duration > 0 ? duration : clip.durationHintSecs ?? 0.5);
  const clampedStart = Math.max(0, Math.min(trimStart, Math.max(0, safeDur - MIN_TRIM_SPAN)));
  const clampedEnd = Math.max(clampedStart + MIN_TRIM_SPAN, Math.min(trimEnd, safeDur));
  const trimValid = trimEnd - trimStart >= MIN_TRIM_SPAN && trimStart >= 0 && trimEnd <= safeDur + 0.2;
  const trimSpan = Math.max(0, trimEnd - trimStart);
  const isTrimmed = trimStart > 0.05 || (duration > 0 && trimEnd < duration - 0.15);

  const startPct = Math.max(0, Math.min(100, (clampedStart / safeDur) * 100));
  const endPct = Math.max(startPct, Math.min(100, (clampedEnd / safeDur) * 100));
  const playPct = Math.max(0, Math.min(100, (currentTime / safeDur) * 100));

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
        onChangeTrimStart(Math.round(next * 10) / 10, true);
        onSeek(next);
      } else if (target === "end") {
        const next = Math.min(safeDur, Math.max(secs, trimStart + MIN_TRIM_SPAN));
        onChangeTrimEnd(Math.round(next * 10) / 10, true);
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

  // Clear drag state if clip changes mid-drag
  useEffect(() => {
    dragRef.current = null;
    setDraggingHandle(null);
  }, [clip.id]);

  const handleTrimKeyDown = (which: "start" | "end", e: ReactKeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? 1.0 : 0.1;
    if (e.key === "ArrowLeft" || e.key === "ArrowDown") {
      e.preventDefault();
      if (which === "start") {
        const next = Math.max(0, Math.round((trimStart - step) * 10) / 10);
        onChangeTrimStart(next, true);
        onSeek(next);
      } else {
        const next = Math.max(trimStart + MIN_TRIM_SPAN, Math.round((trimEnd - step) * 10) / 10);
        onChangeTrimEnd(next, true);
        onSeek(next);
      }
    } else if (e.key === "ArrowRight" || e.key === "ArrowUp") {
      e.preventDefault();
      if (which === "start") {
        const next = Math.min(trimEnd - MIN_TRIM_SPAN, Math.round((trimStart + step) * 10) / 10);
        onChangeTrimStart(next, true);
        onSeek(next);
      } else {
        const next = Math.min(safeDur, Math.round((trimEnd + step) * 10) / 10);
        onChangeTrimEnd(next, true);
        onSeek(next);
      }
    } else if (e.key === "Home") {
      e.preventDefault();
      if (which === "start") {
        onChangeTrimStart(0, true);
        onSeek(0);
      } else {
        const next = Math.min(safeDur, trimStart + MIN_TRIM_SPAN);
        onChangeTrimEnd(next, true);
        onSeek(next);
      }
    } else if (e.key === "End") {
      e.preventDefault();
      if (which === "start") {
        const next = Math.max(0, trimEnd - MIN_TRIM_SPAN);
        onChangeTrimStart(next, true);
        onSeek(next);
      } else {
        const next = Math.round(safeDur * 10) / 10;
        onChangeTrimEnd(next, true);
        onSeek(next);
      }
    }
  };

  const trackCount = audio.analysis?.tracks.length ?? 0;

  return (
    <div className="timeline-dock" data-tracks-open={tracksOpen ? "true" : "false"}>
      {/* Row 1: Unified Custom Player Transport */}
      <div className="transport-bar" role="toolbar" aria-label="Clip playback controls">
        <div className="transport-group">
          <button
            type="button"
            className="stl-btn btn-primary transport-play-btn"
            aria-label={isPlaying ? "Pause clip" : "Play clip"}
            title={isPlaying ? "Pause (Space)" : "Play (Space)"}
            onClick={onTogglePlay}
          >
            {isPlaying ? <PixelPause size={14} /> : <PixelPlay size={14} />}
          </button>

          <div className="transport-timecode mono" aria-label="Playback position">
            <span className="transport-time-cur">{formatTimecode(currentTime)}</span>
            <span className="transport-time-sep">/</span>
            <span className="transport-time-dur">{formatTimecode(safeDur)}</span>
          </div>

          {isTrimmed && (
            <span className="tag-chip transport-trim-chip mono" title="Selected trim duration">
              TRIM {formatTimecode(trimSpan)}
            </span>
          )}
        </div>

        <div className="transport-group">
          <button
            type="button"
            className={`stl-btn transport-toggle-btn ${loopSelection ? "btn-primary" : "btn-secondary"}`}
            aria-pressed={loopSelection}
            title="Loop trimmed range (L)"
            onClick={onToggleLoop}
          >
            <PixelLoop size={13} />
            <span>Loop</span>
          </button>

          <button
            type="button"
            className={`stl-btn transport-icon-btn ${audio.previewMuted ? "btn-destructive" : "btn-secondary"}`}
            aria-pressed={audio.previewMuted}
            aria-label={audio.previewMuted ? "Unmute preview audio" : "Mute preview audio"}
            title={audio.previewMuted ? "Unmute preview (M)" : "Mute preview (M)"}
            onClick={() => audio.setPreviewMuted(!audio.previewMuted)}
          >
            {audio.previewMuted ? <PixelVolumeOff size={14} /> : <PixelVolumeOn size={14} />}
          </button>

          <button
            type="button"
            className={`stl-btn transport-toggle-btn ${tracksOpen ? "btn-primary" : "btn-secondary"}`}
            aria-expanded={tracksOpen}
            aria-controls="clip-audio-tracks-drawer"
            title="Show or hide saved audio tracks & waveforms"
            onClick={onToggleTracksOpen}
          >
            <PixelTracks size={14} />
            <span>Tracks</span>
            {trackCount > 0 && <span className="transport-count mono">{trackCount}</span>}
            {audio.isMixModified && (
              <span className="mix-dirty-dot" aria-label="Audio mix modified" title="Mix edited" />
            )}
            <PixelChevronDown
              size={12}
              className="drawer-chevron"
              data-open={tracksOpen ? "true" : "false"}
            />
          </button>

          <button
            type="button"
            className={`stl-btn transport-toggle-btn ${trimOpen ? "btn-primary" : "btn-secondary"}`}
            aria-expanded={trimOpen}
            aria-controls="trim-panel"
            title="Show or hide trim & export controls"
            onClick={onToggleTrimOpen}
          >
            <PixelTrim size={14} />
            <span>Trim</span>
          </button>
        </div>
      </div>

      {/* Row 2: Always-Visible Interactive Scrub & Draggable Trim Range Timeline */}
      <div className="timeline-ruler-row" data-aligned={tracksOpen ? "true" : "false"}>
        {tracksOpen && (
          <div className="timeline-gutter-header mono">
            <span className="timeline-gutter-title">TIMELINE</span>
            <span className="timeline-gutter-range">
              {formatTimecode(clampedStart)} → {formatTimecode(clampedEnd)}
            </span>
          </div>
        )}

        <div
          ref={trackBarRef}
          className="timeline-track"
          data-dragging={draggingHandle ?? "none"}
          onPointerDown={(e) => beginDrag("playhead", e)}
          onPointerMove={moveDrag}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
        >
          {/* Dimmed areas outside the trim range */}
          <div className="timeline-mask timeline-mask--left" style={{ width: `${startPct}%` }} />
          <div
            className="timeline-mask timeline-mask--right"
            style={{ left: `${endPct}%`, width: `${100 - endPct}%` }}
          />

          {/* Selected active trim window */}
          <div
            className="timeline-selection"
            style={{ left: `${startPct}%`, width: `${Math.max(0, endPct - startPct)}%` }}
          />

          {/* Playhead line */}
          <div className="timeline-playhead" style={{ left: `${playPct}%` }} aria-hidden="true">
            <span className="timeline-playhead-cap" />
          </div>

          {/* Draggable Trim Start (In) Handle */}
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

          {/* Draggable Trim End (Out) Handle */}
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
        </div>
      </div>

      {/* Row 3: Collapsible Multi-Track Audio Waveforms & Per-Track Mixer Drawer */}
      <div
        id="clip-audio-tracks-drawer"
        className="tracks-drawer"
        data-state={tracksOpen ? "open" : "closed"}
        hidden={!tracksOpen}
        aria-label="Saved audio tracks"
      >
        {audio.loading ? (
          <div className="tracks-skeleton mono" role="status" aria-live="polite">
            <div className="tracks-skeleton-row">
              <span className="tracks-skeleton-label">[ ANALYZING AUDIO TRACKS… ]</span>
              <div className="tracks-skeleton-bar" />
            </div>
          </div>
        ) : audio.error ? (
          <div className="tracks-empty mono" role="status">
            [ AUDIO TRACK INSPECTION UNAVAILABLE: {audio.error} ]
          </div>
        ) : !audio.analysis || audio.analysis.tracks.length === 0 ? (
          <div className="tracks-empty mono">[ NO AUDIO TRACKS IN THIS CLIP ]</div>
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
                        {track.isMaster && audio.analysis!.tracks.length > 1 && (
                          <span className="tag-chip track-master-chip">MIX</span>
                        )}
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
                          {st.muted && !st.solo ? "MUTE" : `${pct}%`}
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
                      currentTime={currentTime}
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

            <div className="tracks-footer">
              <span className="tracks-footer-hint mono">
                {audio.isMixModified
                  ? "[ MIX EDITED · PREVIEWING LIVE · CLICK EXPORT WITH MIX TO SAVE ]"
                  : audio.analysis.tracks.length > 1
                    ? "[ PREVIEW MIXER · MASTER MUTED BY DEFAULT SO INDIVIDUAL TRACKS DON'T DOUBLE ]"
                    : "[ PREVIEW MIXER · ADJUST VOLUME OR MUTE, THEN EXPORT WITH MIX ]"}
              </span>
              <div className="tracks-footer-actions">
                {audio.isMixModified && (
                  <button
                    type="button"
                    className="stl-btn btn-secondary tracks-footer-btn"
                    onClick={audio.resetMix}
                  >
                    <PixelReset size={12} />
                    <span>Reset mix</span>
                  </button>
                )}
                <button
                  type="button"
                  className={`stl-btn tracks-footer-btn ${audio.isMixModified ? "btn-primary" : "btn-secondary"}`}
                  disabled={!trimValid || trimBusy}
                  onClick={onExportWithMix}
                >
                  <span>
                    {trimBusy && trimActionLabel === "mix" ? "Exporting mix…" : "Export with mix"}
                  </span>
                </button>
              </div>
            </div>
          </>
        )}
      </div>

      {/* Row 4: Precision Trim Controls & Export Action Bar */}
      {trimOpen && (
        <form
          id="trim-panel"
          className="trim-panel"
          aria-label="Trim and export clip"
          onSubmit={(e) => {
            e.preventDefault();
            onSaveTrimCopy();
          }}
        >
          <div className="trim-inputs-row">
            <div className="trim-field">
              <label htmlFor="trim-start" className="pref-label">
                Start
              </label>
              <input
                id="trim-start"
                type="number"
                min={0}
                max={safeDur}
                step={0.1}
                className="studio-input mono trim-input"
                value={trimStart}
                onChange={(e) => {
                  const val = Math.max(0, Number(e.target.value) || 0);
                  onChangeTrimStart(val, false);
                }}
              />
              <button
                type="button"
                className="stl-btn btn-secondary trim-set-btn"
                title="Set start point to current playhead (I)"
                onClick={() => onChangeTrimStart(Math.round(currentTime * 10) / 10, false)}
              >
                Set to playhead
              </button>
            </div>

            <div className="trim-field">
              <label htmlFor="trim-end" className="pref-label">
                End
              </label>
              <input
                id="trim-end"
                type="number"
                min={0}
                max={safeDur}
                step={0.1}
                className="studio-input mono trim-input"
                value={trimEnd}
                onChange={(e) => {
                  const val = Math.max(0, Number(e.target.value) || 0);
                  onChangeTrimEnd(val, false);
                }}
              />
              <button
                type="button"
                className="stl-btn btn-secondary trim-set-btn"
                title="Set end point to current playhead (O)"
                onClick={() => onChangeTrimEnd(Math.round(currentTime * 10) / 10, false)}
              >
                Set to playhead
              </button>
            </div>

            {isTrimmed && (
              <button
                type="button"
                className="stl-btn btn-ghost trim-reset-btn"
                title="Reset trim points to full clip"
                onClick={onResetTrim}
              >
                <PixelReset size={13} />
                <span>Reset</span>
              </button>
            )}

            <span className="pref-hint mono trim-hint" aria-live="polite">
              {trimValid
                ? `${formatTimecode(trimStart)} → ${formatTimecode(trimEnd)} (${formatTimecode(trimSpan)}) · lossless video, starts on nearest keyframe`
                : "End must be at least 0.5s after start"}
            </span>
          </div>

          {/* Fitts's Law: Destructive 'Save & delete original' spatially separated from primary Save CTAs */}
          <div className="trim-actions-row">
            <button
              type="button"
              className="stl-btn btn-destructive trim-delete-btn"
              disabled={!trimValid || trimBusy}
              title="Save the trimmed clip and permanently delete the original after saving"
              onClick={onRequestSaveAndDelete}
            >
              <PixelTrash size={13} />
              <span>
                {trimBusy && trimActionLabel === "replace"
                  ? "Saving & deleting…"
                  : "Save & delete original"}
              </span>
            </button>

            <div className="trim-actions-primary">
              <button
                type="button"
                className={`stl-btn ${audio.isMixModified ? "btn-warning" : "btn-secondary"}`}
                disabled={!trimValid || trimBusy || trackCount === 0}
                title="Export trimmed clip with lossless video and rebuilt Master audio using your solo/mute/volume mix (keeps original separate tracks)"
                onClick={onExportWithMix}
              >
                <span>
                  {trimBusy && trimActionLabel === "mix" ? "Exporting mix…" : "Export with mix"}
                </span>
              </button>

              <button
                type="submit"
                className="stl-btn btn-primary"
                disabled={!trimValid || trimBusy}
              >
                {trimBusy && trimActionLabel === "copy" ? "Saving…" : "Save trimmed copy"}
              </button>

              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={onToggleTrimOpen}
              >
                Close
              </button>
            </div>
          </div>
        </form>
      )}
    </div>
  );
}
