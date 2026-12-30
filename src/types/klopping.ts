export type QualityPreset =
  | { type: "hd720" }
  | { type: "fullHd1080" }
  | { type: "qhd2k" }
  | { type: "uhd4k" }
  | { type: "native" }
  | { type: "custom"; width: number; height: number; bitrateKbps: number };

export type VideoCodec = "h264" | "hevc" | "av1";

/** Where the replay buffer keeps video: RAM, disk, or picked from its size. */
export type BufferStorage = "auto" | "memory" | "disk";

export type VideoContainer = "mp4" | "mkv" | "mov";

export type CaptureTarget =
  | { kind: "autoFullscreen"; pauseOnAltTab: boolean; recordOnlyInGame: boolean }
  | { kind: "monitor"; index: number; name: string }
  | { kind: "window"; hwnd: number; title: string; processName: string };

export type AudioSourceKind = "deviceRender" | "deviceCapture" | "processLoopback";

export type DeviceConnectionState = "connected" | "reconnecting" | "disconnected";

export type AutoEnableReason = "windowsDefault" | "audioActivity";

export interface AudioAutoEnabledPayload {
  source: AudioSourceConfig;
  audioSources: AudioSourceConfig[];
  reason: AutoEnableReason;
}

export interface AudioSourceConfig {
  id: string;
  kind: AudioSourceKind;
  name: string;
  processId: number | null;
  enabled: boolean;
  volume: number; // 0.0..=2.0
  muted: boolean;
}

export interface DiscoveredAudioSource {
  id: string;
  kind: AudioSourceKind;
  name: string;
  processId: number | null;
  isDefault: boolean;
}

/** How much bitrate automatic mode spends. */
export type ClipQuality = "compact" | "balanced" | "high" | "maximum";

export interface KloppingConfig {
  configVersion: number;
  captureTarget: CaptureTarget;
  qualityPreset: QualityPreset;
  fps: number;
  codec: VideoCodec;
  container: VideoContainer;
  /** Used while customBitrateKbps is null. */
  clipQuality: ClipQuality;
  customBitrateKbps: number | null;
  replayDurationSecs: number;
  outputDir: string;
  clipHotkey: string;
  overlayEnabled: boolean;
  audioSources: AudioSourceConfig[];
  /** Automatically enable output devices when set as Windows default or playing sustained audio. */
  autoEnableAudioOutputs: boolean;
  /** Empty the replay buffer after each save so clips never repeat footage. */
  clearBufferAfterSave: boolean;
  /** Arm Instant Replay automatically when Klopping starts. */
  autoStartBuffer: boolean;
  /** Start Klopping (in the tray) when signing in to Windows. */
  launchOnStartup: boolean;
  playSaveSound: boolean;
  /** Delete oldest Klopping clips past this folder size in GB; 0 = off. */
  maxStorageGb: number;
  /** Seconds between keyframes (1 or 2). */
  keyframeIntervalSecs: number;
  bufferStorage: BufferStorage;
}

/** Which codecs have a hardware encoder on this PC. */
export interface EncoderSupport {
  h264: boolean;
  hevc: boolean;
  av1: boolean;
}

export interface UpdateInfo {
  version: string;
  currentVersion: string;
  notes: string | null;
  date: string | null;
}

export interface UpdateProgress {
  downloaded: number;
  total: number | null;
}

export interface MonitorInfo {
  index: number;
  name: string;
  width: number;
  height: number;
  isPrimary: boolean;
}

export interface WindowInfo {
  hwnd: number;
  title: string;
  pid: number;
  processName: string;
  width: number;
  height: number;
}

export interface CaptureSourcesPayload {
  monitors: MonitorInfo[];
  windows: WindowInfo[];
}

export interface AudioMeterLevel {
  id: string;
  level: number;
  clipping: boolean;
  state: DeviceConnectionState;
}

export interface BufferTelemetry {
  bufferedSecs: number;
  targetSecs: number;
  memoryBytes: number;
  /** Estimated RAM once the buffer is full. */
  estimatedFullBytes: number;
  videoPackets: number;
  audioPackets: number;
  /** Video payloads are kept in temporary files on disk instead of RAM. */
  onDisk: boolean;
}

export interface PipelineStatus {
  running: boolean;
  backendName: string;
  encoderName: string;
  outputWidth: number;
  outputHeight: number;
  targetFps: number;
  measuredFps: number;
  /** Frames are being skipped: this PC cannot record at the chosen settings. */
  overloaded: boolean;
  buffer: BufferTelemetry;
  lastError: string | null;
  activeApp: string | null;
  /** Recording paused: no game focused in record-only-in-game mode. */
  idle: boolean;
}

export interface ClipMetadata {
  id: string;
  fileName: string;
  filePath: string;
  sizeBytes: number;
  createdAt: string;
  qualityLabel: string;
  format: string;
  durationHintSecs: number | null;
  gameName: string | null;
  /** Name the user gave the clip; the file keeps its own name. */
  title: string | null;
  /** Favorites are never removed by the storage limit. */
  favorite: boolean;
}

export interface AudioTrackMixSpec {
  trackIndex: number;
  volume: number; // 0.0..=2.0
  muted: boolean;
  solo: boolean;
}

export interface ClipAudioTrackAnalysis {
  index: number;
  name: string;
  sampleRate: number;
  channels: number;
  isMaster: boolean;
  /** Normalized peak amplitudes [0..1] across clip duration. */
  peaks: number[];
  /** Path to cached single-track audio-only .m4a file for synced browser playback. */
  previewPath: string | null;
}

export interface ClipAudioAnalysis {
  durationSecs: number;
  tracks: ClipAudioTrackAnalysis[];
}

export interface TrimClipOptions {
  audioMix?: AudioTrackMixSpec[];
  deleteOriginal?: boolean;
}

export interface ToastMessage {
  id: string;
  tone: "success" | "error" | "info";
  text: string;
  action?: { label: string; run: () => void };
}
