import { useRef } from "react";
import { Monitor, AppWindow, RefreshCw, Check, Zap } from "lucide-react";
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

  return (
    <div className="scroll-pane">
      <div className="prefs-container">
        <section className="prefs-section" aria-labelledby="displays-heading">
          <div className="prefs-section-head">
            <h1 id="displays-heading" className="prefs-section-title">
              Displays
            </h1>
            <button
              type="button"
              className="stl-btn btn-secondary"
              onClick={onRefresh}
              disabled={refreshing}
            >
              <RefreshCw size={14} aria-hidden="true" />
              <span>Refresh</span>
            </button>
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
                  <Monitor size={16} aria-hidden="true" />
                  <div className="source-item-body">
                    <span className="source-item-title">
                      Display {m.index + 1}
                      {m.isPrimary ? " (Primary)" : ""}
                    </span>
                    <span className="source-item-sub mono">
                      {m.width}×{m.height} · DXGI
                    </span>
                  </div>
                  {active && <Check size={15} aria-hidden="true" />}
                </button>
              );
            })}
          </div>
        </section>

        <section className="prefs-section" aria-labelledby="windows-heading">
          <div className="prefs-section-head">
            <h2 id="windows-heading" className="prefs-section-title">
              Windows
            </h2>
          </div>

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
                  <AppWindow size={16} aria-hidden="true" />
                  <div className="source-item-body">
                    <span className="source-item-title">{w.processName}</span>
                    <span className="source-item-sub">{w.title}</span>
                  </div>
                  {active && <Check size={15} aria-hidden="true" />}
                </button>
              );
            })}
          </div>
        </section>

        <section className="prefs-section" aria-labelledby="capture-options-heading">
          <div className="prefs-section-head">
            <h2 id="capture-options-heading" className="prefs-section-title">
              Options
            </h2>
          </div>

          <div className="prefs-list">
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
                {config.overlayEnabled ? "On" : "Off"}
              </button>
            </div>

            <div className="pref-row">
              <div className="pref-label-group">
                <span className="pref-label">DX11 Exclusive Fullscreen Hook</span>
                <span className="pref-hint">Non-anti-cheat titles only</span>
              </div>
              <button
                type="button"
                className={`stl-btn ${config.hookModeEnabled ? "btn-warning" : "btn-secondary"}`}
                aria-pressed={config.hookModeEnabled}
                onClick={openHookConfirm}
              >
                {config.hookModeEnabled ? "Enabled" : "Off"}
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
                  <Zap size={14} aria-hidden="true" />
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
  );
}
