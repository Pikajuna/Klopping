import { getCurrentWindow } from "@tauri-apps/api/window";
import { Minus, Square, X, Sun, Moon } from "lucide-react";

export type StudioView = "clips" | "sources" | "audio" | "settings";

interface TitleBarProps {
  view: StudioView;
  clipCount: number;
  activeAudioCount: number;
  theme: "dark" | "light";
  onChangeView: (view: StudioView) => void;
  onToggleTheme: () => void;
}

export function TitleBar({
  view,
  clipCount,
  activeAudioCount,
  theme,
  onChangeView,
  onToggleTheme,
}: TitleBarProps) {
  const minimize = () => void getCurrentWindow().minimize();
  const toggleMaximize = () => void getCurrentWindow().toggleMaximize();
  const close = () => void getCurrentWindow().close();

  return (
    <header className="titlebar" data-tauri-drag-region>
      <div className="titlebar-brand" data-tauri-drag-region>
        <span className="brand-logo" aria-hidden="true">
          <svg width="20" height="20" viewBox="0 0 100 100" fill="none" aria-hidden="true">
            <rect width="100" height="100" fill="#000000" />
            <g stroke="#FFFFFF" strokeWidth="3.2" strokeLinejoin="miter" strokeLinecap="square">
              <polygon points="50,26 74,50 50,74 26,50" />
              <rect x="33.03" y="33.03" width="33.94" height="33.94" />
              <polygon points="50,42 58,50 50,58 42,50" />
            </g>
          </svg>
        </span>
        <span className="brand-title">Klopping</span>
      </div>

      <nav className="top-nav" aria-label="Primary">
        <button
          type="button"
          className="top-nav-btn"
          aria-current={view === "clips" ? "page" : undefined}
          onClick={() => onChangeView("clips")}
        >
          <span>Clips</span>
          <span className="nav-count">{clipCount}</span>
        </button>
        <button
          type="button"
          className="top-nav-btn"
          aria-current={view === "sources" ? "page" : undefined}
          onClick={() => onChangeView("sources")}
        >
          <span>Sources</span>
        </button>
        <button
          type="button"
          className="top-nav-btn"
          aria-current={view === "audio" ? "page" : undefined}
          onClick={() => onChangeView("audio")}
        >
          <span>Audio</span>
          {activeAudioCount > 0 && <span className="nav-count">{activeAudioCount}</span>}
        </button>
        <button
          type="button"
          className="top-nav-btn"
          aria-current={view === "settings" ? "page" : undefined}
          onClick={() => onChangeView("settings")}
        >
          <span>Settings</span>
        </button>
      </nav>

      <div className="window-controls">
        <button
          type="button"
          className="stl-btn theme-toggle-btn"
          onClick={onToggleTheme}
          aria-pressed={theme === "light"}
          aria-label={theme === "dark" ? "Switch to light mode" : "Switch to dark mode"}
          title={theme === "dark" ? "Switch to light mode" : "Switch to dark mode"}
        >
          {theme === "dark" ? (
            <>
              <Sun size={14} aria-hidden="true" />
              <span>Light</span>
            </>
          ) : (
            <>
              <Moon size={14} aria-hidden="true" />
              <span>Dark</span>
            </>
          )}
        </button>
        <button
          type="button"
          className="win-btn"
          onClick={minimize}
          aria-label="Minimize window"
          title="Minimize"
        >
          <Minus size={15} aria-hidden="true" />
        </button>
        <button
          type="button"
          className="win-btn"
          onClick={toggleMaximize}
          aria-label="Maximize or restore window"
          title="Maximize"
        >
          <Square size={13} aria-hidden="true" />
        </button>
        <button
          type="button"
          className="win-btn win-close"
          onClick={close}
          aria-label="Close window"
          title="Close"
        >
          <X size={15} aria-hidden="true" />
        </button>
      </div>
    </header>
  );
}
