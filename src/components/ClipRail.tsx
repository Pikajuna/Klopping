import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { PixelFolder, PixelRefresh, PixelStar } from "./PixelIcons";
import { api, formatBytes, formatDurationCompact } from "../lib/tauri";
import {
  clipDay,
  clipTime,
  clipTitle,
  clipVariant,
  filterClips,
  gameLabel,
  type ClipSort,
} from "../lib/clips";
import type { ClipMetadata } from "../types/klopping";

/** Rounded: cards are for scanning, the header has the exact size. */
function formatSize(bytes: number): string {
  const mb = bytes / 1024 ** 2;
  if (mb < 1) return formatBytes(bytes);
  return mb < 1000 ? `${Math.round(mb)} MB` : `${(mb / 1024).toFixed(1)} GB`;
}

/** Hover this long before a preview starts, so moving across the list opens no videos. */
const PREVIEW_DELAY_MS = 250;

/** Cached picture of the clip; hovering plays a silent preview. */
function ClipThumb({ clip }: { clip: ClipMetadata }) {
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
      {clip.favorite && <PixelStar size={16} filled className="clip-thumb-star" />}
      {clip.durationHintSecs ? (
        <span className="clip-thumb-dur">{formatDurationCompact(clip.durationHintSecs)}</span>
      ) : null}
    </div>
  );
}

interface ClipCardProps {
  clip: ClipMetadata;
  active: boolean;
  picked: boolean;
  onClick: (event: ReactMouseEvent<HTMLElement>, clip: ClipMetadata) => void;
  onMenu: (event: ReactMouseEvent<HTMLElement>, clip: ClipMetadata) => void;
}

const ClipCard = memo(function ClipCard({ clip, active, picked, onClick, onMenu }: ClipCardProps) {
  const variant = clipVariant(clip);
  return (
    <li className="clip-item">
      <button
        type="button"
        className="clip-row"
        aria-current={active ? "true" : undefined}
        data-picked={picked ? "true" : undefined}
        title={clip.fileName}
        onClick={(e) => onClick(e, clip)}
        onContextMenu={(e) => onMenu(e, clip)}
      >
        <ClipThumb clip={clip} />
        <span className="clip-row-info">
          <span className="clip-row-name">{clipTitle(clip)}</span>
          <span className="clip-row-meta">
            {clipTime(clip)} · {formatSize(clip.sizeBytes)}
          </span>
          {variant && <span className="clip-row-meta">{variant}</span>}
        </span>
      </button>
    </li>
  );
});

interface ClipRailProps {
  clips: ClipMetadata[];
  loading: boolean;
  activeId: string | null;
  onSelect: (clip: ClipMetadata) => void;
  onMenu: (event: ReactMouseEvent<HTMLElement>, clip: ClipMetadata) => void;
  onDeleteMany: (clips: ClipMetadata[]) => void;
  onFavoriteMany: (clips: ClipMetadata[], favorite: boolean) => void;
  onOpenFolder: () => void;
  onRefresh: () => void;
}

/** Searchable clip list, grouped by day. Ctrl- or Shift-click picks several clips. */
export const ClipRail = memo(function ClipRail({
  clips,
  loading,
  activeId,
  onSelect,
  onMenu,
  onDeleteMany,
  onFavoriteMany,
  onOpenFolder,
  onRefresh,
}: ClipRailProps) {
  const [query, setQuery] = useState("");
  const [game, setGame] = useState("");
  const [favoritesOnly, setFavoritesOnly] = useState(false);
  const [sort, setSort] = useState<ClipSort>("newest");
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const anchorRef = useRef<string | null>(null);

  const games = useMemo(
    () => [...new Set(clips.map((c) => c.gameName).filter((g): g is string => Boolean(g)))].sort(),
    [clips],
  );
  // The chosen game disappears when its last clip is deleted.
  const activeGame = games.includes(game) ? game : "";

  const shown = useMemo(
    () => filterClips(clips, { query, game: activeGame, favoritesOnly, sort }),
    [clips, query, activeGame, favoritesOnly, sort],
  );
  const groups = useMemo(() => {
    if (sort === "largest" || sort === "longest") return [{ day: "", clips: shown }];
    const out: Array<{ day: string; clips: ClipMetadata[] }> = [];
    const now = new Date();
    for (const clip of shown) {
      const day = clipDay(clip, now);
      const last = out[out.length - 1];
      if (last?.day === day) last.clips.push(clip);
      else out.push({ day, clips: [clip] });
    }
    return out;
  }, [shown, sort]);

  const pickedClips = useMemo(() => shown.filter((c) => picked.has(c.id)), [shown, picked]);
  const totalBytes = useMemo(() => shown.reduce((sum, c) => sum + c.sizeBytes, 0), [shown]);

  // Read through a ref so `handleClick` stays stable and cards are not re-rendered.
  const latest = useRef({ shown, activeId, onSelect });
  latest.current = { shown, activeId, onSelect };
  const handleClick = useCallback((e: ReactMouseEvent<HTMLElement>, clip: ClipMetadata) => {
    const { shown: list, activeId: current, onSelect: select } = latest.current;
    const anchor = anchorRef.current ?? current;
    if (e.shiftKey && anchor) {
      const a = list.findIndex((c) => c.id === anchor);
      const b = list.findIndex((c) => c.id === clip.id);
      if (a >= 0 && b >= 0) {
        setPicked(new Set(list.slice(Math.min(a, b), Math.max(a, b) + 1).map((c) => c.id)));
        return;
      }
    }
    anchorRef.current = clip.id;
    if (e.ctrlKey || e.metaKey) {
      setPicked((prev) => {
        const next = new Set(prev);
        // The open clip counts as the first pick.
        if (next.size === 0 && current && current !== clip.id) next.add(current);
        if (!next.delete(clip.id)) next.add(clip.id);
        return next;
      });
      return;
    }
    setPicked((prev) => (prev.size === 0 ? prev : new Set()));
    select(clip);
  }, []);

  const clearPicked = () => setPicked(new Set());
  const allFavorite = pickedClips.length > 0 && pickedClips.every((c) => c.favorite);
  const filtering = Boolean(query.trim() || activeGame || favoritesOnly);

  return (
    <aside className="clip-rail" aria-label="Clip library">
      <div className="clip-rail-header">
        <div className="rail-row">
          <input
            type="search"
            className="studio-input rail-search"
            placeholder="Search clips"
            aria-label="Search clips"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <button
            type="button"
            className="win-btn"
            aria-label="Show favorites only"
            aria-pressed={favoritesOnly}
            title="Favorites only"
            onClick={() => setFavoritesOnly((v) => !v)}
          >
            <PixelStar size={16} filled={favoritesOnly} />
          </button>
        </div>
        <div className="rail-row">
          <select
            className="studio-input rail-select"
            aria-label="Game"
            value={activeGame}
            onChange={(e) => setGame(e.target.value)}
          >
            <option value="">All games</option>
            {games.map((g) => (
              <option key={g} value={g}>
                {gameLabel(g)}
              </option>
            ))}
          </select>
          <select
            className="studio-input rail-select"
            aria-label="Sort by"
            value={sort}
            onChange={(e) => setSort(e.target.value as ClipSort)}
          >
            <option value="newest">Newest</option>
            <option value="oldest">Oldest</option>
            <option value="largest">Largest</option>
            <option value="longest">Longest</option>
          </select>
        </div>
      </div>

      <div className="clip-list scroll-pane">
        {shown.length === 0 ? (
          <div className="rail-empty">
            {loading ? (
              "Loading clips…"
            ) : filtering ? (
              <>
                <span>No clips match.</span>
                <button
                  type="button"
                  className="stl-btn btn-secondary"
                  onClick={() => {
                    setQuery("");
                    setGame("");
                    setFavoritesOnly(false);
                  }}
                >
                  Clear filters
                </button>
              </>
            ) : (
              "Saved clips show up here."
            )}
          </div>
        ) : (
          groups.map((group) => (
            <section key={group.day || "all"} className="clip-group">
              {group.day && <h2 className="clip-day">{group.day}</h2>}
              <ul className="clip-group-list">
                {group.clips.map((clip) => (
                  <ClipCard
                    key={clip.id}
                    clip={clip}
                    active={clip.id === activeId}
                    picked={picked.has(clip.id)}
                    onClick={handleClick}
                    onMenu={onMenu}
                  />
                ))}
              </ul>
            </section>
          ))
        )}
      </div>

      {pickedClips.length > 1 ? (
        <div className="rail-footer" role="toolbar" aria-label="Selected clips">
          <span className="rail-footer-text">{pickedClips.length} selected</span>
          <button
            type="button"
            className="win-btn"
            aria-label={allFavorite ? "Remove from favorites" : "Add to favorites"}
            title={allFavorite ? "Remove from favorites" : "Add to favorites"}
            onClick={() => onFavoriteMany(pickedClips, !allFavorite)}
          >
            <PixelStar size={16} filled={allFavorite} />
          </button>
          <button type="button" className="stl-btn btn-ghost" onClick={clearPicked}>
            Cancel
          </button>
          <button
            type="button"
            className="stl-btn btn-destructive"
            onClick={() => {
              onDeleteMany(pickedClips);
              clearPicked();
            }}
          >
            Delete
          </button>
        </div>
      ) : (
        <div className="rail-footer">
          <span className="rail-footer-text">
            {shown.length} {shown.length === 1 ? "clip" : "clips"} · {formatBytes(totalBytes)}
          </span>
          <button
            type="button"
            className="win-btn"
            aria-label="Open clips folder"
            title="Open clips folder"
            onClick={onOpenFolder}
          >
            <PixelFolder size={16} />
          </button>
          <button
            type="button"
            className="win-btn"
            aria-label="Refresh clips"
            title="Refresh"
            onClick={onRefresh}
          >
            <PixelRefresh size={16} />
          </button>
        </div>
      )}
    </aside>
  );
});
