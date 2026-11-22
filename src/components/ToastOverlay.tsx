import { PixelAlert, PixelCheckCircle, PixelInfo } from "./PixelIcons";
import type { ToastMessage } from "../types/klopping";

interface ToastOverlayProps {
  toasts: ToastMessage[];
}

export function ToastOverlay({ toasts }: ToastOverlayProps) {
  return (
    <div className="toast-stack" role="status" aria-live="polite" aria-atomic="false">
      {toasts.map((t) => (
        <div key={t.id} className="toast-item stl-toast">
          <span className="stl-toast-badge" aria-hidden="true">
            {t.tone === "success" ? (
              <PixelCheckCircle size={15} style={{ color: "var(--success-text)" }} />
            ) : t.tone === "error" ? (
              <PixelAlert size={15} style={{ color: "var(--danger)" }} />
            ) : (
              <PixelInfo size={15} style={{ color: "var(--text-primary)" }} />
            )}
          </span>
          <span
            className="toast-tag"
            style={{
              color:
                t.tone === "success"
                  ? "var(--success-text)"
                  : t.tone === "error"
                    ? "var(--danger)"
                    : "var(--text-secondary)",
            }}
          >
            {t.tone === "success" ? "[OK]" : t.tone === "error" ? "[ERR]" : "[SYS]"}
          </span>
          <span>{t.text}</span>
        </div>
      ))}
    </div>
  );
}
