import { useEffect, useRef } from "react";
import { PixelAlert, PixelCheckCircle, PixelClose, PixelInfo } from "./PixelIcons";
import type { ToastMessage } from "../types/klopping";

interface ToastOverlayProps {
  toasts: ToastMessage[];
  onDismiss: (id: string) => void;
}

type AriaNotifyDocument = Document & {
  ariaNotify?: (announcement: string, options?: { priority?: "normal" | "high" }) => void;
};

export function ToastOverlay({ toasts, onDismiss }: ToastOverlayProps) {
  const stackRef = useRef<HTMLDivElement>(null);
  const announcedIdsRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    const el = stackRef.current;
    if (!el || typeof el.showPopover !== "function") return;
    try {
      if (toasts.length > 0) {
        if (!el.matches(":popover-open")) {
          el.showPopover();
        }
      } else if (el.matches(":popover-open")) {
        el.hidePopover();
      }
    } catch {
      // Ignore popover state transitions if detached
    }
  }, [toasts.length]);

  useEffect(() => {
    const doc = document as AriaNotifyDocument;
    if (typeof doc.ariaNotify !== "function") return;
    for (const t of toasts) {
      if (!announcedIdsRef.current.has(t.id)) {
        announcedIdsRef.current.add(t.id);
        doc.ariaNotify(t.text, { priority: t.tone === "error" ? "high" : "normal" });
      }
    }
    const activeIds = new Set(toasts.map((t) => t.id));
    for (const id of announcedIdsRef.current) {
      if (!activeIds.has(id)) {
        announcedIdsRef.current.delete(id);
      }
    }
  }, [toasts]);

  return (
    <div
      ref={stackRef}
      className="toast-stack"
      role="region"
      aria-label="Notifications"
      aria-live="polite"
      aria-atomic="false"
      {...({ popover: "manual" } as Record<string, string>)}
    >
      {toasts.map((t) => (
        <div key={t.id} className="toast-item stl-toast">
          <span className="stl-toast-badge" aria-hidden="true">
            {t.tone === "success" ? (
              <PixelCheckCircle size={16} style={{ color: "var(--success-text)" }} />
            ) : t.tone === "error" ? (
              <PixelAlert size={16} style={{ color: "var(--danger)" }} />
            ) : (
              <PixelInfo size={16} style={{ color: "var(--text-primary)" }} />
            )}
          </span>
          <span className="toast-text">{t.text}</span>
          {t.action && (
            <button
              type="button"
              className="stl-btn btn-secondary toast-action"
              onClick={() => {
                t.action?.run();
                onDismiss(t.id);
              }}
            >
              {t.action.label}
            </button>
          )}
          {t.tone === "error" && (
            <button
              type="button"
              className="win-btn toast-close"
              aria-label="Dismiss"
              title="Dismiss"
              onClick={() => onDismiss(t.id)}
            >
              <PixelClose size={14} />
            </button>
          )}
        </div>
      ))}
    </div>
  );
}
