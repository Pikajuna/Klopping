import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { RenameDialog, ShareDialog, type ShareRequest } from "./ClipDialogs";
import { ClipMenu, type ClipMenuHandle } from "./ClipMenu";
import { ClipRail } from "./ClipRail";
import { ClipStrip } from "./ClipStrip";
import { ClipTimelineDock } from "./ClipTimelineDock";
import {
  IconAlert,
  IconExternal,
  IconLogo,
  IconMore,
  IconPlay,
  IconShare,
  IconStar,
  IconTracks,
  IconTrim,
} from "./Icons";
import { useClipAudioEngine } from "../hooks/useClipAudioEngine";
import { useIdle } from "../hooks/useIdle";
import { clipDay, clipTime, clipTitle, gameLabel } from "../lib/clips";
import { createPlayhead } from "../lib/playhead";
import { api, formatBytes, formatDurationCompact } from "../lib/tauri";
import type { ClipMetadata, TrimClipOptions } from "../types/klopping";

interface ClipLibraryViewProps {
  clips: ClipMetadata[];
  loading: boolean;
  armed: boolean;
  hotkey: string;
  replaySecs: number;
  onToggleArm: () => void;
  onRefresh: () => void;
  /** Hides the clips at once and moves them to the Recycle Bin unless the user undoes it. */
  onDelete: (clips: ClipMetadata[]) => void;
  onRename: (clip: ClipMetadata, title: string) => void;
  onFavorite: (clips: ClipMetadata[], favorite: boolean) => void;
  onOpenFolder: () => void;
  onTrim: (
    clip: ClipMetadata,
    startSecs: number,
    endSecs: number,
    options: TrimClipOptions,
  ) => Promise<ClipMetadata | null>;
  onShare: (request: ShareRequest, maxMb: number) => Promise<boolean>;
}

/** Playing with the mouse still for this long leaves only the picture. */
const HIDE_CONTROLS_MS = 2500;

const round1 = (secs: number) => Math.round(secs * 10) / 10;

export const ClipLibraryView = memo(function ClipLibraryView({
  clips,
  loading,
  armed,
  hotkey,
  replaySecs,
  onToggleArm,
  onRefresh,
  onDelete,
  onRename,
  onFavorite,
  onOpenFolder,
  onTrim,
  onShare,
}: ClipLibraryViewProps) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  /** The selected clip's path once the backend has checked it is safe to play. */
  const [readyPath, setReadyPath] = useState<string | null>(null);
  const [playbackError, setPlaybackError] = useState<string | null>(null);
  // One panel at a time, so the video never gets squeezed.
  const [panel, setPanel] = useState<"trim" | "audio" | "library" | null>(null);
  const [trimStart, setTrimStart] = useState(0);
  const [trimEnd, setTrimEnd] = useState(0);
  const [trimBusy, setTrimBusy] = useState(false);
  const [duration, setDuration] = useState(0);
  const [isPlaying, setIsPlaying] = useState(false);
  const [loopSelection, setLoopSelection] = useState(false);
  const [speed, setSpeed] = useState(1);
  const [fullscreen, setFullscreen] = useState(false);
  const [renaming, setRenaming] = useState<ClipMetadata | null>(null);
  const [sharing, setSharing] = useState<ShareRequest | null>(null);

  const [playhead] = useState(createPlayhead);
  const videoRef = useRef<HTMLVideoElement>(null);
  const menuRef = useRef<ClipMenuHandle>(null);
  const trimTouchedRef = useRef(false);

  // When the open clip is deleted, its neighbour takes over.
  const lastIndexRef = useRef(0);
  const selectedClip = useMemo(
    () =>
      clips.find((c) => c.id === selectedId) ??
      clips[Math.min(lastIndexRef.current, clips.length - 1)] ??
      null,
    [clips, selectedId],
  );
  // Pin the choice, so a clip saved with the hotkey never replaces the one being watched.
  useEffect(() => {
    if (!selectedClip) return;
    lastIndexRef.current = clips.indexOf(selectedClip);
    setSelectedId(selectedClip.id);
  }, [clips, selectedClip]);
  const clipPath = selectedClip?.filePath ?? null;
  const hintSecs = selectedClip?.durationHintSecs ?? 0;
  const playable = readyPath !== null && readyPath === clipPath && !playbackError;
  const audio = useClipAudioEngine(playable ? readyPath : null, videoRef);

  // Newly selected clip: reset the player, let the backend check (and if needed repair) the
  // file, and only then load it, so every clip loads exactly once.
  useEffect(() => {
    trimTouchedRef.current = false;
    playhead.set(0);
    setReadyPath(null);
    setPlaybackError(null);
    setIsPlaying(false);
    setDuration(0);
    setTrimStart(0);
    setTrimEnd(0);
    setPanel((p) => (p === "trim" ? null : p));
    if (!clipPath) return;
    let live = true;
    api
      .prepareClipForPlayback(clipPath)
      .then((repaired) => {
        if (!live) return;
        setReadyPath(clipPath);
        if (repaired) onRefresh();
      })
      .catch((err) => live && setPlaybackError(String(err)));
    return () => {
      live = false;
    };
  }, [clipPath, onRefresh, playhead]);

  // Use the best length known so far until the video reports its own.
  const analyzedSecs = audio.analysis?.durationSecs ?? 0;
  const knownDuration = duration || analyzedSecs || hintSecs;
  useEffect(() => {
    if (!trimTouchedRef.current) setTrimEnd(round1(knownDuration));
  }, [clipPath, knownDuration]);

  // Video event handlers read these through a ref, so changing the trim range or loop does
  // not detach and re-attach every listener.
  const range = useRef({ loop: false, start: 0, end: 0 });
  range.current = { loop: loopSelection, start: trimStart, end: trimEnd };
  const loopRange = () => {
    const { loop, start, end } = range.current;
    return loop && end > start + 0.4 ? { start, end } : null;
  };

  useEffect(() => {
    const video = videoRef.current;
    if (!video || !playable) return;
    let rafId = 0;

    const syncDuration = () => {
      if (Number.isFinite(video.duration) && video.duration > 0) setDuration(video.duration);
    };
    // Runs only while the clip plays.
    const tick = () => {
      const loop = loopRange();
      if (loop && video.currentTime >= loop.end) video.currentTime = loop.start;
      playhead.set(video.currentTime);
      rafId = window.requestAnimationFrame(tick);
    };
    const onPlay = () => {
      setIsPlaying(true);
      window.cancelAnimationFrame(rafId);
      rafId = window.requestAnimationFrame(tick);
    };
    const onStop = () => {
      setIsPlaying(false);
      window.cancelAnimationFrame(rafId);
      playhead.set(video.currentTime);
    };
    const onEnded = () => {
      const loop = loopRange();
      onStop();
      // A selection that reaches the end of the clip stops here instead of in `tick`.
      if (loop) {
        video.currentTime = loop.start;
        void video.play().catch(() => {});
      }
    };

    syncDuration();
    video.addEventListener("loadedmetadata", syncDuration);
    video.addEventListener("durationchange", syncDuration);
    video.addEventListener("play", onPlay);
    video.addEventListener("pause", onStop);
    video.addEventListener("ended", onEnded);
    return () => {
      window.cancelAnimationFrame(rafId);
      video.removeEventListener("loadedmetadata", syncDuration);
      video.removeEventListener("durationchange", syncDuration);
      video.removeEventListener("play", onPlay);
      video.removeEventListener("pause", onStop);
      video.removeEventListener("ended", onEnded);
    };
  }, [playable, clipPath, playhead]);

  useEffect(() => {
    if (videoRef.current) {
      videoRef.current.defaultPlaybackRate = speed;
      videoRef.current.playbackRate = speed;
    }
  }, [speed, playable, clipPath]);

  // Closing to the tray hides the window but would leave the clip's sound playing.
  useEffect(() => {
    const unlisten = listen("klopping://window-hidden", () => videoRef.current?.pause());
    return () => void unlisten.then((f) => f());
  }, []);

  const canPlay = selectedClip !== null && !playbackError;
  const showFullscreen = fullscreen && canPlay;
  const editing = canPlay && (panel === "trim" || panel === "audio");
  const idle = useIdle(isPlaying && panel === null && !renaming && !sharing, HIDE_CONTROLS_MS);
  useEffect(() => {
    if (!showFullscreen) return;
    void getCurrentWindow().setFullscreen(true).catch(() => {});
    return () => void getCurrentWindow().setFullscreen(false).catch(() => {});
  }, [showFullscreen]);

  const togglePlay = useCallback(() => {
    const video = videoRef.current;
    if (!video || !playable) return;
    if (video.paused || video.ended) {
      const loop = loopRange();
      if (loop && (video.currentTime < loop.start || video.currentTime >= loop.end - 0.05)) {
        video.currentTime = loop.start;
      }
      void video.play().catch(() => {});
    } else {
      video.pause();
    }
  }, [playable]);
  const togglePanel = (next: "trim" | "audio" | "library") =>
    setPanel((p) => (p === next ? null : next));

  const seek = useCallback(
    (secs: number) => {
      const clamped = Math.max(0, Math.min(secs, knownDuration));
      if (videoRef.current) videoRef.current.currentTime = clamped;
      playhead.set(clamped);
    },
    [knownDuration, playhead],
  );

  const changeTrimStart = useCallback((secs: number) => {
    trimTouchedRef.current = true;
    setTrimStart(Math.max(0, secs));
  }, []);
  const changeTrimEnd = useCallback((secs: number) => {
    trimTouchedRef.current = true;
    setTrimEnd(Math.max(0, secs));
  }, []);
  const resetTrim = useCallback(() => {
    trimTouchedRef.current = false;
    setTrimStart(0);
    setTrimEnd(round1(knownDuration));
  }, [knownDuration]);

  const openShare = useCallback(
    (clip: ClipMetadata) => {
      const whole = clip.durationHintSecs ?? 0;
      const isOpenClip = clip.id === selectedClip?.id;
      const partial =
        isOpenClip && trimTouchedRef.current && trimEnd - trimStart >= 0.5 && knownDuration > 0;
      setSharing({
        clip,
        startSecs: partial ? trimStart : 0,
        endSecs: partial ? trimEnd : isOpenClip ? knownDuration : whole,
        partial,
      });
    },
    [knownDuration, selectedClip?.id, trimEnd, trimStart],
  );

  const deleteClips = useCallback((list: ClipMetadata[]) => onDelete(list), [onDelete]);
  const closeLibrary = useCallback(() => setPanel((p) => (p === "library" ? null : p)), []);
  const selectClip = useCallback((clip: ClipMetadata) => setSelectedId(clip.id), []);
  const openMenu = useCallback(
    (event: ReactMouseEvent<HTMLElement>, clip: ClipMetadata) => menuRef.current?.open(event, clip),
    [],
  );

  const saveTrim = async (options: { includeMix: boolean; deleteOriginal: boolean }) => {
    if (!selectedClip || trimBusy) return;
    setTrimBusy(true);
    const created = await onTrim(selectedClip, trimStart, trimEnd, {
      audioMix: options.includeMix ? audio.mixSpecs : undefined,
      deleteOriginal: options.deleteOriginal,
    });
    setTrimBusy(false);
    if (created) setSelectedId(created.id);
  };

  // Player shortcuts. The latest state is read through a ref, so there is one listener.
  const onKey = (e: KeyboardEvent) => {
    const target = e.target as HTMLElement | null;
    if (!selectedClip || e.metaKey || e.ctrlKey || e.altKey) return;
    if (target?.closest("input, textarea, select, dialog[open], [popover]")) return;
    const onSlider = target?.getAttribute("role") === "slider";
    const key = e.key.toLowerCase();
    if (key === "delete") {
      e.preventDefault();
      deleteClips([selectedClip]);
      return;
    }
    if (!playable) return;
    const actions: Record<string, () => void> = {
      k: togglePlay,
      i: () => {
        changeTrimStart(round1(playhead.get()));
        setPanel("trim");
      },
      o: () => {
        changeTrimEnd(round1(playhead.get()));
        setPanel("trim");
      },
      m: () => audio.setPreviewMuted(!audio.previewMuted),
      l: () => setLoopSelection((v) => !v),
      f: () => setFullscreen((v) => !v),
      ",": () => seek(playhead.get() - 1 / 60),
      ".": () => seek(playhead.get() + 1 / 60),
    };
    if (showFullscreen) actions.escape = () => setFullscreen(false);
    if (target?.tagName !== "BUTTON") actions[" "] = togglePlay;
    if (!onSlider) {
      actions.arrowleft = () => seek(playhead.get() - (e.shiftKey ? 5 : 1));
      actions.arrowright = () => seek(playhead.get() + (e.shiftKey ? 5 : 1));
    }
    const action = actions[key];
    if (action) {
      e.preventDefault();
      action();
    }
  };
  const onKeyRef = useRef(onKey);
  onKeyRef.current = onKey;
  useEffect(() => {
    const handler = (e: KeyboardEvent) => onKeyRef.current(e);
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, []);

  return (
    <div className="studio-split" data-library={panel === "library" ? "open" : undefined}>
      <ClipRail
        open={panel === "library"}
        onClose={closeLibrary}
        clips={clips}
        loading={loading}
        activeId={selectedClip?.id ?? null}
        onSelect={selectClip}
        onMenu={openMenu}
        onDeleteMany={deleteClips}
        onFavoriteMany={onFavorite}
        onOpenFolder={onOpenFolder}
        onRefresh={onRefresh}
      />

      <section
        className="theater-pane"
        aria-label="Clip player"
        data-editing={editing ? "true" : undefined}
        data-fullscreen={showFullscreen ? "true" : undefined}
        data-idle={idle ? "true" : undefined}
      >
        <div className="theater-stage">
          {!selectedClip ? (
            loading ? null : (
              <div className="theater-empty">
                <IconLogo size={96} className="theater-empty-mark" />
                <p className="theater-empty-title">No clips yet</p>
                <p className="theater-empty-sub">
                  {armed
                    ? `Play something, then press ${hotkey} to save the last ${formatDurationCompact(replaySecs)}.`
                    : "Start replay, then save the moments you want to keep."}
                </p>
                {!armed && (
                  <button type="button" className="stl-btn btn-primary" onClick={onToggleArm}>
                    <IconPlay size={13} />
                    <span>Start replay</span>
                  </button>
                )}
              </div>
            )
          ) : playbackError ? (
            <div className="theater-error" role="alert">
              <IconAlert size={24} style={{ color: "var(--danger)" }} />
              <span>{playbackError}</span>
              <button
                type="button"
                className="stl-btn btn-primary"
                onClick={() => void api.openClipExternal(selectedClip.filePath)}
              >
                <IconExternal size={14} />
                <span>Open in system player</span>
              </button>
            </div>
          ) : (
            playable && (
              <div
                className="theater-video-wrap"
                onClick={togglePlay}
                onDoubleClick={() => setFullscreen((v) => !v)}
              >
                <video
                  ref={videoRef}
                  key={readyPath}
                  className="theater-video"
                  playsInline
                  preload="auto"
                  src={api.clipMediaUrl(readyPath)}
                  onError={() =>
                    setPlaybackError(
                      "Klopping can't play this clip here. HEVC and AV1 clips need the matching video extension from the Microsoft Store.",
                    )
                  }
                />
                <span
                  className="stage-play"
                  data-playing={isPlaying ? "true" : undefined}
                  aria-hidden="true"
                >
                  <IconPlay size={30} />
                </span>
              </div>
            )
          )}
        </div>

        {selectedClip && (
          <div className="theater-controls">
            <header className="clip-header">
              <div className="clip-header-text">
                <h1 className="clip-header-title" title={selectedClip.fileName}>
                  {clipTitle(selectedClip)}
                </h1>
                <p className="clip-header-meta">
                  {selectedClip.title && selectedClip.gameName
                    ? `${gameLabel(selectedClip.gameName)}, `
                    : ""}
                  {clipDay(selectedClip)}, {clipTime(selectedClip)}
                  {knownDuration > 0 && `, ${formatDurationCompact(knownDuration)}`}
                  {`, ${selectedClip.qualityLabel}, ${formatBytes(selectedClip.sizeBytes)}`}
                </p>
              </div>
              <div className="clip-header-actions" role="group" aria-label="Clip actions">
                <button
                  type="button"
                  className="stl-btn btn-overlay"
                  aria-label="Favorite"
                  aria-pressed={selectedClip.favorite}
                  title={selectedClip.favorite ? "Remove favorite" : "Add favorite"}
                  onClick={() => onFavorite([selectedClip], !selectedClip.favorite)}
                >
                  <IconStar size={16} filled={selectedClip.favorite} />
                </button>
                {canPlay && (
                  <>
                    <button
                      type="button"
                      className="stl-btn btn-overlay"
                      aria-expanded={panel === "audio"}
                      aria-controls="clip-audio-tracks-drawer"
                      onClick={() => togglePanel("audio")}
                    >
                      <IconTracks size={14} />
                      <span>Audio</span>
                      {audio.isMixModified && (
                        <span className="mix-dirty-dot" role="img" aria-label="Mix changed" />
                      )}
                    </button>
                    <button
                      type="button"
                      className="stl-btn btn-overlay"
                      aria-expanded={panel === "trim"}
                      aria-controls="trim-panel"
                      onClick={() => togglePanel("trim")}
                    >
                      <IconTrim size={14} />
                      <span>Trim</span>
                    </button>
                  </>
                )}
                <button
                  type="button"
                  className="stl-btn btn-overlay"
                  onClick={() => openShare(selectedClip)}
                >
                  <IconShare size={14} />
                  <span>Share</span>
                </button>
                <button
                  type="button"
                  className="stl-btn btn-overlay"
                  aria-label="More clip actions"
                  aria-haspopup="menu"
                  title="More"
                  onClick={(e) => openMenu(e, selectedClip)}
                >
                  <IconMore size={16} />
                </button>
              </div>
            </header>

            {canPlay && (
              <ClipTimelineDock
                key={selectedClip.id}
                playhead={playhead}
                duration={knownDuration}
                isPlaying={isPlaying}
                loopSelection={loopSelection}
                trimOpen={panel === "trim"}
                tracksOpen={panel === "audio"}
                trimStart={trimStart}
                trimEnd={trimEnd}
                trimBusy={trimBusy}
                speed={speed}
                fullscreen={showFullscreen}
                audio={audio}
                onTogglePlay={togglePlay}
                onSeek={seek}
                onToggleLoop={() => setLoopSelection((v) => !v)}
                onOpenTrim={() => setPanel("trim")}
                onChangeTrimStart={changeTrimStart}
                onChangeTrimEnd={changeTrimEnd}
                onResetTrim={resetTrim}
                onChangeSpeed={setSpeed}
                onToggleFullscreen={() => setFullscreen((v) => !v)}
                onSave={(options) => void saveTrim(options)}
              />
            )}

            {!editing && (
              <ClipStrip
                clips={clips}
                activeId={selectedClip.id}
                libraryOpen={panel === "library"}
                onSelect={selectClip}
                onMenu={openMenu}
                onToggleLibrary={() => togglePanel("library")}
              />
            )}
          </div>
        )}
      </section>

      <ClipMenu
        ref={menuRef}
        onRename={setRenaming}
        onShare={openShare}
        onToggleFavorite={(clip) => onFavorite([clip], !clip.favorite)}
        onDelete={(clip) => deleteClips([clip])}
      />
      <RenameDialog clip={renaming} onClose={() => setRenaming(null)} onRename={onRename} />
      <ShareDialog request={sharing} onClose={() => setSharing(null)} onExport={onShare} />
    </div>
  );
});
