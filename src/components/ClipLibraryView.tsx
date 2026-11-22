import { useEffect, useMemo, useRef, useState } from "react";
import { DitherCanvas } from "./DitherCanvas";
import {
  PixelAlert,
  PixelExternal,
  PixelFolder,
  PixelPlay,
  PixelRefresh,
  PixelTrash,
} from "./PixelIcons";
import { api, formatBytes } from "../lib/tauri";
import type { ClipMetadata } from "../types/klopping";

interface ClipLibraryViewProps {
  clips: ClipMetadata[];
  outputDir: string;
  armed: boolean;
  onToggleArm: () => void;
  onRefresh: () => void;
  onDelete: (clip: ClipMetadata) => void;
  onOpenFolder: () => void;
}

type FormatFilter = "ALL" | "MP4" | "MKV" | "MOV";

export function ClipLibraryView({
  clips,
  outputDir,
  armed,
  onToggleArm,
  onRefresh,
  onDelete,
  onOpenFolder,
}: ClipLibraryViewProps) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [formatFilter, setFormatFilter] = useState<FormatFilter>("ALL");
  const [playbackVersion, setPlaybackVersion] = useState(0);
  const [playbackError, setPlaybackError] = useState<string | null>(null);
  const [pendingDelete, setPendingDelete] = useState<ClipMetadata | null>(null);
  const deleteDialogRef = useRef<HTMLDialogElement>(null);

  const filteredClips = useMemo(() => {
    if (formatFilter === "ALL") return clips;
    return clips.filter((c) => (c.format || "MP4").toUpperCase() === formatFilter);
  }, [clips, formatFilter]);

  const selectedClip = useMemo(() => {
    if (selectedId) {
      const found = clips.find((c) => c.id === selectedId);
      if (found) return found;
    }
    return filteredClips[0] ?? null;
  }, [clips, filteredClips, selectedId]);

  const selectClipForPlayback = async (clip: ClipMetadata) => {
    setSelectedId(clip.id);
    setPlaybackError(null);
    try {
      const repaired = await api.prepareClipForPlayback(clip.filePath);
      if (repaired) {
        onRefresh();
      }
      setPlaybackVersion((v) => v + 1);
    } catch (err) {
      setPlaybackError(String(err));
    }
  };

  // Auto-prepare the initially selected clip once when clips load
  const preparedFirstRef = useRef<string | null>(null);
  useEffect(() => {
    if (selectedClip && preparedFirstRef.current !== selectedClip.id) {
      preparedFirstRef.current = selectedClip.id;
      void api.prepareClipForPlayback(selectedClip.filePath).then((repaired) => {
        if (repaired) {
          onRefresh();
          setPlaybackVersion((v) => v + 1);
        }
      });
    }
  }, [selectedClip, onRefresh]);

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
      if (selectedId === pendingDelete.id) {
        setSelectedId(null);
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
    <div className="studio-split">
      {/* Left: Full Theater Video Stage + Inspector Action Bar */}
      <section className="theater-pane" aria-label="Clip player">
        <div className="theater-stage">
          {!selectedClip ? (
            <div className="theater-empty">
              <div className="theater-dither-frame">
                <DitherCanvas
                  motif="reel"
                  width={160}
                  height={88}
                  armed={armed}
                  className="theater-dither-art"
                />
                <div className="theater-dither-caption mono">
                  <span>{armed ? "[DECK :: ARMED]" : "[DECK :: IDLE]"}</span>
                  <span>1-BIT BAYER</span>
                </div>
              </div>

              <p className="theater-empty-title">No clips recorded</p>
              <p className="theater-empty-sub mono">{outputDir}</p>
              <div style={{ display: "flex", gap: 10, marginTop: 4 }}>
                {!armed && (
                  <button type="button" className="stl-btn btn-primary" onClick={onToggleArm}>
                    <PixelPlay size={13} />
                    <span>Arm Replay</span>
                  </button>
                )}
                <button type="button" className="stl-btn btn-secondary" onClick={onOpenFolder}>
                  <PixelFolder size={14} />
                  <span>Open Folder</span>
                </button>
              </div>
            </div>
          ) : playbackError ? (
            <div className="theater-error" role="alert">
              <PixelAlert size={24} style={{ color: "var(--danger)" }} />
              <span style={{ fontSize: 12.5 }}>{playbackError}</span>
              <button
                type="button"
                className="stl-btn btn-primary"
                onClick={() => void api.openClipExternal(selectedClip.filePath)}
              >
                <PixelExternal size={14} />
                <span>Open in System Player</span>
              </button>
            </div>
          ) : (
            <video
              key={`${selectedClip.filePath}-${playbackVersion}`}
              className="theater-video"
              controls
              playsInline
              preload="auto"
              src={videoSrc}
              onError={() =>
                setPlaybackError(
                  `Built-in player cannot decode this ${selectedClip.format || "video"} stream (e.g. HEVC without Windows HEVC extensions). Open in your system player instead.`,
                )
              }
            />
          )}
        </div>

        {selectedClip && (
          <div className="theater-bar">
            <div className="theater-meta">
              <span className="theater-filename" title={selectedClip.fileName}>
                {selectedClip.fileName}
              </span>
              <span className="theater-specs mono">
                [{selectedClip.qualityLabel}] · [{(selectedClip.format || "MP4").toUpperCase()}]
                {selectedClip.durationHintSecs ? ` · ${selectedClip.durationHintSecs}s` : ""} ·{" "}
                {formatBytes(selectedClip.sizeBytes)} ·{" "}
                {new Date(selectedClip.createdAt).toLocaleString()}
              </span>
            </div>

            <div className="theater-actions">
              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={() => void api.openClipExternal(selectedClip.filePath)}
              >
                <PixelExternal size={14} />
                <span>Player</span>
              </button>
              <button
                type="button"
                className="stl-btn btn-secondary"
                onClick={() => void api.revealClipInExplorer(selectedClip.filePath)}
              >
                <PixelFolder size={14} />
                <span>Reveal</span>
              </button>
              <button
                type="button"
                className="stl-btn btn-destructive"
                aria-label={`Delete ${selectedClip.fileName}`}
                title="Delete clip"
                onClick={() => requestDelete(selectedClip)}
              >
                <PixelTrash size={14} />
              </button>
            </div>
          </div>
        )}
      </section>

      {/* Right: Clip Library Rail */}
      <aside className="clip-rail" aria-label="Clip library">
        <div className="clip-rail-header">
          <div className="format-filter" role="group" aria-label="Filter by format">
            {(["ALL", "MP4", "MKV", "MOV"] as FormatFilter[]).map((fmt) => (
              <button
                key={fmt}
                type="button"
                className="filter-pill"
                aria-pressed={formatFilter === fmt}
                onClick={() => setFormatFilter(fmt)}
              >
                {fmt}
              </button>
            ))}
          </div>

          <div style={{ display: "flex", gap: 2 }}>
            <button
              type="button"
              className="win-btn"
              aria-label="Open clips folder"
              title="Open folder"
              onClick={onOpenFolder}
            >
              <PixelFolder size={14} />
            </button>
            <button
              type="button"
              className="win-btn"
              aria-label="Refresh clips"
              title="Refresh"
              onClick={onRefresh}
            >
              <PixelRefresh size={14} />
            </button>
          </div>
        </div>

        <div className="clip-list scroll-pane">
          {filteredClips.length === 0 ? (
            <div className="rail-empty-ascii mono">
              {formatFilter === "ALL" ? "[ 0 CLIPS IN VAULT ]" : `[ NO ${formatFilter} CLIPS ]`}
            </div>
          ) : (
            filteredClips.map((clip, i) => {
              const active = selectedClip?.id === clip.id;
              const thumbSrc = `${api.clipMediaUrl(clip.filePath)}#t=0.1`;
              return (
                <button
                  key={clip.id}
                  type="button"
                  className="clip-row stl-stagger"
                  style={{ ["--stl-index" as string]: Math.min(i, 6) }}
                  aria-current={active ? "true" : undefined}
                  onClick={() => void selectClipForPlayback(clip)}
                >
                  <div className="clip-thumb-box" aria-hidden="true">
                    <video
                      className="clip-thumb-video"
                      muted
                      playsInline
                      preload="metadata"
                      src={thumbSrc}
                    />
                    {clip.durationHintSecs && (
                      <span className="clip-thumb-dur">{clip.durationHintSecs}s</span>
                    )}
                  </div>

                  <div className="clip-row-info">
                    <span className="clip-row-name" title={clip.fileName}>
                      {clip.fileName.replace(/^Klopping_/, "")}
                    </span>
                    <div className="clip-row-tags">
                      <span className="tag-chip">{clip.qualityLabel}</span>
                      <span className="tag-chip">{(clip.format || "MP4").toUpperCase()}</span>
                      <span className="clip-row-date mono">{formatBytes(clip.sizeBytes)}</span>
                    </div>
                    <span className="clip-row-date">
                      {new Date(clip.createdAt).toLocaleTimeString([], {
                        hour: "2-digit",
                        minute: "2-digit",
                      })}
                      {" · "}
                      {new Date(clip.createdAt).toLocaleDateString()}
                    </span>
                  </div>
                </button>
              );
            })
          )}
        </div>
      </aside>

      {/* Destructive confirmation <dialog> — Fitts's Law spatial separation */}
      <dialog
        ref={deleteDialogRef}
        className="studio-dialog"
        aria-labelledby="delete-dialog-title"
        onClose={handleDeleteClose}
      >
        <div className="dialog-inner">
          <h2 id="delete-dialog-title" className="dialog-title">
            Delete clip permanently?
          </h2>
          <p className="dialog-body mono">{pendingDelete?.fileName}</p>
          <form method="dialog" className="dialog-actions">
            <button type="submit" value="delete" className="stl-btn btn-destructive">
              Delete
            </button>
            <span className="spacer" />
            <button type="submit" value="cancel" className="stl-btn btn-primary" autoFocus>
              Cancel
            </button>
          </form>
        </div>
      </dialog>
    </div>
  );
}
