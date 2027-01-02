import { describeProgress, installUpdate, postponeUpdate, useUpdates } from "../lib/updates";

/** Popup that offers a new version. It stays until the user answers it. */
export function UpdatePrompt() {
  const { phase, prompt } = useUpdates();
  if (!prompt || !("info" in phase) || !phase.info) return null;
  const { info } = phase;
  const installing = phase.kind === "installing";
  const progress = phase.kind === "installing" ? phase.progress : null;

  return (
    <div className="update-prompt stl-toast" role="group" aria-labelledby="update-prompt-title">
      <span id="update-prompt-title" className="update-prompt-title">
        Klopping {info.version} is available
      </span>
      {installing ? (
        // Changes many times a second, so it is not read out.
        <div className="update-prompt-progress" aria-live="off">
          <span>{describeProgress(progress)}</span>
          <progress
            aria-label="Update download"
            max={progress?.total ?? undefined}
            value={progress?.total ? progress.downloaded : undefined}
          />
        </div>
      ) : (
        <>
          <span
            className="update-prompt-text"
            data-tone={phase.kind === "error" ? "error" : undefined}
          >
            {phase.kind === "error"
              ? phase.message
              : `You have ${info.currentVersion}. Installing stops the replay and restarts Klopping.`}
          </span>
          <div className="update-prompt-actions">
            <button
              type="button"
              className="stl-btn btn-primary"
              onClick={() => void installUpdate(info)}
            >
              {phase.kind === "error" ? "Try Again" : "Install & Restart"}
            </button>
            <button
              type="button"
              className="stl-btn btn-secondary"
              onClick={() => postponeUpdate(info)}
            >
              Later
            </button>
          </div>
        </>
      )}
    </div>
  );
}
