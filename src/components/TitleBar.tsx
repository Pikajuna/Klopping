import type { ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  IconClose,
  IconLogo,
  IconMinus,
  IconMoon,
  IconSquare,
  IconSun,
} from "./Icons";

export type StudioView = "clips" | "sources" | "audio" | "settings";

interface TitleBarProps {
  view: StudioView;
  theme: "dark" | "light";
  onChangeView: (view: StudioView) => void;
  onToggleTheme: () => void;
  /** Replay status, shown before the window buttons. */
  children?: ReactNode;
}

export function TitleBar({
  view,
  theme,
  onChangeView,
  onToggleTheme,
  children,
}: TitleBarProps) {
  const minimize = () => void getCurrentWindow().minimize();
  const toggleMaximize = () => void getCurrentWindow().toggleMaximize();
  const close = () => void getCurrentWindow().close();

  return (
    <header className="titlebar" data-tauri-drag-region>
      <div className="titlebar-brand" data-tauri-drag-region>
        <span className="brand-logo" role="img" aria-label="Klopping">
          <IconLogo size={26} />
        </span>
      </div>

      <nav className="top-nav" aria-label="Primary" data-tauri-drag-region>
        <button
          type="button"
          className="top-nav-btn"
          aria-current={view === "clips" ? "page" : undefined}
          onClick={() => onChangeView("clips")}
        >
          <span>Clips</span>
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

      {children}

      <div className="window-controls">
        <button
          type="button"
          className="win-btn"
          onClick={onToggleTheme}
          aria-label={theme === "dark" ? "Switch to light mode" : "Switch to dark mode"}
          title={theme === "dark" ? "Switch to light mode" : "Switch to dark mode"}
        >
          {theme === "dark" ? (
            <IconSun size={16} />
          ) : (
            <IconMoon size={16} />
          )}
        </button>
        <button
          type="button"
          className="win-btn"
          onClick={minimize}
          aria-label="Minimize window"
          title="Minimize"
        >
          <IconMinus size={14} />
        </button>
        <button
          type="button"
          className="win-btn"
          onClick={toggleMaximize}
          aria-label="Maximize or restore window"
          title="Maximize"
        >
          <IconSquare size={13} />
        </button>
        <button
          type="button"
          className="win-btn win-close"
          onClick={close}
          aria-label="Hide to system tray"
          title="Hide to tray (keeps clipping in background)"
        >
          <IconClose size={14} />
        </button>
      </div>
    </header>
  );
}
