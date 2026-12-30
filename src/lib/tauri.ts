import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AudioSourceConfig,
  AudioTrackMixSpec,
  CaptureSourcesPayload,
  ClipAudioAnalysis,
  ClipMetadata,
  DiscoveredAudioSource,
  EncoderSupport,
  KloppingConfig,
  PipelineStatus,
  UpdateInfo,
} from "../types/klopping";

export const api = {
  getConfig: () => invoke<KloppingConfig>("get_config"),
  takeStartupWarning: () => invoke<string | null>("take_startup_warning"),
  estimateBufferMemory: (config: KloppingConfig) =>
    invoke<number>("estimate_buffer_memory", { config }),
  updateConfig: (newConfig: KloppingConfig) =>
    invoke<KloppingConfig>("update_config", { newConfig }),
  setHotkeyCaptureMode: (capturing: boolean) =>
    invoke<void>("set_hotkey_capture_mode", { capturing }),
  listCaptureSources: () => invoke<CaptureSourcesPayload>("list_capture_sources"),
  listAudioSources: () => invoke<DiscoveredAudioSource[]>("list_audio_sources"),
  setAudioSourceGain: (id: string, volume: number) =>
    invoke<void>("set_audio_source_gain", { id, volume }),
  setAudioSourceMuted: (id: string, muted: boolean) =>
    invoke<void>("set_audio_source_muted", { id, muted }),
  setAudioSourceEnabled: (source: AudioSourceConfig) =>
    invoke<AudioSourceConfig[]>("set_audio_source_enabled", { source }),
  startReplayBuffer: () => invoke<PipelineStatus>("start_replay_buffer"),
  stopReplayBuffer: () => invoke<PipelineStatus>("stop_replay_buffer"),
  getPipelineStatus: () => invoke<PipelineStatus>("get_pipeline_status"),
  saveClip: () => invoke<ClipMetadata>("save_clip"),
  listClips: () => invoke<ClipMetadata[]>("list_clips"),
  /** Real clip lengths by clip id; slower than `listClips`, so it runs after it. */
  probeClipDurations: () => invoke<Record<string, number>>("probe_clip_durations"),
  /** Moves the file to the Recycle Bin. */
  deleteClip: (filePath: string) => invoke<void>("delete_clip", { filePath }),
  setClipFavorite: (filePath: string, favorite: boolean) =>
    invoke<void>("set_clip_favorite", { filePath, favorite }),
  setClipTitle: (filePath: string, title: string) =>
    invoke<string | null>("set_clip_title", { filePath, title }),
  setMetersActive: (active: boolean) => invoke<void>("set_meters_active", { active }),
  exportClipForSharing: (filePath: string, startSecs: number, endSecs: number, maxMb: number) =>
    invoke<ClipMetadata>("export_clip_for_sharing", { filePath, startSecs, endSecs, maxMb }),
  openOutputFolder: () => invoke<void>("open_output_folder"),
  revealClipInExplorer: (filePath: string) =>
    invoke<void>("reveal_clip_in_explorer", { filePath }),
  openClipExternal: (filePath: string) => invoke<void>("open_clip_external", { filePath }),
  prepareClipForPlayback: (filePath: string) =>
    invoke<boolean>("prepare_clip_for_playback", { filePath }),
  analyzeClipAudio: (filePath: string) =>
    invoke<ClipAudioAnalysis>("analyze_clip_audio", { filePath }),
  trimClip: (
    filePath: string,
    startSecs: number,
    endSecs: number,
    audioMix?: AudioTrackMixSpec[],
  ) =>
    invoke<ClipMetadata>("trim_clip", {
      filePath,
      startSecs,
      endSecs,
      audioMix: audioMix ?? null,
    }),
  getEncoderSupport: () => invoke<EncoderSupport>("get_encoder_support"),
  /** Cached JPEG thumbnail path, or null when the clip cannot be decoded on this PC. */
  getClipThumbnail: (filePath: string) =>
    invoke<string | null>("get_clip_thumbnail", { filePath }),
  /** Icon paths by `gameName`. Games whose program cannot be found are left out. */
  getAppIcons: (games: string[]) =>
    invoke<Record<string, string>>("get_app_icons", { games }),
  checkForUpdate: () => invoke<UpdateInfo | null>("check_for_update"),
  installUpdate: () => invoke<void>("install_update"),

  async pickOutputDirectory(defaultPath?: string): Promise<string | null> {
    const selected = await open({
      directory: true,
      multiple: false,
      defaultPath,
      title: "Choose Klopping Clips Folder",
    });
    return typeof selected === "string" ? selected : null;
  },

  clipMediaUrl(filePath: string): string {
    return convertFileSrc(filePath);
  },
};

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}

/** Postel's Law search normalizer */
export function normalizeSearch(raw: string): string {
  return raw.trim().replace(/\s+/g, " ").toLowerCase();
}

export const MIN_FPS = 15;
export const MAX_FPS = 240;

/**
 * Postel's Law framerate parser: accepts "90", "90fps", "90 fps", "165 Hz", " 75 ".
 * Returns clamped integer fps [15, 240] or null if unparseable or non-positive.
 */
export function parseCustomFps(raw: string): number | null {
  const clean = raw.trim().toLowerCase();
  if (!clean) return null;

  const match = clean.match(/^(\d+(?:\.\d+)?)\s*(?:fps|hz)?$/);
  if (!match) return null;

  const value = Math.round(Number(match[1]));
  if (!Number.isFinite(value) || value <= 0) return null;

  return Math.min(MAX_FPS, Math.max(MIN_FPS, value));
}

export const MIN_REPLAY_SECS = 5;
export const MAX_REPLAY_SECS = 1800;

/** Compact human-readable clip duration: 30 -> "30s", 600 -> "10m", 90 -> "1m30s" */
export function formatDurationCompact(totalSecs: number): string {
  const secs = Math.max(0, Math.round(totalSecs));
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return s === 0 ? `${m}m` : `${m}m${s}s`;
}

/**
 * Postel's Law duration parser: accepts "45", "45s", "10m", "1.5m", "2:30", "1m 30s".
 * Returns clamped integer seconds [5, 1800] or null if unparseable.
 */
export function parseDurationSecs(raw: string): number | null {
  const clean = raw.trim().toLowerCase();
  if (!clean) return null;

  // mm:ss format (e.g. "2:30", "10:00")
  const colonMatch = clean.match(/^(\d+)\s*:\s*(\d{1,2})$/);
  if (colonMatch) {
    const mins = Number(colonMatch[1]);
    const secs = Number(colonMatch[2]);
    if (secs >= 60) return null;
    return Math.min(MAX_REPLAY_SECS, Math.max(MIN_REPLAY_SECS, Math.round(mins * 60 + secs)));
  }

  // Combined "Xm Ys" (e.g. "2m 30s", "1min 15sec")
  const comboMatch = clean.match(/^(\d+(?:\.\d+)?)\s*(?:m|min|mins|minute|minutes)\s*(\d+(?:\.\d+)?)\s*(?:s|sec|secs|second|seconds)?$/);
  if (comboMatch) {
    const total = Number(comboMatch[1]) * 60 + Number(comboMatch[2]);
    if (!Number.isFinite(total)) return null;
    return Math.min(MAX_REPLAY_SECS, Math.max(MIN_REPLAY_SECS, Math.round(total)));
  }

  // Single unit: minutes ("10m", "1.5 min")
  const minMatch = clean.match(/^(\d+(?:\.\d+)?)\s*(?:m|min|mins|minute|minutes)$/);
  if (minMatch) {
    const total = Number(minMatch[1]) * 60;
    if (!Number.isFinite(total)) return null;
    return Math.min(MAX_REPLAY_SECS, Math.max(MIN_REPLAY_SECS, Math.round(total)));
  }

  // Single unit: seconds or bare number ("45", "45s", "120 sec")
  const secMatch = clean.match(/^(\d+(?:\.\d+)?)\s*(?:s|sec|secs|second|seconds)?$/);
  if (secMatch) {
    const total = Number(secMatch[1]);
    if (!Number.isFinite(total)) return null;
    return Math.min(MAX_REPLAY_SECS, Math.max(MIN_REPLAY_SECS, Math.round(total)));
  }

  return null;
}
