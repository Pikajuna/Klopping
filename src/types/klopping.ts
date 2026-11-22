export type QualityPreset =
  | { type: "hd720" }
  | { type: "fullHd1080" }
  | { type: "qhd2k" }
  | { type: "uhd4k" }
  | { type: "native" }
  | { type: "custom"; width: number; height: number; bitrateKbps: number };

export type VideoCodec = "h264" | "hevc";

export type VideoContainer = "mp4" | "mkv" | "mov";

export type CaptureTarget =
  | { kind: "autoFullscreen"; pauseOnAltTab: boolean }
  | { kind: "monitor"; index: number; name: string }
  | { kind: "window"; hwnd: number; title: string; processName: string }
  | { kind: "gameHook"; pid: number; exeName: string };

export type AudioSourceKind = "deviceRender" | "deviceCapture" | "processLoopback";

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

export interface KloppingConfig {
  captureTarget: CaptureTarget;
  qualityPreset: QualityPreset;
  fps: number;
  codec: VideoCodec;
  container: VideoContainer;
  customBitrateKbps: number | null;
  replayDurationSecs: number;
  outputDir: string;
  clipHotkey: string;
  overlayEnabled: boolean;
  hookModeEnabled: boolean;
  audioSources: AudioSourceConfig[];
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
}

export interface BufferTelemetry {
  bufferedSecs: number;
  targetSecs: number;
  memoryBytes: number;
  videoPackets: number;
  audioPackets: number;
}

export interface PipelineStatus {
  running: boolean;
  backendName: string;
  encoderName: string;
  outputWidth: number;
  outputHeight: number;
  targetFps: number;
  measuredFps: number;
  buffer: BufferTelemetry;
  lastError: string | null;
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
}

export interface ToastMessage {
  id: string;
  tone: "success" | "error" | "info";
  text: string;
}
