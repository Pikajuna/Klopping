import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { formatTimecode } from "./ClipTimelineDock";
import { clipTitle } from "../lib/clips";
import { formatBytes } from "../lib/tauri";
import { useDialogLightDismiss } from "../lib/useDialogLightDismiss";
import type { ClipMetadata } from "../types/klopping";

interface RenameDialogProps {
  clip: ClipMetadata | null;
  onClose: () => void;
  onRename: (clip: ClipMetadata, title: string) => void;
}

export function RenameDialog({ clip, onClose, onRename }: RenameDialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [text, setText] = useState("");
  useDialogLightDismiss(ref);

  useEffect(() => {
    if (!clip) return;
    setText(clip.title ?? "");
    ref.current?.showModal();
    inputRef.current?.focus();
  }, [clip]);

  return (
    <dialog
      ref={ref}
      className="studio-dialog"
      aria-labelledby="rename-title"
      onClose={onClose}
      {...({ closedby: "any" } as Record<string, string>)}
    >
      <form
        className="dialog-inner"
        onSubmit={(e) => {
          e.preventDefault();
          if (clip) onRename(clip, text);
          ref.current?.close();
        }}
      >
        <h2 id="rename-title" className="dialog-title">
          Rename clip
        </h2>
        <input
          ref={inputRef}
          type="text"
          className="studio-input"
          aria-label="Clip name"
          maxLength={80}
          placeholder={clip ? clipTitle({ ...clip, title: null }) : ""}
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
        <p className="dialog-body">
          The name shows in Klopping. The file keeps its own name. Leave it empty to go back to the
          game name.
        </p>
        <div className="dialog-actions">
          <span className="spacer" />
          <button type="button" className="stl-btn btn-secondary" onClick={() => ref.current?.close()}>
            Cancel
          </button>
          <button type="submit" className="stl-btn btn-primary">
            Save name
          </button>
        </div>
      </form>
    </dialog>
  );
}

const SHARE_SIZES = [
  { mb: 10, label: "10 MB", note: "Fits Discord without Nitro" },
  { mb: 50, label: "50 MB", note: "Fits Discord Nitro Basic" },
  { mb: 500, label: "500 MB", note: "Fits Discord Nitro" },
];

export interface ShareRequest {
  clip: ClipMetadata;
  startSecs: number;
  endSecs: number;
  /** Only part of the clip is selected. */
  partial: boolean;
}

interface ShareDialogProps {
  request: ShareRequest | null;
  onClose: () => void;
  onExport: (request: ShareRequest, maxMb: number) => Promise<boolean>;
}

/** Make a smaller MP4 copy that fits an upload limit. */
export function ShareDialog({ request, onClose, onExport }: ShareDialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const [maxMb, setMaxMb] = useState(10);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState(0);
  useDialogLightDismiss(ref);

  useEffect(() => {
    if (request && !ref.current?.open) ref.current?.showModal();
  }, [request]);

  useEffect(() => {
    if (!busy) return;
    const unlisten = listen<number>("klopping://export-progress", (ev) => setProgress(ev.payload));
    return () => void unlisten.then((f) => f());
  }, [busy]);

  const size = SHARE_SIZES.find((s) => s.mb === maxMb) ?? SHARE_SIZES[0];
  const alreadyFits =
    request && !request.partial && request.clip.sizeBytes <= maxMb * 1024 * 1024;

  const run = async () => {
    if (!request || busy) return;
    setProgress(0);
    setBusy(true);
    const ok = await onExport(request, maxMb);
    setBusy(false);
    if (ok) ref.current?.close();
  };

  return (
    <dialog
      ref={ref}
      className="studio-dialog"
      aria-labelledby="share-title"
      onClose={onClose}
      {...({ closedby: "any" } as Record<string, string>)}
    >
      <div className="dialog-inner">
        <h2 id="share-title" className="dialog-title">
          Make a copy to share
        </h2>
        {request && (
          <p className="dialog-body">
            {request.partial
              ? `Selected part, ${formatTimecode(request.startSecs)} to ${formatTimecode(request.endSecs)}`
              : `Whole clip, ${formatTimecode(request.endSecs)}, ${formatBytes(request.clip.sizeBytes)}`}
          </p>
        )}
        <div className="segmented segmented--fill" role="group" aria-label="Largest file size">
          {SHARE_SIZES.map((s) => (
            <button
              key={s.mb}
              type="button"
              className="stl-btn seg-btn"
              aria-pressed={maxMb === s.mb}
              disabled={busy}
              onClick={() => setMaxMb(s.mb)}
            >
              {s.label}
            </button>
          ))}
        </div>
        <p className="dialog-body">
          {alreadyFits
            ? "This clip is already small enough. You can share the original file."
            : `${size.note}. Long clips get a lower resolution to fit.`}
        </p>
        {busy && (
          <div
            className="buffer-track"
            role="progressbar"
            aria-label="Export progress"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={Math.round(progress * 100)}
          >
            <div className="buffer-fill" style={{ transform: `scaleX(${progress})` }} />
          </div>
        )}
        <div className="dialog-actions">
          <span className="spacer" />
          <button type="button" className="stl-btn btn-secondary" onClick={() => ref.current?.close()}>
            {busy ? "Hide" : "Cancel"}
          </button>
          <button
            type="button"
            className="stl-btn btn-primary"
            disabled={busy || !request}
            onClick={() => void run()}
          >
            {busy ? `Making copy ${Math.round(progress * 100)}%` : "Make copy"}
          </button>
        </div>
      </div>
    </dialog>
  );
}
