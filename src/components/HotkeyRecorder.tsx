import { useCallback, useEffect, useRef, useState } from "react";
import { PixelReset } from "./PixelIcons";
import { api } from "../lib/tauri";
import {
  codeToMainKey,
  codeToModifier,
  extractModifiers,
  formatChord,
  formatKeycapLabel,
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
  const [liveTokens, setLiveTokens] = useState<string[]>([]);
  const [hasMainKey, setHasMainKey] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string>("");
  const buttonRef = useRef<HTMLButtonElement | null>(null);
  const resetTimerRef = useRef<number | null>(null);
  const capturingRef = useRef(false);
  const chordModsRef = useRef<Set<string>>(new Set());
  const chordMainKeyRef = useRef<string | null>(null);

  const clearChord = useCallback(() => {
    chordModsRef.current.clear();
    chordMainKeyRef.current = null;
    setLiveTokens([]);
    setHasMainKey(false);
  }, []);

  const clearResetTimer = () => {
    if (resetTimerRef.current !== null) {
      window.clearTimeout(resetTimerRef.current);
      resetTimerRef.current = null;
    }
  };

  const stopRecording = useCallback(
    async (resumeBackend: boolean) => {
      if (!capturingRef.current) return;
      capturingRef.current = false;
      clearChord();
      if (resumeBackend) {
        try {
          await api.setHotkeyCaptureMode(false);
        } catch {
          // Backend re-registration warning is non-fatal on cancel
        }
      }
    },
    [clearChord],
  );

  const startRecording = useCallback(async () => {
    clearResetTimer();
    capturingRef.current = true;
    clearChord();
    setState("recording");
    setStatusMessage("Listening for key combination. Press Escape to cancel.");
    buttonRef.current?.focus();
    try {
      await api.setHotkeyCaptureMode(true);
    } catch {
      // Even if pause fails, still listen for key presses
    }
  }, [clearChord]);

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
      if (e.repeat || !capturingRef.current) return;

      const eventMods = extractModifiers(e);
      const codeMod = codeToModifier(e.code);

      // Bare Escape cancels recording (Jakob's Law)
      if (
        e.code === "Escape" &&
        eventMods.length === 0 &&
        chordModsRef.current.size === 0 &&
        chordMainKeyRef.current === null
      ) {
        cancelRecording();
        return;
      }

      // Accumulate modifiers regardless of press order (Postel's Law: simultaneous Alt+K or K+Alt)
      for (const mod of eventMods) {
        chordModsRef.current.add(mod);
      }
      if (codeMod) {
        chordModsRef.current.add(codeMod);
      } else {
        const mainKey = codeToMainKey(e.code);
        if (!mainKey) {
          setState("error");
          setStatusMessage(`Key "${e.key || e.code || "Unknown"}" cannot be used as a global hotkey.`);
          void stopRecording(true);
          clearResetTimer();
          resetTimerRef.current = window.setTimeout(() => setState("idle"), 2000);
          return;
        }
        chordMainKeyRef.current = mainKey;
      }

      const chord = formatChord(chordModsRef.current, chordMainKeyRef.current);
      setLiveTokens(chord.tokens);
      setHasMainKey(chordMainKeyRef.current !== null);
    };

    const handleKeyUp = (e: KeyboardEvent) => {
      if (!capturingRef.current) return;
      e.preventDefault();
      e.stopPropagation();

      // If a main key was pressed during this chord, commit the full accumulated combination on release.
      if (chordMainKeyRef.current !== null) {
        const { hotkey } = formatChord(chordModsRef.current, chordMainKeyRef.current);
        capturingRef.current = false;
        clearChord();
        void (async () => {
          const ok = await onCommit(hotkey);
          if (ok) {
            setState("saved");
            setStatusMessage(`Save hotkey set to ${hotkey}.`);
            clearResetTimer();
            resetTimerRef.current = window.setTimeout(() => setState("idle"), 1500);
          } else {
            setState("error");
            setStatusMessage(`Could not register ${hotkey}. Kept ${value}.`);
            clearResetTimer();
            resetTimerRef.current = window.setTimeout(() => setState("idle"), 2000);
          }
        })();
        return;
      }

      // Only modifiers were held and released without a main key — keep listening and update preview.
      const remaining = extractModifiers(e);
      chordModsRef.current = new Set(remaining);
      setLiveTokens(remaining);
      setHasMainKey(false);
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
  }, [state, cancelRecording, clearChord, onCommit, stopRecording, value]);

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
      clearChord();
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
            {liveTokens.length > 0 ? (
              <span className="hotkey-caps">
                {liveTokens.map((tok, idx) => (
                  <span key={`${tok}-${idx}`} className="hotkey-token-group">
                    {idx > 0 && (
                      <span className="hotkey-plus" aria-hidden="true">
                        +
                      </span>
                    )}
                    <kbd className="hotkey-cap">{formatKeycapLabel(tok)}</kbd>
                  </span>
                ))}
                {!hasMainKey && (
                  <>
                    <span className="hotkey-plus" aria-hidden="true">
                      +
                    </span>
                    <span className="hotkey-ellipsis">…</span>
                  </>
                )}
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
            <PixelReset size={13} />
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
