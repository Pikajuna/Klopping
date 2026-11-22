import { useRef } from "react";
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
  onToggleHookMode: (enabled: boolean) => void;
  onAttachHook: (pid: number, exeName: string) => void;
}

export function CaptureSourceCard({
  config,
  sources,
  refreshing,
  onRefresh,
  onSelectTarget,
  onToggleOverlay,
  onToggleHookMode,
  onAttachHook,
}: CaptureSourceCardProps) {
  const hookDialogRef = useRef<HTMLDialogElement>(null);

  const openHookConfirm = () => {
    if (config.hookModeEnabled) {
      onToggleHookMode(false);
    } else {
      hookDialogRef.current?.showModal();
    }
  };

  const handleDialogClose = () => {
    const dlg = hookDialogRef.current;
    if (!dlg) return;
    const val = dlg.returnValue;
    dlg.returnValue = "";
    if (val === "enable") {
      onToggleHookMode(true);
    }
  };

  const isAutoFullscreen = config.captureTarget.kind === "autoFullscreen";
  const pauseOnAltTab =
    config.captureTarget.kind === "autoFullscreen" ? config.captureTarget.pauseOnAltTab : false;

  const activeTargetSummary =
    config.captureTarget.kind === "autoFullscreen"
      ? `AUTO FULLSCREEN · WGC SAFE${config.captureTarget.pauseOnAltTab ? " · PAUSE ON ALT-TAB" : " · DESKTOP FALLBACK"}`
      : config.captureTarget.kind === "monitor"
        ? `DISPLAY ${config.captureTarget.index + 1} · DXGI + AUTO FULLSCREEN`
        : config.captureTarget.kind === "window"
          ? `WINDOW · ${config.captureTarget.processName}`
          : `GAME HOOK · ${config.captureTarget.exeName}`;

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
                <span className="pref-hint">Corner status indicator &amp; save toast</span>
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

            <div className="pref-row">
              <div className="pref-label-group">
                <span className="pref-label">DX11 Exclusive Fullscreen Hook</span>
                <span className="pref-hint">
                  Non-anti-cheat titles only · Auto-blocked if Vanguard/EAC/BattlEye detected
                </span>
              </div>
              <button
                type="button"
                className={`stl-btn ${config.hookModeEnabled ? "btn-warning" : "btn-secondary"}`}
                aria-pressed={config.hookModeEnabled}
                onClick={openHookConfirm}
              >
                {config.hookModeEnabled ? "[ENABLED]" : "[OFF]"}
              </button>
            </div>
          </div>

          {config.hookModeEnabled && (
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8, marginTop: 12 }}>
              {sources.windows.slice(0, 6).map((w) => (
                <button
                  key={`hook-${w.pid}-${w.hwnd}`}
                  type="button"
                  className="stl-btn btn-secondary"
                  onClick={() => onAttachHook(w.pid, w.processName)}
                >
                  <PixelZap size={14} />
                  <span>
                    Hook {w.processName} ({w.pid})
                  </span>
                </button>
              ))}
            </div>
          )}
        </section>

        <dialog
          ref={hookDialogRef}
          className="studio-dialog"
          aria-labelledby="hook-dialog-title"
          onClose={handleDialogClose}
        >
          <div className="dialog-inner">
            <h2 id="hook-dialog-title" className="dialog-title">
              Enable DX11 Hook Mode?
            </h2>
            <p className="dialog-body">
              Injects <code>klopping_hook.dll</code> for legacy exclusive-fullscreen DX11 games.
              Keep disabled for kernel anti-cheat games (Vanguard, EAC, BattlEye).
            </p>
            <form method="dialog" className="dialog-actions">
              <button type="submit" value="cancel" className="stl-btn btn-secondary" autoFocus>
                Cancel
              </button>
              <span className="spacer" />
              <button type="submit" value="enable" className="stl-btn btn-primary">
                Enable
              </button>
            </form>
          </div>
        </dialog>
      </div>
      </div>
    </div>
  );
}
