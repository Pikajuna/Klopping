import { useEffect, useRef } from "react";
import { IconAlert, IconCheckCircle, IconClose, IconInfo } from "./Icons";
import { UpdatePrompt } from "./UpdatePrompt";
import { useUpdates } from "../lib/updates";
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
  const { prompt } = useUpdates();
  const open = toasts.length > 0 || prompt;

  useEffect(() => {
    const el = stackRef.current;
    if (!el || typeof el.showPopover !== "function") return;
    try {
      if (open) {
        if (!el.matches(":popover-open")) {
          el.showPopover();
        }
      } else if (el.matches(":popover-open")) {
        el.hidePopover();
      }
    } catch {
      // Ignore popover state transitions if detached
    }
  }, [open]);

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
      <UpdatePrompt />
      {toasts.map((t) => (
        <div key={t.id} className="toast-item stl-toast">
          <span className="stl-toast-badge" aria-hidden="true">
            {t.tone === "success" ? (
              <IconCheckCircle size={16} style={{ color: "var(--success-text)" }} />
            ) : t.tone === "error" ? (
              <IconAlert size={16} style={{ color: "var(--danger)" }} />
            ) : (
              <IconInfo size={16} style={{ color: "var(--text-primary)" }} />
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
              <IconClose size={14} />
            </button>
          )}
        </div>
      ))}
    </div>
  );
}
