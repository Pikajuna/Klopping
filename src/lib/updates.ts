import { useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, formatBytes } from "./tauri";
import type { UpdateInfo, UpdateProgress } from "../types/klopping";

export type UpdatePhase =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "current" }
  | { kind: "available"; info: UpdateInfo }
  | { kind: "installing"; info: UpdateInfo; progress: UpdateProgress | null }
  /** `info` is set when installing failed, so that it can be tried again. */
  | { kind: "error"; message: string; info?: UpdateInfo };

interface UpdateState {
  phase: UpdatePhase;
  /** The new-version popup is showing. */
  prompt: boolean;
}

/**
 * Update state, kept outside React so the popup and Settings always agree, and download
 * progress only re-renders those two.
 */
let state: UpdateState = { phase: { kind: "idle" }, prompt: false };
/** The version the user chose to install later. Asked about again at the next launch. */
let postponed: string | null = null;
const listeners = new Set<() => void>();

function set(next: Partial<UpdateState>) {
  state = { ...state, ...next };
  for (const l of listeners) l();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useUpdates(): UpdateState {
  return useSyncExternalStore(subscribe, () => state);
}

/** Follow the backend's own checks. Returns a function that stops listening. */
export function watchUpdates(): () => void {
  const unlisteners = [
    listen<UpdateInfo>("klopping://update-available", (ev) => {
      if (state.phase.kind === "installing") return;
      set({
        phase: { kind: "available", info: ev.payload },
        prompt: ev.payload.version !== postponed,
      });
    }),
    listen<UpdateProgress>("klopping://update-progress", (ev) => {
      if (state.phase.kind !== "installing") return;
      set({ phase: { ...state.phase, progress: ev.payload } });
    }),
  ];
  return () => {
    for (const u of unlisteners) void u.then((f) => f());
  };
}

export async function checkForUpdate() {
  set({ phase: { kind: "checking" } });
  try {
    const info = await api.checkForUpdate();
    set({ phase: info ? { kind: "available", info } : { kind: "current" } });
  } catch (err) {
    set({ phase: { kind: "error", message: String(err) } });
  }
}

export async function installUpdate(info: UpdateInfo) {
  set({ phase: { kind: "installing", info, progress: null } });
  try {
    // Klopping restarts into the new version when this succeeds.
    await api.installUpdate();
  } catch (err) {
    set({ phase: { kind: "error", message: String(err), info } });
  }
}

/** Close the popup. Settings still offers the update. */
export function postponeUpdate(info: UpdateInfo) {
  postponed = info.version;
  set({ prompt: false, phase: { kind: "available", info } });
}

export function describeProgress(p: UpdateProgress | null): string {
  if (!p) return "Starting download…";
  return `Downloading ${formatBytes(p.downloaded)}${p.total ? ` of ${formatBytes(p.total)}` : ""}…`;
}
