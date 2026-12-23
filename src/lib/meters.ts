import { useEffect, useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "./tauri";
import type { AudioMeterLevel, DeviceConnectionState } from "../types/klopping";

/**
 * Live audio levels (25 per second), kept outside React state so only the meter bars and
 * connection badges that show them update.
 */
let meters: Record<string, AudioMeterLevel> = {};
const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function getMeter(id: string): AudioMeterLevel | undefined {
  return meters[id];
}

export function subscribeMeters(listener: () => void) {
  return subscribe(listener);
}

/** Ask the backend for live levels while the calling component is mounted. */
export function useMeterFeed() {
  useEffect(() => {
    void api.setMetersActive(true);
    const unlisten = listen<AudioMeterLevel[]>("klopping://audio-meters", (ev) => {
      const next: Record<string, AudioMeterLevel> = {};
      for (const m of ev.payload) next[m.id] = m;
      meters = next;
      for (const l of listeners) l();
    });
    return () => {
      void api.setMetersActive(false);
      void unlisten.then((f) => f());
      meters = {};
    };
  }, []);
}

/** Connection state per device. The value only changes when a device's state does. */
export function useMeterStates(): Record<string, DeviceConnectionState> {
  const key = useSyncExternalStore(subscribe, () =>
    JSON.stringify(Object.values(meters).map((m) => [m.id, m.state])),
  );
  return Object.fromEntries(JSON.parse(key) as Array<[string, DeviceConnectionState]>);
}
