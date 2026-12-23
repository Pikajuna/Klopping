/**
 * Playback position kept outside React state. It changes every frame while a clip plays, so
 * only the few elements that show it subscribe; the rest of the screen never re-renders.
 */
export interface Playhead {
  get: () => number;
  set: (secs: number) => void;
  subscribe: (listener: () => void) => () => void;
}

export function createPlayhead(): Playhead {
  let time = 0;
  const listeners = new Set<() => void>();
  return {
    get: () => time,
    set: (secs) => {
      if (secs === time) return;
      time = secs;
      for (const l of listeners) l();
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}
