import { memo, useEffect, useRef } from "react";
import type { MouseEvent as ReactMouseEvent, PointerEvent as ReactPointerEvent } from "react";
import { ClipThumb } from "./ClipThumb";
import { IconGrid } from "./Icons";
import { clipDay, clipTime, clipTitle } from "../lib/clips";
import type { ClipMetadata } from "../types/klopping";

/** Moving this far with the button held is a drag; anything less is a click on a clip. */
const DRAG_START_PX = 5;

interface ClipStripProps {
  clips: ClipMetadata[];
  activeId: string | null;
  libraryOpen: boolean;
  onSelect: (clip: ClipMetadata) => void;
  onMenu: (event: ReactMouseEvent<HTMLElement>, clip: ClipMetadata) => void;
  onToggleLibrary: () => void;
}

interface StripItemProps {
  clip: ClipMetadata;
  active: boolean;
  onSelect: (clip: ClipMetadata) => void;
  onMenu: (event: ReactMouseEvent<HTMLElement>, clip: ClipMetadata) => void;
}

const StripItem = memo(function StripItem({ clip, active, onSelect, onMenu }: StripItemProps) {
  const day = clipDay(clip);
  return (
    <li className="strip-item">
      <button
        type="button"
        className="strip-clip"
        aria-current={active ? "true" : undefined}
        aria-label={`${clipTitle(clip)}, ${day} ${clipTime(clip)}`}
        title={clipTitle(clip)}
        onClick={() => onSelect(clip)}
        onContextMenu={(e) => onMenu(e, clip)}
      >
        <span className="strip-frame">
          <ClipThumb clip={clip} />
        </span>
        <span className="strip-when">
          {day === "Today" ? clipTime(clip) : `${day} ${clipTime(clip)}`}
        </span>
      </button>
    </li>
  );
});

/** Filmstrip of every clip, under the player. Search and filters live in the library panel. */
export const ClipStrip = memo(function ClipStrip({
  clips,
  activeId,
  libraryOpen,
  onSelect,
  onMenu,
  onToggleLibrary,
}: ClipStripProps) {
  const stripRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  /** Set by a drag, so letting go over a clip does not also open it. */
  const swallowClickRef = useRef(false);

  useEffect(() => {
    listRef.current
      ?.querySelector('[aria-current="true"]')
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [activeId]);

  // A plain mouse wheel scrolls the strip sideways. React's own wheel listener is passive.
  useEffect(() => {
    const strip = stripRef.current;
    const list = listRef.current;
    if (!strip || !list) return;
    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
      e.preventDefault();
      list.scrollLeft += e.deltaY;
    };
    strip.addEventListener("wheel", onWheel, { passive: false });
    return () => strip.removeEventListener("wheel", onWheel);
  }, []);

  // Touch already scrolls by dragging; this gives the mouse the same. The window is watched
  // rather than the strip, so a quick drag that leaves the strip at once still counts.
  const startDrag = (e: ReactPointerEvent<HTMLUListElement>) => {
    if (e.pointerType !== "mouse" || e.button !== 0) return;
    const list = e.currentTarget;
    const startX = e.clientX;
    const startScroll = list.scrollLeft;
    let moved = false;

    const onMove = (ev: PointerEvent) => {
      const dx = ev.clientX - startX;
      if (!moved) {
        if (Math.abs(dx) < DRAG_START_PX) return;
        moved = true;
        swallowClickRef.current = true;
        list.setPointerCapture(ev.pointerId);
        list.dataset.dragging = "true";
      }
      list.scrollLeft = startScroll - dx;
    };
    const onEnd = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onEnd);
      window.removeEventListener("pointercancel", onEnd);
      delete list.dataset.dragging;
      // The click caused by letting go arrives before this runs.
      window.setTimeout(() => {
        swallowClickRef.current = false;
      });
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onEnd);
    window.addEventListener("pointercancel", onEnd);
  };

  return (
    <div ref={stripRef} className="clip-strip">
      <button
        type="button"
        className="stl-btn strip-all"
        aria-expanded={libraryOpen}
        aria-controls="clip-library"
        title="Search, filter and manage clips"
        onClick={onToggleLibrary}
      >
        <IconGrid size={18} />
        <span>All clips</span>
      </button>
      <ul
        ref={listRef}
        className="strip-list"
        aria-label="Clips"
        onPointerDown={startDrag}
        onClickCapture={(e) => {
          if (swallowClickRef.current) e.stopPropagation();
        }}
      >
        {clips.map((clip) => (
          <StripItem
            key={clip.id}
            clip={clip}
            active={clip.id === activeId}
            onSelect={onSelect}
            onMenu={onMenu}
          />
        ))}
      </ul>
    </div>
  );
});
