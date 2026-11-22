import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AudioSourceConfig,
  CaptureSourcesPayload,
  ClipMetadata,
  DiscoveredAudioSource,
  KloppingConfig,
  PipelineStatus,
} from "../types/klopping";

export const api = {
  getConfig: () => invoke<KloppingConfig>("get_config"),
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
  deleteClip: (filePath: string) => invoke<void>("delete_clip", { filePath }),
  openOutputFolder: () => invoke<void>("open_output_folder"),
  revealClipInExplorer: (filePath: string) =>
    invoke<void>("reveal_clip_in_explorer", { filePath }),
  openClipExternal: (filePath: string) => invoke<void>("open_clip_external", { filePath }),
  prepareClipForPlayback: (filePath: string) =>
    invoke<boolean>("prepare_clip_for_playback", { filePath }),
  attachGameHook: (pid: number) => invoke<string>("attach_game_hook", { pid }),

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
