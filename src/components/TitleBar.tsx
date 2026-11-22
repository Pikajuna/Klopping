import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  PixelClose,
  PixelLogo,
  PixelMinus,
  PixelMoon,
  PixelSquare,
  PixelSun,
} from "./PixelIcons";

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
          <PixelLogo size={18} />
        </span>
        <span className="brand-title">Klopping</span>
      </div>

      <nav className="top-nav" aria-label="Primary" data-tauri-drag-region>
        <button
          type="button"
          className="top-nav-btn"
          aria-current={view === "clips" ? "page" : undefined}
          onClick={() => onChangeView("clips")}
        >
          <span>Clips</span>
          <span className="nav-count">[{clipCount}]</span>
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
          {activeAudioCount > 0 && <span className="nav-count">[{activeAudioCount}]</span>}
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

      <div className="titlebar-drag-spacer" data-tauri-drag-region aria-hidden="true" />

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
              <PixelSun size={14} />
              <span>Light</span>
            </>
          ) : (
            <>
              <PixelMoon size={14} />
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
          <PixelMinus size={14} />
        </button>
        <button
          type="button"
          className="win-btn"
          onClick={toggleMaximize}
          aria-label="Maximize or restore window"
          title="Maximize"
        >
          <PixelSquare size={13} />
        </button>
        <button
          type="button"
          className="win-btn win-close"
          onClick={close}
          aria-label="Hide to system tray"
          title="Hide to tray (keeps clipping in background)"
        >
          <PixelClose size={14} />
        </button>
      </div>
    </header>
  );
}
