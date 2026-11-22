import { useCallback, useEffect, useRef, useState } from "react";
import { RotateCcw } from "lucide-react";
import { api } from "../lib/tauri";
import {
  extractModifiers,
  formatKeycapLabel,
  interpretKeyEvent,
  splitHotkeyTokens,
} from "../lib/hotkeys";

const DEFAULT_HOTKEY = "Alt+F10";

type RecorderState = "idle" | "recording" | "saved" | "error";

interface HotkeyRecorderProps {
  id: string;
  describedBy?: string;
  value: string;
  onCommit: (nextHotkey: string) => Promise<boolean>;
}

export function HotkeyRecorder({ id, describedBy, value, onCommit }: HotkeyRecorderProps) {
  const [state, setState] = useState<RecorderState>("idle");
  const [heldModifiers, setHeldModifiers] = useState<string[]>([]);
  const [statusMessage, setStatusMessage] = useState<string>("");
  const buttonRef = useRef<HTMLButtonElement | null>(null);
  const resetTimerRef = useRef<number | null>(null);
  const capturingRef = useRef(false);

  const clearResetTimer = () => {
    if (resetTimerRef.current !== null) {
      window.clearTimeout(resetTimerRef.current);
      resetTimerRef.current = null;
    }
  };

  const stopRecording = useCallback(async (resumeBackend: boolean) => {
    if (!capturingRef.current) return;
    capturingRef.current = false;
    setHeldModifiers([]);
    if (resumeBackend) {
      try {
        await api.setHotkeyCaptureMode(false);
      } catch {
        // Backend re-registration warning is non-fatal on cancel
      }
    }
  }, []);

  const startRecording = useCallback(async () => {
    clearResetTimer();
    capturingRef.current = true;
    setHeldModifiers([]);
    setState("recording");
    setStatusMessage("Listening for key combination. Press Escape to cancel.");
    buttonRef.current?.focus();
    try {
      await api.setHotkeyCaptureMode(true);
    } catch {
      // Even if pause fails, still listen for key presses
    }
  }, []);

  const cancelRecording = useCallback(() => {
    if (!capturingRef.current) return;
    void stopRecording(true);
    setState("idle");
    setStatusMessage(`Cancelled. Hotkey remains ${value}.`);
  }, [stopRecording, value]);

  useEffect(() => {
    if (state !== "recording") return;

    const handleKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.repeat) return;

      const parsed = interpretKeyEvent(e);
      if (parsed.kind === "cancel") {
        cancelRecording();
        return;
      }

      if (parsed.kind === "modifiersOnly") {
        setHeldModifiers(parsed.modifiers);
        return;
      }

      if (parsed.kind === "unsupported") {
        setState("error");
        setHeldModifiers([]);
        setStatusMessage(`Key "${parsed.keyName}" cannot be used as a global hotkey.`);
        void stopRecording(true);
        clearResetTimer();
        resetTimerRef.current = window.setTimeout(() => setState("idle"), 2000);
        return;
      }

      // Valid key or modifier+key combination captured!
      capturingRef.current = false;
      setHeldModifiers([]);
      void (async () => {
        const ok = await onCommit(parsed.hotkey);
        if (ok) {
          setState("saved");
          setStatusMessage(`Save hotkey set to ${parsed.hotkey}.`);
          clearResetTimer();
          resetTimerRef.current = window.setTimeout(() => setState("idle"), 1500);
        } else {
          setState("error");
          setStatusMessage(`Could not register ${parsed.hotkey}. Kept ${value}.`);
          clearResetTimer();
          resetTimerRef.current = window.setTimeout(() => setState("idle"), 2000);
        }
      })();
    };

    const handleKeyUp = (e: KeyboardEvent) => {
      if (!capturingRef.current) return;
      e.preventDefault();
      e.stopPropagation();
      setHeldModifiers(extractModifiers(e));
    };

    const handleWindowBlur = () => {
      cancelRecording();
    };

    window.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("keyup", handleKeyUp, true);
    window.addEventListener("blur", handleWindowBlur);

    return () => {
      window.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("keyup", handleKeyUp, true);
      window.removeEventListener("blur", handleWindowBlur);
    };
  }, [state, cancelRecording, onCommit, stopRecording, value]);

  // Ensure global hotkey is resumed if component unmounts while recording
  useEffect(() => {
    return () => {
      clearResetTimer();
      if (capturingRef.current) {
        capturingRef.current = false;
        void api.setHotkeyCaptureMode(false);
      }
    };
  }, []);

  const handleResetDefault = async () => {
    clearResetTimer();
    if (capturingRef.current) {
      capturingRef.current = false;
      setHeldModifiers([]);
    }
    const ok = await onCommit(DEFAULT_HOTKEY);
    if (ok) {
      setState("saved");
      setStatusMessage(`Hotkey reset to ${DEFAULT_HOTKEY}.`);
      resetTimerRef.current = window.setTimeout(() => setState("idle"), 1500);
    } else {
      setState("error");
      setStatusMessage(`Could not reset hotkey to ${DEFAULT_HOTKEY}.`);
      resetTimerRef.current = window.setTimeout(() => setState("idle"), 2000);
    }
  };

  const currentTokens = splitHotkeyTokens(value);

  return (
    <div className="hotkey-recorder">
      <button
        ref={buttonRef}
        id={id}
        type="button"
        className="stl-btn hotkey-btn"
        data-state={state}
        aria-pressed={state === "recording"}
        aria-describedby={describedBy}
        onClick={() => {
          if (state === "recording") {
            cancelRecording();
          } else {
            void startRecording();
          }
        }}
        onBlur={() => {
          if (state === "recording") {
            cancelRecording();
          }
        }}
      >
        {state === "recording" ? (
          <span className="hotkey-recording-content">
            <span className="hotkey-rec-dot" aria-hidden="true" />
            {heldModifiers.length > 0 ? (
              <span className="hotkey-caps">
                {heldModifiers.map((mod) => (
                  <kbd key={mod} className="hotkey-cap">
                    {mod}
                  </kbd>
                ))}
                <span className="hotkey-plus" aria-hidden="true">
                  +
                </span>
                <span className="hotkey-ellipsis">…</span>
              </span>
            ) : (
              <span className="hotkey-prompt">Press key or combo…</span>
            )}
          </span>
        ) : (
          <span className="hotkey-idle-content">
            <span className="hotkey-caps">
              {currentTokens.map((tok, idx) => (
                <span key={`${tok}-${idx}`} className="hotkey-token-group">
                  {idx > 0 && (
                    <span className="hotkey-plus" aria-hidden="true">
                      +
                    </span>
                  )}
                  <kbd className="hotkey-cap">{formatKeycapLabel(tok)}</kbd>
                </span>
              ))}
            </span>
            {state === "saved" ? (
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                <path
                  className="stl-check-path"
                  d="M5 13l4 4L19 7"
                  stroke="currentColor"
                  strokeWidth="2.6"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
            ) : (
              <span className="hotkey-action-cue">Bind</span>
            )}
          </span>
        )}
      </button>

      {state === "recording" ? (
        <button
          type="button"
          className="stl-btn btn-ghost hotkey-aux-btn"
          onMouseDown={(e) => e.preventDefault()}
          onClick={cancelRecording}
        >
          Cancel
        </button>
      ) : (
        value !== DEFAULT_HOTKEY && (
          <button
            type="button"
            className="stl-btn btn-ghost hotkey-aux-btn"
            aria-label={`Reset hotkey to ${DEFAULT_HOTKEY}`}
            title={`Reset to ${DEFAULT_HOTKEY}`}
            onClick={() => void handleResetDefault()}
          >
            <RotateCcw size={13} aria-hidden="true" />
            <span>Reset</span>
          </button>
        )
      )}

      <span className="visually-hidden" role="status" aria-live="polite">
        {statusMessage}
      </span>
    </div>
  );
}
