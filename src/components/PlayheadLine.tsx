import { useEffect, useRef } from "react";
import type { ReactNode } from "react";
import type { Playhead } from "../lib/playhead";

interface PlayheadLineProps {
  playhead: Playhead;
  durationSecs: number;
  className: string;
  children?: ReactNode;
}

/** Full-width layer whose left edge marks the playback position; moved without re-rendering. */
export function PlayheadLine({ playhead, durationSecs, className, children }: PlayheadLineProps) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const place = () => {
      const pct = Math.max(0, Math.min(1, playhead.get() / Math.max(0.01, durationSecs))) * 100;
      if (ref.current) ref.current.style.transform = `translateX(${pct}%)`;
    };
    place();
    return playhead.subscribe(place);
  }, [playhead, durationSecs]);
  return (
    <div ref={ref} className={`playhead-layer ${className}`} aria-hidden="true">
      {children}
    </div>
  );
}
