import { CheckCircle2, AlertCircle, Info } from "lucide-react";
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
              <CheckCircle2 size={18} color="var(--success-text)" />
            ) : t.tone === "error" ? (
              <AlertCircle size={18} color="var(--danger)" />
            ) : (
              <Info size={18} color="var(--accent)" />
            )}
          </span>
          <span>{t.text}</span>
        </div>
      ))}
    </div>
  );
}
