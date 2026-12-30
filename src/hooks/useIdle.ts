import { useEffect, useState } from "react";

/** While any of these match, the user is still busy with the controls. */
const BUSY =
  ":is(.titlebar, .replay-dock, .theater-controls):hover, .clip-context-popover:popover-open, :focus-visible";

/** True once the pointer and keyboard have been still for `delayMs`. Always false if not `active`. */
export function useIdle(active: boolean, delayMs: number): boolean {
  const [idle, setIdle] = useState(false);

  useEffect(() => {
    if (!active) return;
    let timer = 0;
    let x = -1;
    let y = -1;
    const wait = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        if (document.querySelector(BUSY)) wait();
        else setIdle(true);
      }, delayMs);
    };
    const wake = () => {
      setIdle(false);
      wait();
    };
    const onMove = (e: PointerEvent) => {
      // The browser also reports a move when the page changes under a still pointer.
      if (e.clientX === x && e.clientY === y) return;
      x = e.clientX;
      y = e.clientY;
      wake();
    };
    wait();
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerdown", wake);
    window.addEventListener("keydown", wake);
    window.addEventListener("wheel", wake, { passive: true });
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerdown", wake);
      window.removeEventListener("keydown", wake);
      window.removeEventListener("wheel", wake);
      setIdle(false);
    };
  }, [active, delayMs]);

  return idle;
}
