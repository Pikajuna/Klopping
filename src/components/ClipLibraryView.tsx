import { useRef, useState } from "react";
import { Play, FolderOpen, Trash2, RefreshCw, Film, ExternalLink, AlertCircle } from "lucide-react";
import { api, formatBytes } from "../lib/tauri";
import type { ClipMetadata } from "../types/klopping";

interface ClipLibraryViewProps {
  clips: ClipMetadata[];
  outputDir: string;
  onRefresh: () => void;
  onDelete: (clip: ClipMetadata) => void;
  onOpenFolder: () => void;
}

export function ClipLibraryView({
  clips,
  outputDir,
  onRefresh,
  onDelete,
  onOpenFolder,
}: ClipLibraryViewProps) {
  const [selectedClip, setSelectedClip] = useState<ClipMetadata | null>(null);
  const [playbackVersion, setPlaybackVersion] = useState(0);
  const [playbackError, setPlaybackError] = useState<string | null>(null);
  const [pendingDelete, setPendingDelete] = useState<ClipMetadata | null>(null);
  const deleteDialogRef = useRef<HTMLDialogElement>(null);

  const handleWatchClip = async (clip: ClipMetadata) => {
    setPlaybackError(null);
    try {
      const repaired = await api.prepareClipForPlayback(clip.filePath);
      if (repaired) {
        onRefresh();
      }
      setPlaybackVersion((v) => v + 1);
    } catch (err) {
      setPlaybackError(`Could not prepare clip: ${String(err)}`);
    }
    setSelectedClip(clip);
  };

  const requestDelete = (clip: ClipMetadata) => {
    setPendingDelete(clip);
    deleteDialogRef.current?.showModal();
  };

  const handleDeleteClose = () => {
    const dlg = deleteDialogRef.current;
    if (!dlg) return;
    const action = dlg.returnValue;
    dlg.returnValue = "";
    if (action === "delete" && pendingDelete) {
      if (selectedClip?.id === pendingDelete.id) {
        setSelectedClip(null);
        setPlaybackError(null);
      }
      onDelete(pendingDelete);
    }
    setPendingDelete(null);
  };

  const videoSrc = selectedClip
    ? `${api.clipMediaUrl(selectedClip.filePath)}?v=${playbackVersion}`
    : "";

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 20 }}>
      {selectedClip && (
        <section className="apple-card stl-stagger" style={{ ["--stl-index" as string]: 0 }}>
          <div className="section-header" style={{ marginBottom: 12 }}>
            <div>
              <h2 className="section-title">{selectedClip.fileName}</h2>
              <p className="section-subtitle">
                {selectedClip.qualityLabel} · {formatBytes(selectedClip.sizeBytes)}
              </p>
            </div>
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={() => void api.openClipExternal(selectedClip.filePath)}
              >
                <ExternalLink size={16} aria-hidden="true" />
                <span>System Player</span>
              </button>
              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={() => void api.revealClipInExplorer(selectedClip.filePath)}
              >
                <FolderOpen size={16} aria-hidden="true" />
                <span>Show in Explorer</span>
              </button>
              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={() => {
                  setSelectedClip(null);
                  setPlaybackError(null);
                }}
              >
                Close Player
              </button>
            </div>
          </div>

          {playbackError ? (
            <div
              role="alert"
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
                padding: 16,
                borderRadius: "var(--stl-radius-inner)",
                border: "1px solid var(--danger)",
                background: "var(--surface-2)",
              }}
            >
              <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                <AlertCircle size={18} color="var(--danger)" aria-hidden="true" />
                <span style={{ fontSize: 13.5 }}>{playbackError}</span>
              </div>
              <button
                type="button"
                className="stl-btn btn-primary"
                onClick={() => void api.openClipExternal(selectedClip.filePath)}
              >
                <ExternalLink size={15} aria-hidden="true" />
                <span>Open in System Player</span>
              </button>
            </div>
          ) : (
            <video
              key={`${selectedClip.filePath}-${playbackVersion}`}
              className="clip-video-player"
              controls
              autoPlay
              playsInline
              preload="auto"
              src={videoSrc}
              onError={() =>
                setPlaybackError(
                  "The built-in player could not decode this clip (for example, HEVC without Windows HEVC extensions). Open it in your system player instead.",
                )
              }
            />
          )}
        </section>
      )}

      <section
        className="apple-card stl-stagger"
        style={{ ["--stl-index" as string]: 1 }}
        aria-labelledby="clips-heading"
      >
        <div className="section-header">
          <div>
            <h1 id="clips-heading" className="section-title">
              Clip Library
            </h1>
            <p className="section-subtitle">Saved in {outputDir}</p>
          </div>
          <div style={{ display: "flex", gap: 8 }}>
            <button type="button" className="stl-btn btn-secondary" onClick={onOpenFolder}>
              <FolderOpen size={16} aria-hidden="true" />
              <span>Open Folder</span>
            </button>
            <button type="button" className="stl-btn btn-secondary" onClick={onRefresh}>
              <RefreshCw size={16} aria-hidden="true" />
              <span>Refresh</span>
            </button>
          </div>
        </div>

        {clips.length === 0 ? (
          <div
            style={{
              padding: "36px 20px",
              textAlign: "center",
              color: "var(--text-secondary)",
            }}
          >
            <Film size={36} style={{ opacity: 0.45, marginBottom: 10 }} aria-hidden="true" />
            <p style={{ margin: 0, fontWeight: 600 }}>No clips saved yet</p>
            <p style={{ margin: "6px 0 0", fontSize: 13.5 }}>
              Arm Instant Replay on the Capture tab and hit your save hotkey to capture your first
              highlight.
            </p>
          </div>
        ) : (
          <div className="clips-grid">
            {clips.map((clip, i) => (
              <article
                key={clip.id}
                className="clip-card stl-stagger"
                style={{ ["--stl-index" as string]: Math.min(i, 5) }}
              >
                <div style={{ display: "flex", justifyContent: "space-between", gap: 8 }}>
                  <span className="recommended-pill">{clip.qualityLabel}</span>
                  <span style={{ fontSize: 12, color: "var(--text-secondary)", fontVariantNumeric: "tabular-nums" }}>
                    {formatBytes(clip.sizeBytes)}
                  </span>
                </div>
                <strong
                  style={{
                    fontSize: 13.5,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                  title={clip.fileName}
                >
                  {clip.fileName}
                </strong>
                <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                  {new Date(clip.createdAt).toLocaleString()}
                </span>
                <div style={{ display: "flex", gap: 8, marginTop: 4 }}>
                  <button
                    type="button"
                    className="stl-btn btn-primary"
                    style={{ flex: 1 }}
                    onClick={() => void handleWatchClip(clip)}
                  >
                    <Play size={15} aria-hidden="true" />
                    <span>Watch</span>
                  </button>
                  <button
                    type="button"
                    className="stl-btn btn-secondary"
                    aria-label={`Reveal ${clip.fileName} in Explorer`}
                    onClick={() => void api.revealClipInExplorer(clip.filePath)}
                  >
                    <FolderOpen size={15} aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    className="stl-btn btn-destructive"
                    aria-label={`Delete ${clip.fileName}`}
                    onClick={() => requestDelete(clip)}
                  >
                    <Trash2 size={15} aria-hidden="true" />
                  </button>
                </div>
              </article>
            ))}
          </div>
        )}
      </section>

      {/* Destructive confirmation <dialog> — safe Cancel autofocused, Delete spatially separated */}
      <dialog
        ref={deleteDialogRef}
        className="apple-dialog"
        aria-labelledby="delete-dialog-title"
        onClose={handleDeleteClose}
      >
        <div className="dialog-inner">
          <h2 id="delete-dialog-title" className="section-title">
            Delete this clip permanently?
          </h2>
          <p className="section-subtitle" style={{ margin: 0 }}>
            {pendingDelete?.fileName} will be removed from disk. This action cannot be undone.
          </p>
          <form method="dialog" className="dialog-actions">
            <button type="submit" value="delete" className="stl-btn btn-destructive">
              Delete Clip
            </button>
            <span className="spacer" />
            <button type="submit" value="cancel" className="stl-btn btn-primary" autoFocus>
              Keep Clip
            </button>
          </form>
        </div>
      </dialog>
    </div>
  );
}
