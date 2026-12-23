import { useEffect } from "react";
import type { RefObject } from "react";

/** Close a modal <dialog> on an outside click where `closedby="any"` is not supported. */
export function useDialogLightDismiss(ref: RefObject<HTMLDialogElement | null>) {
  useEffect(() => {
    const dlg = ref.current;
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
      if (pressedOutside && isOutside(e)) dlg.close();
      pressedOutside = false;
    };
    dlg.addEventListener("pointerdown", onPointerDown);
    dlg.addEventListener("pointerup", onPointerUp);
    return () => {
      dlg.removeEventListener("pointerdown", onPointerDown);
      dlg.removeEventListener("pointerup", onPointerUp);
    };
  }, [ref]);
}
