import { normalizeSearch } from "./tauri";
import type { ClipMetadata } from "../types/klopping";

export type ClipSort = "newest" | "oldest" | "largest" | "longest";

/** "VALORANT-Win64-Shipping" -> "VALORANT", "Counter-Strike-2" -> "Counter Strike 2". */
export function gameLabel(gameName: string): string {
  return gameName.replace(/-Win(64|32)(-Shipping)?$/i, "").replace(/[-_]+/g, " ").trim() || gameName;
}

/** What to call a clip: the user's title, else the game, else a plain word. */
export function clipTitle(clip: ClipMetadata): string {
  if (clip.title) return clip.title;
  if (clip.gameName) return gameLabel(clip.gameName);
  return clip.fileName.startsWith("Klopping_") ? "Desktop" : clip.fileName.replace(/\.[^.]+$/, "");
}

/** How a clip was made, for clips derived from another one. */
export function clipVariant(clip: ClipMetadata): string | null {
  if (/_share-\d+MB(_\d+)?\.[^.]+$/.test(clip.fileName)) return "Shared";
  if (/_(trim|mix)_\d+s(_\d+)?\.[^.]+$/.test(clip.fileName)) return "Trimmed";
  return null;
}

const timeFormat = new Intl.DateTimeFormat([], { hour: "2-digit", minute: "2-digit" });
const dayFormat = new Intl.DateTimeFormat([], { weekday: "short", day: "numeric", month: "short" });
const oldDayFormat = new Intl.DateTimeFormat([], { day: "numeric", month: "short", year: "numeric" });

export function clipTime(clip: ClipMetadata): string {
  return timeFormat.format(new Date(clip.createdAt));
}

/** "Today", "Yesterday", "Mon, 15 Dec" or "15 Dec 2025". */
export function clipDay(clip: ClipMetadata, now = new Date()): string {
  const d = new Date(clip.createdAt);
  const midnight = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((midnight(now) - midnight(d)) / 86_400_000);
  if (days === 0) return "Today";
  if (days === 1) return "Yesterday";
  return (d.getFullYear() === now.getFullYear() ? dayFormat : oldDayFormat).format(d);
}

export interface ClipFilter {
  query: string;
  game: string;
  favoritesOnly: boolean;
  sort: ClipSort;
}

export function filterClips(clips: ClipMetadata[], f: ClipFilter): ClipMetadata[] {
  const words = normalizeSearch(f.query).split(" ").filter(Boolean);
  const out = clips.filter((c) => {
    if (f.favoritesOnly && !c.favorite) return false;
    if (f.game && c.gameName !== f.game) return false;
    if (words.length === 0) return true;
    const text = normalizeSearch(
      `${clipTitle(c)} ${c.gameName ?? ""} ${c.fileName} ${c.format} ${c.qualityLabel} ${clipDay(c)}`,
    );
    return words.every((w) => text.includes(w));
  });
  const time = (c: ClipMetadata) => new Date(c.createdAt).getTime();
  switch (f.sort) {
    case "newest":
      return out.sort((a, b) => time(b) - time(a));
    case "oldest":
      return out.sort((a, b) => time(a) - time(b));
    case "largest":
      return out.sort((a, b) => b.sizeBytes - a.sizeBytes);
    case "longest":
      return out.sort((a, b) => (b.durationHintSecs ?? 0) - (a.durationHintSecs ?? 0));
  }
}

/** Keep the old object for every unchanged clip, so its card does not re-render. */
export function reconcileClips(prev: ClipMetadata[], next: ClipMetadata[]): ClipMetadata[] {
  const old = new Map(prev.map((c) => [c.id, c]));
  let changed = prev.length !== next.length;
  const merged = next.map((c, i) => {
    const before = old.get(c.id);
    const same =
      before && (Object.keys(c) as Array<keyof ClipMetadata>).every((k) => before[k] === c[k]);
    if (!same || prev[i] !== before) changed = true;
    return same ? before : c;
  });
  return changed ? merged : prev;
}
