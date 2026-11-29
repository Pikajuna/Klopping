import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { DitherCanvas } from "./DitherCanvas";
import {
  PixelAlert,
  PixelExternal,
  PixelFolder,
  PixelPlay,
  PixelRefresh,
  PixelTrash,
} from "./PixelIcons";
import { api, formatBytes, formatDurationCompact } from "../lib/tauri";
import type { ClipMetadata } from "../types/klopping";

interface ClipLibraryViewProps {
  clips: ClipMetadata[];
  outputDir: string;
  armed: boolean;
  onToggleArm: () => void;
  onRefresh: () => void;
  onDelete: (clip: ClipMetadata) => void;
  onOpenFolder: () => void;
  /** Lossless trim into a new file; resolves true on success. */
  onTrim: (clip: ClipMetadata, startSecs: number, endSecs: number) => Promise<boolean>;
}

type FormatFilter = "ALL" | "MP4" | "MKV" | "MOV";

/**
 * Clip thumbnail. Once the card scrolls into view it shows a cached JPEG made by the backend
 * (no video decoder in the web view); hovering plays a muted preview. Clips the backend
 * cannot decode fall back to the video element's first frame.
 */
function ClipThumb({ clip }: { clip: ClipMetadata }) {
  const boxRef = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);
  // undefined = still loading, null = no thumbnail available
  const [thumb, setThumb] = useState<string | null | undefined>(undefined);
  const [hovered, setHovered] = useState(false);

  useEffect(() => {
    const el = boxRef.current;
    if (!el || visible) return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setVisible(true);
          io.disconnect();
        }
      },
      { rootMargin: "200px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [visible]);

  useEffect(() => {
    if (!visible) return;
    let live = true;
    setThumb(undefined);
    api
      .getClipThumbnail(clip.filePath)
      .then((path) => live && setThumb(path ? api.clipMediaUrl(path) : null))
      .catch(() => live && setThumb(null));
    return () => {
      live = false;
    };
  }, [visible, clip.filePath, clip.sizeBytes]);

  const showVideo = visible && (hovered || thumb === null);

  return (
    <div
      ref={boxRef}
      className="clip-thumb-box"
      aria-hidden="true"
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
    >
      {visible && thumb && !hovered && (
        <img className="clip-thumb-video" src={thumb} alt="" loading="lazy" decoding="async" />
      )}
      {showVideo && (
        <video
          className="clip-thumb-video"
          muted
          playsInline
          autoPlay={hovered}
          loop={hovered}
          preload="metadata"
          src={`${api.clipMediaUrl(clip.filePath)}#t=0.1`}
        />
      )}
      {clip.durationHintSecs ? (
        <span className="clip-thumb-dur">{formatDurationCompact(clip.durationHintSecs)}</span>
      ) : null}
    </div>
  );
}

function formatTimecode(secs: number): string {
  const safe = Math.max(0, secs);
  const m = Math.floor(safe / 60);
  const s = safe - m * 60;
  return `${m}:${s.toFixed(1).padStart(4, "0")}`;
}

export function ClipLibraryView({
  clips,
  outputDir,
  armed,
  onToggleArm,
  onRefresh,
  onDelete,
  onOpenFolder,
  onTrim,
}: ClipLibraryViewProps) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [formatFilter, setFormatFilter] = useState<FormatFilter>("ALL");
  const [playbackVersion, setPlaybackVersion] = useState(0);
  const [playbackError, setPlaybackError] = useState<string | null>(null);
  const [pendingDelete, setPendingDelete] = useState<ClipMetadata | null>(null);
  const [contextClip, setContextClip] = useState<ClipMetadata | null>(null);
  const [trimOpen, setTrimOpen] = useState(false);
  const [trimStart, setTrimStart] = useState(0);
  const [trimEnd, setTrimEnd] = useState(0);
  const [trimBusy, setTrimBusy] = useState(false);
  const videoRef = useRef<HTMLVideoElement>(null);

  const deleteDialogRef = useRef<HTMLDialogElement>(null);
  const clipMenuAnchorRef = useRef<HTMLSpanElement>(null);
  const clipMenuPopoverRef = useRef<HTMLDivElement>(null);
  const clipMenuGroupRef = useRef<HTMLDivElement>(null);
  const contextTriggerRef = useRef<HTMLElement | null>(null);
  const contextPointRef = useRef<{ x: number; y: number }>({ x: 0, y: 0 });
  const enterMenuOnOpenRef = useRef(false);

  const filteredClips = useMemo(() => {
    if (formatFilter === "ALL") return clips;
    return clips.filter((c) => (c.format || "MP4").toUpperCase() === formatFilter);
  }, [clips, formatFilter]);

  const selectedClip = useMemo(() => {
    if (selectedId) {
      const found = clips.find((c) => c.id === selectedId);
      if (found) return found;
    }
    return filteredClips[0] ?? null;
  }, [clips, filteredClips, selectedId]);

  const playheadSecs = () => videoRef.current?.currentTime ?? 0;
  const clipLengthSecs = (clip: ClipMetadata) => {
    const d = videoRef.current?.duration;
    return d && Number.isFinite(d) ? d : clip.durationHintSecs ?? 0;
  };

  const openTrim = (clip: ClipMetadata) => {
    setTrimStart(0);
    setTrimEnd(Math.round(clipLengthSecs(clip) * 10) / 10);
    setTrimOpen(true);
  };

  const trimValid = trimEnd - trimStart >= 0.5 && trimStart >= 0;

  const submitTrim = async (clip: ClipMetadata) => {
    if (!trimValid || trimBusy) return;
    setTrimBusy(true);
    const ok = await onTrim(clip, trimStart, trimEnd);
    setTrimBusy(false);
    if (ok) setTrimOpen(false);
  };

  const selectClipForPlayback = async (clip: ClipMetadata) => {
    setTrimOpen(false);
    setSelectedId(clip.id);
    setPlaybackError(null);
    try {
      const repaired = await api.prepareClipForPlayback(clip.filePath);
      if (repaired) {
        onRefresh();
      }
      setPlaybackVersion((v) => v + 1);
    } catch (err) {
      setPlaybackError(String(err));
    }
  };

  // Auto-prepare the initially selected clip once when clips load
  const preparedFirstRef = useRef<string | null>(null);
  useEffect(() => {
    if (selectedClip && preparedFirstRef.current !== selectedClip.id) {
      preparedFirstRef.current = selectedClip.id;
      void api.prepareClipForPlayback(selectedClip.filePath).then((repaired) => {
        if (repaired) {
          onRefresh();
          setPlaybackVersion((v) => v + 1);
        }
      });
    }
  }, [selectedClip, onRefresh]);

  const requestDelete = useCallback((clip: ClipMetadata) => {
    setPendingDelete(clip);
    deleteDialogRef.current?.showModal();
  }, []);

  const handleDeleteClose = () => {
    const dlg = deleteDialogRef.current;
    if (!dlg) return;
    const action = dlg.returnValue;
    dlg.returnValue = "";
    if (action === "delete" && pendingDelete) {
      if (selectedId === pendingDelete.id) {
        setSelectedId(null);
        setPlaybackError(null);
      }
      onDelete(pendingDelete);
    }
    setPendingDelete(null);
  };

  // Light-dismiss fallback for <dialog closedby="any"> when unsupported
  useEffect(() => {
    const dlg = deleteDialogRef.current;
    if (!dlg || "closedBy" in HTMLDialogElement.prototype) return;

    const isOutside = (e: PointerEvent) => {
      const r = dlg.getBoundingClientRect();
      return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    };

    let pressedOutside = false;
    const onPointerDown = (e: PointerEvent) => {
      pressedOutside = isOutside(e);
    };
    const onPointerUp = (e: PointerEvent) => {
      if (pressedOutside && isOutside(e)) {
        dlg.close();
      }
      pressedOutside = false;
    };

    dlg.addEventListener("pointerdown", onPointerDown);
    dlg.addEventListener("pointerup", onPointerUp);
    return () => {
      dlg.removeEventListener("pointerdown", onPointerDown);
      dlg.removeEventListener("pointerup", onPointerUp);
    };
  }, []);

  const closeClipContextMenu = useCallback(
    (opts: { restoreFocus?: boolean; fromPointer?: boolean } = {}) => {
      const popover = clipMenuPopoverRef.current;
      const trigger = contextTriggerRef.current;
      if (opts.restoreFocus && trigger && trigger.isConnected) {
        try {
          trigger.focus({ focusVisible: !opts.fromPointer } as FocusOptions);
        } catch {
          trigger.focus();
        }
      }
      if (popover?.matches(":popover-open")) {
        popover.hidePopover();
      }
      setContextClip(null);
    },
    [],
  );

  // Context menu popover lifecycle, anchor-positioning fallback, and focusgroup fallback
  useEffect(() => {
    const popover = clipMenuPopoverRef.current;
    const group = clipMenuGroupRef.current;
    if (!popover || !group) return;

    const supportsAnchor =
      typeof CSS !== "undefined" &&
      typeof CSS.supports === "function" &&
      CSS.supports("position-area", "block-end");
    const supportsNativeFocusgroup = "focusGroup" in HTMLElement.prototype;

    if (!supportsNativeFocusgroup) {
      group.setAttribute("role", "menu");
      group.querySelectorAll("button:not([role])").forEach((item) => {
        item.setAttribute("role", "menuitem");
      });
    }

    const getEnabledItems = () =>
      Array.from(group.querySelectorAll<HTMLButtonElement>("button")).filter(
        (item) => !item.disabled && item.getAttribute("aria-disabled") !== "true",
      );

    const onToggle = (ev: Event) => {
      const toggleEv = ev as ToggleEvent;
      if (toggleEv.newState === "open") {
        if (!supportsAnchor) {
          const { x, y } = contextPointRef.current;
          const rect = popover.getBoundingClientRect();
          const pad = 8;
          const left = Math.max(
            pad,
            Math.min(x, window.innerWidth - rect.width - pad),
          );
          const top = Math.max(
            pad,
            Math.min(y, window.innerHeight - rect.height - pad),
          );
          popover.style.left = `${left}px`;
          popover.style.top = `${top}px`;
        }
        if (enterMenuOnOpenRef.current) {
          enterMenuOnOpenRef.current = false;
          getEnabledItems()[0]?.focus({ preventScroll: true });
        }
      } else {
        setContextClip(null);
      }
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        closeClipContextMenu({ restoreFocus: true, fromPointer: false });
        return;
      }

      if (event.key === "Tab") {
        closeClipContextMenu({ restoreFocus: false });
        return;
      }

      if (!supportsNativeFocusgroup && ["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
        const items = getEnabledItems();
        if (items.length === 0) return;
        const current = items.indexOf(document.activeElement as HTMLButtonElement);
        let next = 0;
        if (event.key === "Home") {
          next = 0;
        } else if (event.key === "End") {
          next = items.length - 1;
        } else if (current < 0) {
          next = event.key === "ArrowUp" ? items.length - 1 : 0;
        } else {
          next = (current + (event.key === "ArrowUp" ? -1 : 1) + items.length) % items.length;
        }
        event.preventDefault();
        event.stopImmediatePropagation();
        items[next].focus({ preventScroll: true });
      }
    };

    const onFocusIn = (event: FocusEvent) => {
      if (!popover.matches(":popover-open")) return;
      if (event.target instanceof Node && !popover.contains(event.target)) {
        closeClipContextMenu({ restoreFocus: false });
      }
    };

    popover.addEventListener("toggle", onToggle);
    group.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("focusin", onFocusIn);
    return () => {
      popover.removeEventListener("toggle", onToggle);
      group.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("focusin", onFocusIn);
    };
  }, [closeClipContextMenu]);

  const openClipContextMenu = (
    event: ReactMouseEvent<HTMLButtonElement>,
    clip: ClipMetadata,
  ) => {
    event.preventDefault();
    const anchor = clipMenuAnchorRef.current;
    const popover = clipMenuPopoverRef.current;
    if (!anchor || !popover) return;

    const triggerEl = event.currentTarget;
    contextTriggerRef.current = triggerEl;

    const isKeyboardOpen = event.clientX === 0 && event.clientY === 0;
    let x = event.clientX;
    let y = event.clientY;
    if (isKeyboardOpen) {
      const rect = triggerEl.getBoundingClientRect();
      x = Math.round(rect.left + rect.width * 0.5);
      y = Math.round(rect.top + rect.height * 0.5);
    }

    contextPointRef.current = { x, y };
    anchor.style.left = `${x}px`;
    anchor.style.top = `${y}px`;
    enterMenuOnOpenRef.current = isKeyboardOpen;
    setContextClip(clip);

    if (popover.matches(":popover-open")) {
      popover.hidePopover();
    }
    try {
      (popover as HTMLElement & { showPopover: (opts?: { source?: HTMLElement }) => void }).showPopover({
        source: anchor,
      });
    } catch {
      popover.showPopover();
    }
  };

  const handleMenuItemPointerMove = (event: ReactMouseEvent<HTMLButtonElement>) => {
    const item = event.currentTarget;
    if (document.activeElement !== item) {
      try {
        item.focus({ focusVisible: false, preventScroll: true } as FocusOptions);
      } catch {
        item.focus({ preventScroll: true });
      }
    }
  };

  const runMenuAction = (
    event: ReactMouseEvent<HTMLButtonElement>,
    action: (clip: ClipMetadata) => void,
    restoreFocus = true,
  ) => {
    const clip = contextClip;
    const fromPointer = event.detail !== 0;
    closeClipContextMenu({ restoreFocus, fromPointer });
    if (clip) {
      action(clip);
    }
  };

  const videoSrc = selectedClip
    ? `${api.clipMediaUrl(selectedClip.filePath)}?v=${playbackVersion}`
    : "";

  return (
    <div className="studio-split">
      {/* Left: Full Theater Video Stage + Inspector Action Bar */}
      <section className="theater-pane" aria-label="Clip player">
        <div className="theater-stage">
          {!selectedClip ? (
            <div className="theater-empty">
              <div className="theater-dither-frame">
                <DitherCanvas
                  motif="reel"
                  width={160}
                  height={88}
                  armed={armed}
                  className="theater-dither-art"
                />
                <div className="theater-dither-caption mono">
                  <span>{armed ? "[DECK :: ARMED]" : "[DECK :: IDLE]"}</span>
                  <span>1-BIT BAYER</span>
                </div>
              </div>

              <p className="theater-empty-title">No clips recorded</p>
              <p className="theater-empty-sub mono">{outputDir}</p>
              <div style={{ display: "flex", gap: 10, marginTop: 4 }}>
                {!armed && (
                  <button type="button" className="stl-btn btn-primary" onClick={onToggleArm}>
                    <PixelPlay size={13} />
                    <span>Arm Replay</span>
                  </button>
                )}
                <button type="button" className="stl-btn btn-secondary" onClick={onOpenFolder}>
                  <PixelFolder size={14} />
                  <span>Open Folder</span>
                </button>
              </div>
            </div>
          ) : playbackError ? (
            <div className="theater-error" role="alert">
              <PixelAlert size={24} style={{ color: "var(--danger)" }} />
              <span style={{ fontSize: 12.5 }}>{playbackError}</span>
              <button
                type="button"
                className="stl-btn btn-primary"
                onClick={() => void api.openClipExternal(selectedClip.filePath)}
              >
                <PixelExternal size={14} />
                <span>Open in System Player</span>
              </button>
            </div>
          ) : (
            <video
              ref={videoRef}
              key={`${selectedClip.filePath}-${playbackVersion}`}
              className="theater-video"
              controls
              playsInline
              preload="auto"
              src={videoSrc}
              onError={() =>
                setPlaybackError(
                  `Built-in player cannot decode this ${selectedClip.format || "video"} stream (e.g. HEVC without Windows HEVC extensions). Open in your system player instead.`,
                )
              }
            />
          )}
        </div>

        {selectedClip && (
          <div className="theater-bar">
            <div className="theater-meta">
              <span className="theater-filename" title={selectedClip.fileName}>
                {selectedClip.fileName}
              </span>
              <span className="theater-specs mono">
                {selectedClip.gameName ? `[${selectedClip.gameName}] · ` : ""}
                [{selectedClip.qualityLabel}] · [{(selectedClip.format || "MP4").toUpperCase()}]
                {selectedClip.durationHintSecs
                  ? ` · ${formatDurationCompact(selectedClip.durationHintSecs)}`
                  : ""}{" "}
                ·{" "}
                {formatBytes(selectedClip.sizeBytes)} ·{" "}
                {new Date(selectedClip.createdAt).toLocaleString()}
              </span>
            </div>

            <div className="theater-actions">
              <button
                type="button"
                className="stl-btn btn-secondary"
                aria-expanded={trimOpen}
                aria-controls="trim-panel"
                onClick={() => (trimOpen ? setTrimOpen(false) : openTrim(selectedClip))}
              >
                <span>Trim</span>
              </button>
              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={() => void api.openClipExternal(selectedClip.filePath)}
              >
                <PixelExternal size={14} />
                <span>Player</span>
              </button>
              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={() => void api.revealClipInExplorer(selectedClip.filePath)}
              >
                <PixelFolder size={14} />
                <span>Reveal</span>
              </button>
              <button
                type="button"
                className="stl-btn btn-destructive"
                aria-label={`Delete ${selectedClip.fileName}`}
                title="Delete clip"
                onClick={() => requestDelete(selectedClip)}
              >
                <PixelTrash size={14} />
              </button>
            </div>
          </div>
        )}

        {selectedClip && trimOpen && (
          <form
            id="trim-panel"
            className="trim-panel"
            aria-label="Trim clip"
            onSubmit={(e) => {
              e.preventDefault();
              void submitTrim(selectedClip);
            }}
          >
            <div className="trim-field">
              <label htmlFor="trim-start" className="pref-label">
                Start
              </label>
              <input
                id="trim-start"
                type="number"
                min={0}
                step={0.1}
                className="studio-input mono trim-input"
                value={trimStart}
                onChange={(e) => setTrimStart(Math.max(0, Number(e.target.value) || 0))}
              />
              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={() => setTrimStart(Math.round(playheadSecs() * 10) / 10)}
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
                step={0.1}
                className="studio-input mono trim-input"
                value={trimEnd}
                onChange={(e) => setTrimEnd(Math.max(0, Number(e.target.value) || 0))}
              />
              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={() => setTrimEnd(Math.round(playheadSecs() * 10) / 10)}
              >
                Set to playhead
              </button>
            </div>
            <span className="pref-hint mono trim-hint" aria-live="polite">
              {trimValid
                ? `${formatTimecode(trimStart)} → ${formatTimecode(trimEnd)} · lossless copy, starts on the nearest keyframe`
                : "End must be at least 0.5s after start"}
            </span>
            <div className="trim-actions">
              <button
                type="submit"
                className="stl-btn btn-primary"
                aria-disabled={!trimValid || trimBusy || undefined}
              >
                {trimBusy ? "Saving…" : "Save trimmed copy"}
              </button>
              <button type="button" className="stl-btn btn-secondary" onClick={() => setTrimOpen(false)}>
                Cancel
              </button>
            </div>
          </form>
        )}
      </section>

      {/* Right: Clip Library Rail */}
      <aside className="clip-rail" aria-label="Clip library">
        <div className="clip-rail-header">
          <div className="format-filter" role="group" aria-label="Filter by format">
            {(["ALL", "MP4", "MKV", "MOV"] as FormatFilter[]).map((fmt) => (
              <button
                key={fmt}
                type="button"
                className="filter-pill"
                aria-pressed={formatFilter === fmt}
                onClick={() => setFormatFilter(fmt)}
              >
                {fmt}
              </button>
            ))}
          </div>

          <div style={{ display: "flex", gap: 2 }}>
            <button
              type="button"
              className="win-btn"
              aria-label="Open clips folder"
              title="Open folder"
              onClick={onOpenFolder}
            >
              <PixelFolder size={14} />
            </button>
            <button
              type="button"
              className="win-btn"
              aria-label="Refresh clips"
              title="Refresh"
              onClick={onRefresh}
            >
              <PixelRefresh size={14} />
            </button>
          </div>
        </div>

        <div className="clip-list scroll-pane">
          {filteredClips.length === 0 ? (
            <div className="rail-empty-ascii mono">
              {formatFilter === "ALL" ? "[ 0 CLIPS IN VAULT ]" : `[ NO ${formatFilter} CLIPS ]`}
            </div>
          ) : (
            filteredClips.map((clip, i) => {
              const active = selectedClip?.id === clip.id;
              const isContextTarget = contextClip?.id === clip.id;
              return (
                <button
                  key={clip.id}
                  type="button"
                  className="clip-row stl-stagger"
                  style={{ ["--stl-index" as string]: Math.min(i, 6) }}
                  aria-current={active ? "true" : undefined}
                  data-context-open={isContextTarget ? "true" : undefined}
                  onClick={() => void selectClipForPlayback(clip)}
                  onContextMenu={(e) => openClipContextMenu(e, clip)}
                >
                  <ClipThumb clip={clip} />

                  <div className="clip-row-info">
                    <span className="clip-row-name" title={clip.fileName}>
                      {clip.fileName.replace(/^Klopping_/, "")}
                    </span>
                    <div className="clip-row-tags">
                      {clip.gameName && <span className="tag-chip">{clip.gameName}</span>}
                      <span className="tag-chip">{clip.qualityLabel}</span>
                      <span className="tag-chip">{(clip.format || "MP4").toUpperCase()}</span>
                      <span className="clip-row-date mono">{formatBytes(clip.sizeBytes)}</span>
                    </div>
                    <span className="clip-row-date">
                      {new Date(clip.createdAt).toLocaleTimeString([], {
                        hour: "2-digit",
                        minute: "2-digit",
                      })}
                      {" · "}
                      {new Date(clip.createdAt).toLocaleDateString()}
                    </span>
                  </div>
                </button>
              );
            })
          )}
        </div>
      </aside>

      {/* Zero-size fixed anchor placeholder immediately before its context menu popover */}
      <span ref={clipMenuAnchorRef} className="clip-context-anchor" aria-hidden="true" />
      <div
        ref={clipMenuPopoverRef}
        className="clip-context-popover"
        {...({ popover: "auto" } as Record<string, string>)}
      >
        <div
          ref={clipMenuGroupRef}
          className="clip-context-menu"
          aria-label="Clip actions"
          {...({ focusgroup: "menu nomemory" } as Record<string, string>)}
        >
          <button
            type="button"
            className="clip-menu-item"
            onPointerMove={handleMenuItemPointerMove}
            onClick={(e) => runMenuAction(e, (clip) => void selectClipForPlayback(clip))}
          >
            <PixelPlay size={13} />
            <span>Play Clip</span>
          </button>
          <button
            type="button"
            className="clip-menu-item"
            onPointerMove={handleMenuItemPointerMove}
            onClick={(e) => runMenuAction(e, (clip) => void api.openClipExternal(clip.filePath))}
          >
            <PixelExternal size={13} />
            <span>Open in Player</span>
          </button>
          <button
            type="button"
            className="clip-menu-item"
            onPointerMove={handleMenuItemPointerMove}
            onClick={(e) =>
              runMenuAction(e, (clip) => {
                void selectClipForPlayback(clip).then(() => openTrim(clip));
              })
            }
          >
            <span>Trim…</span>
          </button>
          <button
            type="button"
            className="clip-menu-item"
            onPointerMove={handleMenuItemPointerMove}
            onClick={(e) =>
              runMenuAction(e, (clip) => void api.revealClipInExplorer(clip.filePath))
            }
          >
            <PixelFolder size={13} />
            <span>Reveal in Folder</span>
          </button>
          <hr className="clip-menu-sep" />
          <button
            type="button"
            className="clip-menu-item clip-menu-item--destructive"
            onPointerMove={handleMenuItemPointerMove}
            onClick={(e) => runMenuAction(e, (clip) => requestDelete(clip), false)}
          >
            <PixelTrash size={13} />
            <span>Delete Clip</span>
          </button>
        </div>
      </div>

      {/* Compact lower destructive confirmation <dialog> — Fitts's Law spatial separation */}
      <dialog
        ref={deleteDialogRef}
        className="studio-dialog studio-dialog--delete"
        aria-labelledby="delete-dialog-title"
        onClose={handleDeleteClose}
        {...({ closedby: "any" } as Record<string, string>)}
      >
        <div className="dialog-inner dialog-inner--compact">
          <h2 id="delete-dialog-title" className="dialog-title dialog-title--compact">
            Delete clip permanently?
          </h2>
          <p className="dialog-body dialog-body--compact mono" title={pendingDelete?.fileName}>
            {pendingDelete?.fileName}
          </p>
          <form method="dialog" className="dialog-actions dialog-actions--compact">
            <button type="submit" value="delete" className="stl-btn btn-destructive">
              Delete
            </button>
            <span className="spacer" />
            <button type="submit" value="cancel" className="stl-btn btn-primary" autoFocus>
              Cancel
            </button>
          </form>
        </div>
      </dialog>
    </div>
  );
}
