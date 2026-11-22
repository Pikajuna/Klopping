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
              <CheckCircle2 size={18} color="#30d158" />
            ) : t.tone === "error" ? (
              <AlertCircle size={18} color="#ff453a" />
            ) : (
              <Info size={18} color="#0a84ff" />
            )}
          </span>
          <span>{t.text}</span>
        </div>
      ))}
    </div>
  );
}
