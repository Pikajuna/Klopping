import { DitherCanvas } from "./DitherCanvas";
import { SettingsBackdrop } from "./SettingsBackdrop";
import {
  PixelCheck,
  PixelMonitor,
  PixelRefresh,
  PixelWindow,
  PixelZap,
} from "./PixelIcons";
import type { CaptureSourcesPayload, CaptureTarget, KloppingConfig } from "../types/klopping";

interface CaptureSourceCardProps {
  config: KloppingConfig;
  sources: CaptureSourcesPayload;
  refreshing: boolean;
  onRefresh: () => void;
  onSelectTarget: (target: CaptureTarget) => void;
  onToggleOverlay: (enabled: boolean) => void;
}

export function CaptureSourceCard({
  config,
  sources,
  refreshing,
  onRefresh,
  onSelectTarget,
  onToggleOverlay,
}: CaptureSourceCardProps) {
  const isAutoFullscreen = config.captureTarget.kind === "autoFullscreen";
  const pauseOnAltTab =
    config.captureTarget.kind === "autoFullscreen" ? config.captureTarget.pauseOnAltTab : false;
  const recordOnlyInGame =
    config.captureTarget.kind === "autoFullscreen"
      ? (config.captureTarget.recordOnlyInGame ?? false)
      : false;

  const activeTargetSummary =
    config.captureTarget.kind === "autoFullscreen"
      ? `AUTO FULLSCREEN · DXGI SAFE${
          recordOnlyInGame
            ? " · GAME ONLY"
            : config.captureTarget.pauseOnAltTab
              ? " · PAUSE ON ALT-TAB"
              : " · DESKTOP FALLBACK"
        }`
      : config.captureTarget.kind === "monitor"
        ? `DISPLAY ${config.captureTarget.index + 1} · DXGI + AUTO FULLSCREEN`
        : `WINDOW · ${config.captureTarget.processName}`;

  return (
    <div className="prefs-stage">
      <SettingsBackdrop variant="sources" />
      <div className="scroll-pane prefs-scroll">
        <div className="prefs-container">
        <div className="studio-banner">
          <DitherCanvas motif="crt" width={144} height={64} className="studio-banner-art" />
          <div className="studio-banner-body">
            <h1 id="displays-heading" className="studio-banner-title">
              Capture Sources
            </h1>
            <p className="studio-banner-meta mono">
              [TARGET] {activeTargetSummary} · {sources.monitors.length} DISPLAY ·{" "}
              {sources.windows.length} WIN
            </p>
          </div>
          <button
            type="button"
            className="stl-btn btn-secondary"
            onClick={onRefresh}
            disabled={refreshing}
          >
            <PixelRefresh size={14} />
            <span>{refreshing ? "Scanning…" : "Refresh"}</span>
          </button>
        </div>

        <section className="prefs-section" aria-labelledby="auto-game-heading">
          <div className="prefs-section-head">
            <h2 id="auto-game-heading" className="prefs-section-title">
              Auto Game Capture [SAFE]
            </h2>
          </div>

          <div className="source-grid">
            <button
              type="button"
              className="stl-btn source-item"
              aria-pressed={isAutoFullscreen}
              onClick={() =>
                onSelectTarget({
                  kind: "autoFullscreen",
                  pauseOnAltTab,
                  recordOnlyInGame,
                })
              }
            >
              <PixelZap size={16} />
              <div className="source-item-body">
                <span className="source-item-title">
                  Active Fullscreen Game [RECOMMENDED]
                </span>
                <span className="source-item-sub mono">
                  GAME ↔ DESKTOP AUTO-SWITCH · ANTI-CHEAT SAFE
                </span>
              </div>
              {isAutoFullscreen && <PixelCheck size={14} />}
            </button>
          </div>
        </section>

        <section className="prefs-section" aria-labelledby="displays-heading">
          <div className="prefs-section-head">
            <h2 className="prefs-section-title">Displays [{sources.monitors.length}]</h2>
          </div>

          <div className="source-grid">
            {sources.monitors.map((m) => {
              const active =
                config.captureTarget.kind === "monitor" && config.captureTarget.index === m.index;
              return (
                <button
                  key={m.index}
                  type="button"
                  className="stl-btn source-item"
                  aria-pressed={active}
                  onClick={() =>
                    onSelectTarget({
                      kind: "monitor",
                      index: m.index,
                      name: m.name,
                    })
                  }
                >
                  <PixelMonitor size={16} />
                  <div className="source-item-body">
                    <span className="source-item-title">
                      Display {m.index + 1}
                      {m.isPrimary ? " [PRI]" : ""}
                    </span>
                    <span className="source-item-sub mono">
                      {m.width}x{m.height} · DXGI
                    </span>
                  </div>
                  {active && <PixelCheck size={14} />}
                </button>
              );
            })}
          </div>
        </section>

        <section className="prefs-section" aria-labelledby="windows-heading">
          <div className="prefs-section-head">
            <h2 id="windows-heading" className="prefs-section-title">
              Windows [{Math.min(sources.windows.length, 8)}]
            </h2>
          </div>

          {sources.windows.length === 0 ? (
            <div className="rail-empty-ascii mono">[ NO CAPTURABLE WINDOWS FOUND ]</div>
          ) : (
            <div className="source-grid">
              {sources.windows.slice(0, 8).map((w) => {
                const active =
                  config.captureTarget.kind === "window" && config.captureTarget.hwnd === w.hwnd;
                return (
                  <button
                    key={w.hwnd}
                    type="button"
                    className="stl-btn source-item"
                    aria-pressed={active}
                    onClick={() =>
                      onSelectTarget({
                        kind: "window",
                        hwnd: w.hwnd,
                        title: w.title,
                        processName: w.processName,
                      })
                    }
                  >
                    <PixelWindow size={16} />
                    <div className="source-item-body">
                      <span className="source-item-title">{w.processName}</span>
                      <span className="source-item-sub">{w.title}</span>
                    </div>
                    {active && <PixelCheck size={14} />}
                  </button>
                );
              })}
            </div>
          )}
        </section>

        <section className="prefs-section" aria-labelledby="capture-options-heading">
          <div className="prefs-section-head">
            <h2 id="capture-options-heading" className="prefs-section-title">
              Options
            </h2>
          </div>

          <div className="prefs-list">
            {isAutoFullscreen && (
              <div className="pref-row">
                <div className="pref-label-group">
                  <span className="pref-label">Record Only In Game</span>
                  <span className="pref-hint">
                    Stop capturing and encoding while no fullscreen game is focused · the buffer
                    keeps your game footage and continues when you return
                  </span>
                </div>
                <button
                  type="button"
                  className={`stl-btn ${recordOnlyInGame ? "btn-primary" : "btn-secondary"}`}
                  aria-pressed={recordOnlyInGame}
                  aria-label="Record only in game"
                  onClick={() =>
                    onSelectTarget({
                      kind: "autoFullscreen",
                      pauseOnAltTab,
                      recordOnlyInGame: !recordOnlyInGame,
                    })
                  }
                >
                  {recordOnlyInGame ? "[ON]" : "[OFF]"}
                </button>
              </div>
            )}

            {isAutoFullscreen && !recordOnlyInGame && (
              <div className="pref-row">
                <div className="pref-label-group">
                  <span className="pref-label">Pause on Alt-Tab</span>
                  <span className="pref-hint">
                    Hold last game frame instead of capturing desktop/apps while unfocused
                  </span>
                </div>
                <button
                  type="button"
                  className={`stl-btn ${pauseOnAltTab ? "btn-primary" : "btn-secondary"}`}
                  aria-pressed={pauseOnAltTab}
                  onClick={() =>
                    onSelectTarget({
                      kind: "autoFullscreen",
                      pauseOnAltTab: !pauseOnAltTab,
                      recordOnlyInGame,
                    })
                  }
                >
                  {pauseOnAltTab ? "[ON]" : "[OFF]"}
                </button>
              </div>
            )}

            <div className="pref-row">
              <div className="pref-label-group">
                <span className="pref-label">In-Game HUD</span>
                <span className="pref-hint">Top-right clip saved notification</span>
              </div>
              <button
                type="button"
                className={`stl-btn ${config.overlayEnabled ? "btn-primary" : "btn-secondary"}`}
                aria-pressed={config.overlayEnabled}
                onClick={() => onToggleOverlay(!config.overlayEnabled)}
              >
                {config.overlayEnabled ? "[ON]" : "[OFF]"}
              </button>
            </div>

          </div>
        </section>

      </div>
      </div>
    </div>
  );
}
