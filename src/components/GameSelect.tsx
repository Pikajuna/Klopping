import { useEffect, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { IconGrid } from "./Icons";
import { gameLabel } from "../lib/clips";
import { api } from "../lib/tauri";

/** Escape in an open list closes only that list, not the panel around it. */
export function keepEscapeInOpenList(e: ReactKeyboardEvent<HTMLSelectElement>) {
  if (e.key === "Escape" && CSS.supports("selector(:open)") && e.currentTarget.matches(":open")) {
    e.stopPropagation();
  }
}

/** The game's own icon, or its first letter when the program cannot be found. */
function GameIcon({ game, path }: { game: string; path?: string }) {
  const [broken, setBroken] = useState(false);
  if (path && !broken) {
    return (
      <img className="game-icon" src={api.clipMediaUrl(path)} alt="" onError={() => setBroken(true)} />
    );
  }
  return (
    <span className="game-icon game-icon--none" aria-hidden="true">
      {game ? gameLabel(game).charAt(0).toUpperCase() : <IconGrid size={16} />}
    </span>
  );
}

interface GameSelectProps {
  games: string[];
  value: string;
  onChange: (game: string) => void;
  /** Icons are only looked up once the list can be seen. */
  active: boolean;
}

/** Game filter. Where a <select> cannot be styled, it falls back to a plain text list. */
export function GameSelect({ games, value, onChange, active }: GameSelectProps) {
  const [icons, setIcons] = useState<Record<string, string>>({});

  useEffect(() => {
    if (!active || games.length === 0) return;
    let live = true;
    api
      .getAppIcons(games)
      .then((found) => live && setIcons(found))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [active, games]);

  return (
    <select
      className="studio-input rail-select"
      aria-label="Game"
      value={value}
      onChange={(e) => onChange(e.target.value)}
      onKeyDown={keepEscapeInOpenList}
    >
      <button type="button">
        <GameIcon key={value} game={value} path={icons[value]} />
        <span className="rail-select-label">{value ? gameLabel(value) : "All games"}</span>
      </button>
      <option value="">
        <GameIcon game="" />
        <span className="rail-select-label">All games</span>
      </option>
      {games.map((g) => (
        <option key={g} value={g}>
          <GameIcon game={g} path={icons[g]} />
          <span className="rail-select-label">{gameLabel(g)}</span>
        </option>
      ))}
    </select>
  );
}
