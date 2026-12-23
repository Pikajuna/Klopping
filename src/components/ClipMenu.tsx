import { useCallback, useEffect, useImperativeHandle, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent, Ref } from "react";
import {
  PixelExternal,
  PixelFolder,
  PixelPencil,
  PixelShare,
  PixelStar,
  PixelTrash,
} from "./PixelIcons";
import { api } from "../lib/tauri";
import type { ClipMetadata } from "../types/klopping";

export interface ClipMenuHandle {
  /** Open for `clip` at the pointer, or below the trigger when opened from the keyboard. */
  open: (event: ReactMouseEvent<HTMLElement>, clip: ClipMetadata) => void;
}

interface ClipMenuProps {
  ref: Ref<ClipMenuHandle>;
  onRename: (clip: ClipMetadata) => void;
  onShare: (clip: ClipMetadata) => void;
  onToggleFavorite: (clip: ClipMetadata) => void;
  onDelete: (clip: ClipMetadata) => void;
}

/** Actions for one clip. Used by the right-click menu in the list and the "more" button. */
export function ClipMenu({ ref, onRename, onShare, onToggleFavorite, onDelete }: ClipMenuProps) {
  const popoverRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLElement | null>(null);
  const [clip, setClip] = useState<ClipMetadata | null>(null);

  const close = useCallback((restoreFocus: boolean) => {
    const popover = popoverRef.current;
    if (popover?.matches(":popover-open")) popover.hidePopover();
    if (restoreFocus && triggerRef.current?.isConnected) {
      triggerRef.current.focus({ preventScroll: true });
    }
  }, []);

  useImperativeHandle(
    ref,
    () => ({
      open: (event, nextClip) => {
        event.preventDefault();
        const popover = popoverRef.current;
        if (!popover) return;
        const trigger = event.currentTarget;
        triggerRef.current = trigger;
        setClip(nextClip);
        if (popover.matches(":popover-open")) popover.hidePopover();
        popover.showPopover();

        const fromKeyboard = event.detail === 0 && event.type === "click";
        const atPointer = event.type === "contextmenu" && (event.clientX > 0 || event.clientY > 0);
        const box = trigger.getBoundingClientRect();
        const size = popover.getBoundingClientRect();
        const pad = 8;
        const x = atPointer ? event.clientX : box.right - size.width;
        const y = atPointer ? event.clientY : box.bottom + 4;
        popover.style.left = `${Math.max(pad, Math.min(x, window.innerWidth - size.width - pad))}px`;
        popover.style.top = `${Math.max(pad, Math.min(y, window.innerHeight - size.height - pad))}px`;
        if (fromKeyboard || !atPointer) {
          popover.querySelector("button")?.focus({ preventScroll: true });
        }
      },
    }),
    [],
  );

  // Arrow keys move between items; Tab leaves the menu.
  useEffect(() => {
    const popover = popoverRef.current;
    if (!popover) return;
    const onKeyDown = (e: KeyboardEvent) => {
      const items = Array.from(popover.querySelectorAll<HTMLButtonElement>("button"));
      const current = items.indexOf(document.activeElement as HTMLButtonElement);
      let next: number;
      if (e.key === "ArrowDown") next = (current + 1) % items.length;
      else if (e.key === "ArrowUp") next = (current - 1 + items.length) % items.length;
      else if (e.key === "Home") next = 0;
      else if (e.key === "End") next = items.length - 1;
      else if (e.key === "Escape" || e.key === "Tab") {
        e.preventDefault();
        close(true);
        return;
      } else {
        // Keep player shortcuts from firing while the menu is open.
        e.stopPropagation();
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      items[next]?.focus({ preventScroll: true });
    };
    popover.addEventListener("keydown", onKeyDown);
    return () => popover.removeEventListener("keydown", onKeyDown);
  }, [close]);

  const run = (action: (c: ClipMetadata) => void, restoreFocus = true) => () => {
    close(restoreFocus);
    if (clip) action(clip);
  };

  return (
    <div
      ref={popoverRef}
      className="clip-context-popover"
      {...({ popover: "auto" } as Record<string, string>)}
    >
      <div className="clip-context-menu" role="menu" aria-label="Clip actions">
        <button type="button" role="menuitem" className="clip-menu-item" onClick={run(onRename, false)}>
          <PixelPencil size={14} />
          <span>Rename</span>
        </button>
        <button type="button" role="menuitem" className="clip-menu-item" onClick={run(onToggleFavorite)}>
          <PixelStar size={14} filled={clip?.favorite} />
          <span>{clip?.favorite ? "Remove favorite" : "Add favorite"}</span>
        </button>
        <button type="button" role="menuitem" className="clip-menu-item" onClick={run(onShare, false)}>
          <PixelShare size={14} />
          <span>Share…</span>
        </button>
        <button
          type="button"
          role="menuitem"
          className="clip-menu-item"
          onClick={run((c) => void api.openClipExternal(c.filePath))}
        >
          <PixelExternal size={14} />
          <span>Open in system player</span>
        </button>
        <button
          type="button"
          role="menuitem"
          className="clip-menu-item"
          onClick={run((c) => void api.revealClipInExplorer(c.filePath))}
        >
          <PixelFolder size={14} />
          <span>Show in folder</span>
        </button>
        <hr className="clip-menu-sep" />
        <button
          type="button"
          role="menuitem"
          className="clip-menu-item clip-menu-item--destructive"
          onClick={run(onDelete, false)}
        >
          <PixelTrash size={14} />
          <span>Delete</span>
        </button>
      </div>
    </div>
  );
}
