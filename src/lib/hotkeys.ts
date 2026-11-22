/**
 * Maps browser KeyboardEvent codes & modifiers to canonical strings
 * guaranteed to parse cleanly in `global-hotkey` / `tauri-plugin-global-shortcut`.
 */

export const MODIFIER_ORDER = ["Ctrl", "Alt", "Shift", "Super"] as const;

const MODIFIER_CODE_MAP: Record<string, (typeof MODIFIER_ORDER)[number]> = {
  ControlLeft: "Ctrl",
  ControlRight: "Ctrl",
  AltLeft: "Alt",
  AltRight: "Alt",
  ShiftLeft: "Shift",
  ShiftRight: "Shift",
  MetaLeft: "Super",
  MetaRight: "Super",
};

const MODIFIER_CODES = new Set(Object.keys(MODIFIER_CODE_MAP));

export function codeToModifier(code: string): (typeof MODIFIER_ORDER)[number] | null {
  return MODIFIER_CODE_MAP[code] ?? null;
}

export function codeToMainKey(code: string): string | null {
  return CODE_TO_HOTKEY_TOKEN[code] ?? null;
}

export function formatChord(
  modifiers: Iterable<string>,
  mainKey: string | null,
): { tokens: string[]; hotkey: string } {
  const modSet = new Set(modifiers);
  const tokens: string[] = [];
  for (const mod of MODIFIER_ORDER) {
    if (modSet.has(mod)) tokens.push(mod);
  }
  if (mainKey) {
    tokens.push(mainKey);
  }
  return {
    tokens,
    hotkey: tokens.join("+"),
  };
}

const CODE_TO_HOTKEY_TOKEN: Record<string, string> = {
  // Letters (A-Z)
  KeyA: "A",
  KeyB: "B",
  KeyC: "C",
  KeyD: "D",
  KeyE: "E",
  KeyF: "F",
  KeyG: "G",
  KeyH: "H",
  KeyI: "I",
  KeyJ: "J",
  KeyK: "K",
  KeyL: "L",
  KeyM: "M",
  KeyN: "N",
  KeyO: "O",
  KeyP: "P",
  KeyQ: "Q",
  KeyR: "R",
  KeyS: "S",
  KeyT: "T",
  KeyU: "U",
  KeyV: "V",
  KeyW: "W",
  KeyX: "X",
  KeyY: "Y",
  KeyZ: "Z",

  // Digits (0-9)
  Digit0: "0",
  Digit1: "1",
  Digit2: "2",
  Digit3: "3",
  Digit4: "4",
  Digit5: "5",
  Digit6: "6",
  Digit7: "7",
  Digit8: "8",
  Digit9: "9",

  // Function keys (F1-F24)
  F1: "F1",
  F2: "F2",
  F3: "F3",
  F4: "F4",
  F5: "F5",
  F6: "F6",
  F7: "F7",
  F8: "F8",
  F9: "F9",
  F10: "F10",
  F11: "F11",
  F12: "F12",
  F13: "F13",
  F14: "F14",
  F15: "F15",
  F16: "F16",
  F17: "F17",
  F18: "F18",
  F19: "F19",
  F20: "F20",
  F21: "F21",
  F22: "F22",
  F23: "F23",
  F24: "F24",

  // Numpad
  Numpad0: "Numpad0",
  Numpad1: "Numpad1",
  Numpad2: "Numpad2",
  Numpad3: "Numpad3",
  Numpad4: "Numpad4",
  Numpad5: "Numpad5",
  Numpad6: "Numpad6",
  Numpad7: "Numpad7",
  Numpad8: "Numpad8",
  Numpad9: "Numpad9",
  NumpadAdd: "NumpadAdd",
  NumpadSubtract: "NumpadSubtract",
  NumpadMultiply: "NumpadMultiply",
  NumpadDivide: "NumpadDivide",
  NumpadDecimal: "NumpadDecimal",
  NumpadEnter: "NumpadEnter",
  NumpadEqual: "NumpadEqual",
  NumLock: "NumLock",

  // Navigation & Editing
  Space: "Space",
  Enter: "Enter",
  Tab: "Tab",
  Backspace: "Backspace",
  Delete: "Delete",
  Insert: "Insert",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  ArrowUp: "ArrowUp",
  ArrowDown: "ArrowDown",
  ArrowLeft: "ArrowLeft",
  ArrowRight: "ArrowRight",
  PrintScreen: "PrintScreen",
  ScrollLock: "ScrollLock",
  Pause: "Pause",
  CapsLock: "CapsLock",

  // Punctuation
  Backquote: "Backquote",
  Minus: "Minus",
  Equal: "Equal",
  BracketLeft: "BracketLeft",
  BracketRight: "BracketRight",
  Backslash: "Backslash",
  Semicolon: "Semicolon",
  Quote: "Quote",
  Comma: "Comma",
  Period: "Period",
  Slash: "Slash",

  // Media
  AudioVolumeUp: "AudioVolumeUp",
  AudioVolumeDown: "AudioVolumeDown",
  AudioVolumeMute: "AudioVolumeMute",
  MediaPlayPause: "MediaPlayPause",
  MediaStop: "MediaStop",
  MediaTrackNext: "MediaTrackNext",
  MediaTrackPrevious: "MediaTrackPrevious",
};

export type KeyCaptureResult =
  | { kind: "cancel" }
  | { kind: "modifiersOnly"; modifiers: string[] }
  | { kind: "hotkey"; hotkey: string; tokens: string[] }
  | { kind: "unsupported"; keyName: string };

export function extractModifiers(e: KeyboardEvent): string[] {
  const mods: string[] = [];
  if (e.ctrlKey) mods.push("Ctrl");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  if (e.metaKey) mods.push("Super");
  return mods;
}

export function interpretKeyEvent(e: KeyboardEvent): KeyCaptureResult {
  const mods = extractModifiers(e);

  // Bare Escape cancels recording (Jakob's Law)
  if (e.code === "Escape" && mods.length === 0) {
    return { kind: "cancel" };
  }

  // Modifier held alone: show live preview and keep listening
  if (MODIFIER_CODES.has(e.code)) {
    return { kind: "modifiersOnly", modifiers: mods };
  }

  const mainKey = CODE_TO_HOTKEY_TOKEN[e.code];
  if (!mainKey) {
    return { kind: "unsupported", keyName: e.key || e.code || "Unknown" };
  }

  const tokens = [...mods, mainKey];
  return {
    kind: "hotkey",
    hotkey: tokens.join("+"),
    tokens,
  };
}

/** Split a stored hotkey string into readable keycap tokens (Miller's Law chunking). */
export function splitHotkeyTokens(hotkey: string): string[] {
  return hotkey
    .split("+")
    .map((t) => t.trim())
    .filter(Boolean);
}

/** Human-friendly short label for a keycap token. */
export function formatKeycapLabel(token: string): string {
  switch (token) {
    case "ArrowUp":
      return "Up";
    case "ArrowDown":
      return "Down";
    case "ArrowLeft":
      return "Left";
    case "ArrowRight":
      return "Right";
    case "Backquote":
      return "`";
    case "Backslash":
      return "\\";
    case "BracketLeft":
      return "[";
    case "BracketRight":
      return "]";
    case "Minus":
      return "-";
    case "Equal":
      return "=";
    case "Semicolon":
      return ";";
    case "Quote":
      return "'";
    case "Comma":
      return ",";
    case "Period":
      return ".";
    case "Slash":
      return "/";
    case "PrintScreen":
      return "PrtSc";
    default:
      return token;
  }
}
