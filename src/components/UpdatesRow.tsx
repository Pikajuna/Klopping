import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { api, formatBytes } from "../lib/tauri";
import type { UpdateInfo, UpdateProgress } from "../types/klopping";

type Phase =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "current" }
  | { kind: "available"; info: UpdateInfo }
  | { kind: "installing"; info: UpdateInfo; progress: UpdateProgress | null }
  | { kind: "error"; message: string };

/** Version, update check and one-click install of signed updates. */
export function UpdatesRow() {
  const [version, setVersion] = useState<string | null>(null);
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });

  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => setVersion(null));
    // The backend checks quietly at launch and announces what it found.
    const unlistenAvailable = listen<UpdateInfo>("klopping://update-available", (ev) => {
      setPhase((p) => (p.kind === "installing" ? p : { kind: "available", info: ev.payload }));
    });
    const unlistenProgress = listen<UpdateProgress>("klopping://update-progress", (ev) => {
      setPhase((p) => (p.kind === "installing" ? { ...p, progress: ev.payload } : p));
    });
    return () => {
      void unlistenAvailable.then((f) => f());
      void unlistenProgress.then((f) => f());
    };
  }, []);

  const check = async () => {
    setPhase({ kind: "checking" });
    try {
      const info = await api.checkForUpdate();
      setPhase(info ? { kind: "available", info } : { kind: "current" });
    } catch (err) {
      setPhase({ kind: "error", message: String(err) });
    }
  };

  const install = async (info: UpdateInfo) => {
    setPhase({ kind: "installing", info, progress: null });
    try {
      // Klopping restarts into the new version when this succeeds.
      await api.installUpdate();
    } catch (err) {
      setPhase({ kind: "error", message: String(err) });
    }
  };

  let hint: string;
  switch (phase.kind) {
    case "checking":
      hint = "Checking…";
      break;
    case "current":
      hint = "You have the latest version";
      break;
    case "available":
      hint = `Version ${phase.info.version} is available`;
      break;
    case "installing": {
      const p = phase.progress;
      hint = p
        ? `Downloading ${formatBytes(p.downloaded)}${p.total ? ` of ${formatBytes(p.total)}` : ""}…`
        : "Starting download…";
      break;
    }
    case "error":
      hint = phase.message;
      break;
    default:
      hint = "Updates are signed and verified before they install";
  }

  return (
    <div className="pref-row">
      <div className="pref-label-group">
        <span className="pref-label">Klopping {version ? `v${version}` : ""}</span>
        <span
          className="pref-hint"
          role="status"
          data-tone={phase.kind === "error" ? "warning" : undefined}
        >
          {hint}
        </span>
      </div>
      {phase.kind === "available" ? (
        <button
          type="button"
          className="stl-btn btn-primary"
          onClick={() => void install(phase.info)}
        >
          Install &amp; Restart
        </button>
      ) : (
        <button
          type="button"
          className="stl-btn btn-secondary"
          disabled={phase.kind === "checking" || phase.kind === "installing"}
          onClick={() => void check()}
        >
          Check for Updates
        </button>
      )}
    </div>
  );
}
