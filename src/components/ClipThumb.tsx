import { useEffect, useRef, useState } from "react";
import { IconStar } from "./Icons";
import { api, formatDurationCompact } from "../lib/tauri";
import type { ClipMetadata } from "../types/klopping";

/** Hover this long before a preview starts, so moving across the list opens no videos. */
const PREVIEW_DELAY_MS = 250;

/** Cached picture of the clip; hovering plays a silent preview. */
export function ClipThumb({ clip }: { clip: ClipMetadata }) {
  const boxRef = useRef<HTMLDivElement>(null);
  const hoverTimerRef = useRef(0);
  const [visible, setVisible] = useState(false);
  // undefined = still loading, null = this PC cannot make a thumbnail for the clip
  const [thumb, setThumb] = useState<string | null | undefined>(undefined);
  const [previewing, setPreviewing] = useState(false);

  useEffect(() => {
    const el = boxRef.current;
    if (!el || visible) return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) setVisible(true);
      },
      { rootMargin: "200px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [visible]);

  useEffect(() => {
    if (!visible) return;
    let live = true;
    api
      .getClipThumbnail(clip.filePath)
      .then((path) => live && setThumb(path ? api.clipMediaUrl(path) : null))
      .catch(() => live && setThumb(null));
    return () => {
      live = false;
    };
  }, [visible, clip.filePath, clip.sizeBytes]);

  useEffect(() => () => window.clearTimeout(hoverTimerRef.current), []);

  return (
    <div
      ref={boxRef}
      className="clip-thumb-box"
      aria-hidden="true"
      onMouseEnter={() => {
        hoverTimerRef.current = window.setTimeout(() => setPreviewing(true), PREVIEW_DELAY_MS);
      }}
      onMouseLeave={() => {
        window.clearTimeout(hoverTimerRef.current);
        setPreviewing(false);
      }}
    >
      {thumb && <img className="clip-thumb-video" src={thumb} alt="" decoding="async" />}
      {visible && (previewing || thumb === null) && (
        <video
          className="clip-thumb-video clip-thumb-preview"
          muted
          playsInline
          autoPlay={previewing}
          loop={previewing}
          preload="metadata"
          src={`${api.clipMediaUrl(clip.filePath)}#t=0.1`}
        />
      )}
      {clip.favorite && <IconStar size={16} filled className="clip-thumb-star" />}
      {clip.durationHintSecs ? (
        <span className="clip-thumb-dur">{formatDurationCompact(clip.durationHintSecs)}</span>
      ) : null}
    </div>
  );
}
