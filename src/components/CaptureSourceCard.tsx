import { useRef } from "react";
import { Monitor, AppWindow, ShieldAlert, RefreshCw, Layers, Zap } from "lucide-react";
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
    <section
      className="apple-card stl-stagger"
      style={{ ["--stl-index" as string]: 1 }}
      aria-labelledby="capture-source-heading"
    >
      <div className="section-header">
        <div>
          <h2 id="capture-source-heading" className="section-title">
            Capture Source &amp; Overlay
          </h2>
          <p className="section-subtitle">
            Full desktop via DXGI Desktop Duplication, or anti-cheat-safe game/window capture via
            Windows Graphics Capture.
          </p>
        </div>
        <button
          type="button"
          className="stl-btn btn-secondary"
          onClick={onRefresh}
          disabled={refreshing}
          aria-label="Refresh displays and windows"
        >
          <RefreshCw size={16} aria-hidden="true" />
          <span>Refresh</span>
        </button>
      </div>

      <h3 style={{ margin: "0 0 10px", fontSize: 13.5, color: "var(--text-secondary)" }}>
        Full Desktop Displays
      </h3>
      <div className="choice-grid-4" style={{ marginBottom: 18 }}>
        {sources.monitors.map((m) => {
          const active =
            config.captureTarget.kind === "monitor" && config.captureTarget.index === m.index;
          return (
            <button
              key={m.index}
              type="button"
              className="stl-btn choice-card"
              aria-pressed={active}
              onClick={() =>
                onSelectTarget({
                  kind: "monitor",
                  index: m.index,
                  name: m.name,
                })
              }
            >
              <div style={{ display: "flex", alignItems: "center", gap: 8, width: "100%" }}>
                <Monitor size={18} aria-hidden="true" />
                <strong style={{ fontSize: 14.5 }}>Display {m.index + 1}</strong>
                {m.isPrimary && <span className="recommended-pill">Primary</span>}
              </div>
              <span style={{ fontSize: 12.5, color: "var(--text-secondary)" }}>
                {m.width} × {m.height} · DXGI Fullscreen
              </span>
            </button>
          );
        })}
      </div>

      <h3 style={{ margin: "0 0 10px", fontSize: 13.5, color: "var(--text-secondary)" }}>
        Running Games &amp; Windows (Anti-Cheat Safe)
      </h3>
      <div className="choice-grid-4" style={{ marginBottom: 18 }}>
        {sources.windows.slice(0, 6).map((w) => {
          const active =
            config.captureTarget.kind === "window" && config.captureTarget.hwnd === w.hwnd;
          return (
            <button
              key={w.hwnd}
              type="button"
              className="stl-btn choice-card"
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
              <div style={{ display: "flex", alignItems: "center", gap: 8, width: "100%" }}>
                <AppWindow size={18} aria-hidden="true" />
                <strong
                  style={{
                    fontSize: 14,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {w.processName}
                </strong>
              </div>
              <span
                style={{
                  fontSize: 12,
                  color: "var(--text-secondary)",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                  width: "100%",
                }}
              >
                {w.title}
              </span>
            </button>
          );
        })}
      </div>

      {/* Overlay + Progressive Disclosure for Exclusive Fullscreen Hook DLL (Hick's Law) */}
      <div style={{ display: "flex", flexWrap: "wrap", gap: 12, marginBottom: 14 }}>
        <button
          type="button"
          className="stl-btn btn-secondary"
          aria-pressed={config.overlayEnabled}
          onClick={() => onToggleOverlay(!config.overlayEnabled)}
          style={
            config.overlayEnabled
              ? { borderColor: "var(--accent)", background: "rgba(10, 132, 255, 0.14)" }
              : undefined
          }
        >
          <Layers size={16} aria-hidden="true" />
          <span>In-Game HUD Pill: {config.overlayEnabled ? "On" : "Off"}</span>
        </button>

        <button
          type="button"
          className="stl-btn btn-secondary"
          aria-pressed={config.hookModeEnabled}
          onClick={openHookConfirm}
          style={
            config.hookModeEnabled
              ? { borderColor: "var(--warning)", background: "rgba(255, 214, 10, 0.14)" }
              : undefined
          }
        >
          <Zap size={16} aria-hidden="true" />
          <span>
            Exclusive Fullscreen Hook DLL: {config.hookModeEnabled ? "Enabled" : "Off (Safe)"}
          </span>
        </button>
      </div>

      {config.hookModeEnabled && (
        <details className="apple-disclosure" open>
          <summary>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
              <ShieldAlert size={16} color="var(--warning)" aria-hidden="true" />
              Attach klopping_hook.dll to Legacy Exclusive-Fullscreen DX11 Game
            </span>
          </summary>
          <div className="disclosure-body">
            <p className="section-subtitle" style={{ margin: 0 }}>
              Only attach to non-anti-cheat DX11 titles. Anti-cheat games (Valorant, Fortnite,
              Apex) should use the default Safe Capture above.
            </p>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              {sources.windows.slice(0, 6).map((w) => (
                <button
                  key={`hook-${w.pid}-${w.hwnd}`}
                  type="button"
                  className="stl-btn btn-secondary"
                  onClick={() => onAttachHook(w.pid, w.processName)}
                >
                  <Zap size={14} aria-hidden="true" />
                  <span>
                    Hook {w.processName} (PID {w.pid})
                  </span>
                </button>
              ))}
            </div>
          </div>
        </details>
      )}

      {/* Native Modal Dialog — modern-web-guidance: dialog */}
      <dialog
        ref={hookDialogRef}
        className="apple-dialog"
        aria-labelledby="hook-dialog-title"
        onClose={handleDialogClose}
      >
        <div className="dialog-inner">
          <h2 id="hook-dialog-title" className="section-title">
            Enable Exclusive Fullscreen Hook Mode?
          </h2>
          <p className="section-subtitle" style={{ margin: 0 }}>
            Klopping&apos;s optional <code>klopping_hook.dll</code> hooks DirectX{" "}
            <code>IDXGISwapChain::Present</code> for legacy exclusive-fullscreen games and native
            swapchain overlays. Kernel anti-cheats (Vanguard, EAC, BattlEye) block unsigned DLL
            injection — keep those games on Safe Capture.
          </p>
          <form method="dialog" className="dialog-actions">
            <button type="submit" value="cancel" className="stl-btn btn-secondary" autoFocus>
              Keep Safe Mode
            </button>
            <span className="spacer" />
            <button type="submit" value="enable" className="stl-btn btn-primary">
              Enable Hook Mode
            </button>
          </form>
        </div>
      </dialog>
    </section>
  );
}
