import { getCurrentWindow } from "@tauri-apps/api/window";
import { Minus, Square, X, Sun, Moon } from "lucide-react";
import type { PipelineStatus } from "../types/klopping";

interface TitleBarProps {
  status: PipelineStatus | null;
  theme: "dark" | "light";
  onToggleTheme: () => void;
}

export function TitleBar({ status, theme, onToggleTheme }: TitleBarProps) {
  const armed = Boolean(status?.running);
  const buffered = Math.round(status?.buffer.bufferedSecs ?? 0);
  const target = status?.buffer.targetSecs ?? 30;

  const minimize = () => {
    void getCurrentWindow().minimize();
  };
  const toggleMaximize = () => {
    void getCurrentWindow().toggleMaximize();
  };
  const close = () => {
    void getCurrentWindow().close();
  };

  return (
    <header className="titlebar" data-tauri-drag-region>
      <div className="titlebar-brand" data-tauri-drag-region>
        <div className="brand-mark" aria-hidden="true">
          <span className="brand-mark-orb" />
        </div>
        <span className="brand-title">Klopping</span>
      </div>

      <div className="titlebar-status-pill" aria-live="polite">
        <span className="live-dot" data-armed={armed ? "true" : "false"} aria-hidden="true" />
        {armed ? (
          <span>
            Replay Armed · {buffered}s / {target}s · {Math.round(status?.measuredFps ?? 0)} FPS
          </span>
        ) : (
          <span>Replay Paused</span>
        )}
      </div>

      <div className="window-controls">
        <button
          type="button"
          className="win-btn"
          onClick={onToggleTheme}
          aria-label={theme === "dark" ? "Switch to light appearance" : "Switch to dark appearance"}
          title="Toggle appearance"
        >
          {theme === "dark" ? <Sun size={16} /> : <Moon size={16} />}
        </button>
        <button
          type="button"
          className="win-btn"
          onClick={minimize}
          aria-label="Minimize window"
        >
          <Minus size={16} />
        </button>
        <button
          type="button"
          className="win-btn"
          onClick={toggleMaximize}
          aria-label="Maximize or restore window"
        >
          <Square size={14} />
        </button>
        <button
          type="button"
          className="win-btn win-close"
          onClick={close}
          aria-label="Close window"
        >
          <X size={16} />
        </button>
      </div>
    </header>
  );
}
