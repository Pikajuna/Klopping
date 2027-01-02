import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { checkForUpdate, describeProgress, installUpdate, useUpdates } from "../lib/updates";

/** Version, update check and one-click install of signed updates. */
export function UpdatesRow() {
  const [version, setVersion] = useState<string | null>(null);
  const { phase } = useUpdates();

  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => setVersion(null));
  }, []);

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
    case "installing":
      hint = describeProgress(phase.progress);
      break;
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
          onClick={() => void installUpdate(phase.info)}
        >
          Install &amp; Restart
        </button>
      ) : (
        <button
          type="button"
          className="stl-btn btn-secondary"
          disabled={phase.kind === "checking" || phase.kind === "installing"}
          onClick={() => void checkForUpdate()}
        >
          Check for Updates
        </button>
      )}
    </div>
  );
}
