use crate::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum QualityPreset {
    Hd720,
    FullHd1080,
    Qhd2k,
    Uhd4k,
    Native,
    Custom {
        width: u32,
        height: u32,
        #[serde(rename = "bitrateKbps")]
        bitrate_kbps: u32,
    },
}

impl QualityPreset {
    /// Resolve target (width, height) given the capture source native dimensions.
    /// Ensures even dimensions required by H.264/HEVC NV12 encoders.
    pub fn resolve_dimensions(&self, native_w: u32, native_h: u32) -> (u32, u32) {
        let (w, h) = match self {
            QualityPreset::Hd720 => (1280, 720),
            QualityPreset::FullHd1080 => (1920, 1080),
            QualityPreset::Qhd2k => (2560, 1440),
            QualityPreset::Uhd4k => (3840, 2160),
            QualityPreset::Native => (native_w.max(320), native_h.max(240)),
            QualityPreset::Custom { width, height, .. } => {
                ((*width).clamp(320, 7680), (*height).clamp(240, 4320))
            }
        };
        ((w & !1).max(320), (h & !1).max(240))
    }

    /// Recommended bitrate in kbps scaled smoothly by framerate for crisp, artifact-free clips.
    pub fn recommended_bitrate_kbps(&self, fps: u32, native_w: u32, native_h: u32) -> u32 {
        let base_60 = match self {
            QualityPreset::Hd720 => 10_000,
            QualityPreset::FullHd1080 => 20_000,
            QualityPreset::Qhd2k => 36_000,
            QualityPreset::Uhd4k => 60_000,
            QualityPreset::Native => {
                let pixels = (native_w as u64) * (native_h as u64);
                if pixels >= 3840 * 2160 {
                    60_000
                } else if pixels >= 2560 * 1440 {
                    36_000
                } else if pixels >= 1920 * 1080 {
                    20_000
                } else {
                    12_000
                }
            }
            QualityPreset::Custom { bitrate_kbps, .. } => return (*bitrate_kbps).clamp(2_000, MAX_BITRATE_KBPS),
        };
        let fps_factor = match fps {
            0..=35 => 0.72,
            36..=65 => 1.0,
            66..=125 => 1.45,
            126..=155 => 1.65,
            _ => 1.9,
        };
        ((base_60 as f64) * fps_factor).round() as u32
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            QualityPreset::Hd720 => "720p",
            QualityPreset::FullHd1080 => "1080p",
            QualityPreset::Qhd2k => "2K",
            QualityPreset::Uhd4k => "4K",
            QualityPreset::Native => "Native",
            QualityPreset::Custom { .. } => "Custom",
        }
    }
}

/// Highest video bitrate Klopping records with, automatic or typed in.
pub const MAX_BITRATE_KBPS: u32 = 150_000;

/// How much bitrate automatic mode spends. Measured on Minecraft footage, this decides
/// picture quality far more than the encoder's own speed presets do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ClipQuality {
    Compact,
    #[default]
    Balanced,
    High,
    Maximum,
}

impl ClipQuality {
    /// Bitrate relative to the resolution's recommended bitrate.
    pub fn bitrate_factor(&self) -> f64 {
        match self {
            ClipQuality::Compact => 0.6,
            ClipQuality::Balanced => 1.0,
            ClipQuality::High => 1.6,
            ClipQuality::Maximum => 2.4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VideoCodec {
    H264,
    Hevc,
    /// AV1 needs a hardware encoder (NVIDIA RTX 40+, AMD RX 7000+, Intel Arc).
    Av1,
}

impl VideoCodec {
    /// Bitrate relative to H.264 for the same visual quality. AV1 needs noticeably less,
    /// which also shrinks the replay buffer and saved clips.
    pub fn bitrate_factor(&self) -> f64 {
        match self {
            VideoCodec::H264 | VideoCodec::Hevc => 1.0,
            VideoCodec::Av1 => 0.7,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264",
            VideoCodec::Hevc => "HEVC",
            VideoCodec::Av1 => "AV1",
        }
    }
}

/// Where the replay buffer keeps encoded video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum BufferStorage {
    /// RAM for small buffers, temporary files on disk once the buffer would exceed
    /// [`AUTO_DISK_BUFFER_BYTES`].
    #[default]
    Auto,
    Memory,
    Disk,
}

/// Buffers estimated above this size go to disk in [`BufferStorage::Auto`] mode.
pub const AUTO_DISK_BUFFER_BYTES: u64 = 2 * 1024 * 1024 * 1024;

impl BufferStorage {
    pub fn use_disk(&self, estimated_buffer_bytes: u64) -> bool {
        match self {
            BufferStorage::Auto => estimated_buffer_bytes > AUTO_DISK_BUFFER_BYTES,
            BufferStorage::Memory => false,
            BufferStorage::Disk => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum VideoContainer {
    #[default]
    Mp4,
    Mkv,
    Mov,
}

impl VideoContainer {
    pub fn extension(&self) -> &'static str {
        match self {
            VideoContainer::Mp4 => "mp4",
            VideoContainer::Mkv => "mkv",
            VideoContainer::Mov => "mov",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            VideoContainer::Mp4 => "MP4",
            VideoContainer::Mkv => "MKV",
            VideoContainer::Mov => "MOV",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CaptureTarget {
    AutoFullscreen {
        #[serde(rename = "pauseOnAltTab", default)]
        pause_on_alt_tab: bool,
        /// Stop capturing and encoding entirely while no fullscreen game is focused. The
        /// buffer keeps the game footage, and recording continues seamlessly when the game
        /// is back in front.
        #[serde(rename = "recordOnlyInGame", default)]
        record_only_in_game: bool,
    },
    Monitor {
        index: u32,
        name: String,
    },
    Window {
        hwnd: isize,
        title: String,
        #[serde(rename = "processName")]
        process_name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioSourceKind {
    DeviceRender,
    DeviceCapture,
    ProcessLoopback,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSourceConfig {
    pub id: String,
    pub kind: AudioSourceKind,
    pub name: String,
    pub process_id: Option<u32>,
    pub enabled: bool,
    /// Linear gain in range 0.0..=2.0 (0% to 200%)
    pub volume: f32,
    pub muted: bool,
}

impl AudioSourceConfig {
    pub fn clamped_volume(&self) -> f32 {
        if self.volume.is_nan() {
            1.0
        } else {
            self.volume.clamp(0.0, 2.0)
        }
    }
}

/// Bump when the on-disk config format changes and add a step to `migrate_config_json`.
pub const CURRENT_CONFIG_VERSION: u32 = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KloppingConfig {
    #[serde(default)]
    pub config_version: u32,
    pub capture_target: CaptureTarget,
    pub quality_preset: QualityPreset,
    pub fps: u32,
    pub codec: VideoCodec,
    #[serde(default)]
    pub container: VideoContainer,
    /// Bitrate level used while `custom_bitrate_kbps` is unset.
    #[serde(default)]
    pub clip_quality: ClipQuality,
    pub custom_bitrate_kbps: Option<u32>,
    pub replay_duration_secs: u32,
    pub output_dir: PathBuf,
    pub clip_hotkey: String,
    pub overlay_enabled: bool,
    pub audio_sources: Vec<AudioSourceConfig>,
    /// Automatically enable output (desktop/headphone) devices when they become Windows'
    /// default output or play sustained audio.
    #[serde(default = "default_true")]
    pub auto_enable_audio_outputs: bool,
    /// When true, saving a clip empties the replay buffer so the next clip never repeats
    /// footage. When false, back-to-back saves may overlap.
    #[serde(default = "default_true")]
    pub clear_buffer_after_save: bool,
    /// Arm the replay buffer automatically when Klopping starts.
    #[serde(default = "default_true")]
    pub auto_start_buffer: bool,
    /// Launch Klopping (minimized to tray) when the user signs in to Windows.
    #[serde(default = "default_true")]
    pub launch_on_startup: bool,
    /// Play a short confirmation sound when a clip is saved.
    #[serde(default = "default_true")]
    pub play_save_sound: bool,
    /// Auto-delete the oldest Klopping clips once the clips folder exceeds this many GB.
    /// `0` disables automatic cleanup.
    #[serde(default)]
    pub max_storage_gb: u32,
    /// Seconds between keyframes (1 or 2). Longer intervals save some bitrate, but clips
    /// and trims start on coarser boundaries.
    #[serde(default = "default_keyframe_interval")]
    pub keyframe_interval_secs: u32,
    /// Keep the replay buffer in RAM, on disk, or decide from its size.
    #[serde(default)]
    pub buffer_storage: BufferStorage,
}

fn default_keyframe_interval() -> u32 {
    1
}

fn default_true() -> bool {
    true
}

impl Default for KloppingConfig {
    fn default() -> Self {
        Self {
            config_version: CURRENT_CONFIG_VERSION,
            capture_target: CaptureTarget::Monitor {
                index: 0,
                name: "Primary Display".to_string(),
            },
            quality_preset: QualityPreset::Qhd2k,
            fps: 60,
            codec: VideoCodec::H264,
            container: VideoContainer::Mp4,
            clip_quality: ClipQuality::Balanced,
            custom_bitrate_kbps: None,
            replay_duration_secs: 30,
            output_dir: default_output_dir(),
            clip_hotkey: "Alt+F10".to_string(),
            overlay_enabled: true,
            audio_sources: Vec::new(),
            auto_enable_audio_outputs: true,
            clear_buffer_after_save: true,
            auto_start_buffer: true,
            launch_on_startup: true,
            play_save_sound: true,
            max_storage_gb: 0,
            keyframe_interval_secs: 1,
            buffer_storage: BufferStorage::Auto,
        }
    }
}

pub const MIN_FPS: u32 = 15;
pub const MAX_FPS: u32 = 240;
pub const MIN_REPLAY_DURATION_SECS: u32 = 5;
pub const MAX_REPLAY_DURATION_SECS: u32 = 1800;

impl KloppingConfig {
    /// Video bitrate for a capture source of this size: the typed-in bitrate if there is
    /// one, otherwise the recommended one scaled by codec and clip quality.
    pub fn video_bitrate_kbps(&self, native_w: u32, native_h: u32) -> u32 {
        if let Some(kbps) = self.custom_bitrate_kbps {
            return kbps;
        }
        let base = self.quality_preset.recommended_bitrate_kbps(self.fps, native_w, native_h);
        // A custom resolution carries its own bitrate, so the quality level does not apply.
        let quality = match self.quality_preset {
            QualityPreset::Custom { .. } => 1.0,
            _ => self.clip_quality.bitrate_factor(),
        };
        let kbps = (base as f64 * self.codec.bitrate_factor() * quality).round() as u32;
        kbps.min(MAX_BITRATE_KBPS)
    }

    /// Postel's Law normalization: forgive noisy/out-of-range user inputs before persisting.
    pub fn normalize(&mut self) {
        self.config_version = CURRENT_CONFIG_VERSION;
        self.max_storage_gb = self.max_storage_gb.min(MAX_STORAGE_LIMIT_GB);
        self.keyframe_interval_secs = self.keyframe_interval_secs.clamp(1, 2);
        self.fps = self.fps.clamp(MIN_FPS, MAX_FPS);
        self.replay_duration_secs = self
            .replay_duration_secs
            .clamp(MIN_REPLAY_DURATION_SECS, MAX_REPLAY_DURATION_SECS);
        if let Some(br) = self.custom_bitrate_kbps {
            self.custom_bitrate_kbps = Some(br.clamp(2_000, MAX_BITRATE_KBPS));
        }
        let trimmed_hotkey = self.clip_hotkey.trim();
        if trimmed_hotkey.is_empty() {
            self.clip_hotkey = "Alt+F10".to_string();
        } else {
            self.clip_hotkey = trimmed_hotkey.to_string();
        }
        let trimmed_dir = self.output_dir.to_string_lossy().trim().to_string();
        if trimmed_dir.is_empty() {
            self.output_dir = default_output_dir();
        } else {
            self.output_dir = PathBuf::from(trimmed_dir);
        }
        for src in &mut self.audio_sources {
            src.volume = src.clamped_volume();
        }
    }

    pub fn load_or_default() -> Self {
        Self::load_with_report().0
    }

    /// Load the config from disk. Returns a user-facing warning when the existing file
    /// could not be read; the broken file is preserved as a timestamped `.bak` so the next
    /// save never silently destroys the user's settings.
    pub fn load_with_report() -> (Self, Option<String>) {
        let path = config_file_path();
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => {
                return (
                    Self::default(),
                    Some(format!("Could not read settings ({e}); using defaults.")),
                )
            }
        };
        match parse_config_bytes(&bytes) {
            Ok(cfg) => (cfg, None),
            Err(err) => {
                let backup = path.with_extension(format!(
                    "json.bak-{}",
                    chrono::Local::now().format("%Y%m%d-%H%M%S")
                ));
                let note = if std::fs::copy(&path, &backup).is_ok() {
                    format!(
                        "Settings file was unreadable ({err}). Backed it up to {} and loaded defaults.",
                        backup.display()
                    )
                } else {
                    format!("Settings file was unreadable ({err}); loaded defaults.")
                };
                (Self::default(), Some(note))
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = config_file_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut normalized = self.clone();
        normalized.normalize();
        let tmp_path = path.with_extension("json.tmp");
        let json = serde_json::to_vec_pretty(&normalized)?;
        std::fs::write(&tmp_path, json)?;
        std::fs::rename(tmp_path, path)?;
        Ok(())
    }

    pub fn ensure_output_dir(&self) -> Result<&Path> {
        std::fs::create_dir_all(&self.output_dir)?;
        Ok(&self.output_dir)
    }
}

pub const MAX_STORAGE_LIMIT_GB: u32 = 10_000;

/// Parse config JSON, migrating older on-disk formats first.
pub fn parse_config_bytes(bytes: &[u8]) -> std::result::Result<KloppingConfig, serde_json::Error> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes)?;
    migrate_config_json(&mut value);
    let mut cfg: KloppingConfig = serde_json::from_value(value)?;
    cfg.normalize();
    Ok(cfg)
}

/// Upgrade an older config JSON document in place to `CURRENT_CONFIG_VERSION`.
pub fn migrate_config_json(value: &mut serde_json::Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    let version = obj
        .get("configVersion")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    if version < 2 {
        // v2 removed the injected-DLL "game hook" capture mode.
        obj.remove("hookModeEnabled");
        let is_hook_target = obj
            .get("captureTarget")
            .and_then(|t| t.get("kind"))
            .and_then(|k| k.as_str())
            == Some("gameHook");
        if is_hook_target {
            obj.insert(
                "captureTarget".into(),
                serde_json::json!({
                    "kind": "autoFullscreen",
                    "pauseOnAltTab": false,
                    "recordOnlyInGame": false
                }),
            );
        }
    }

    // v3 added AV1, keyframe interval, buffer storage and record-only-in-game; all of them
    // have serde defaults, so older files need no rewriting.

    obj.insert(
        "configVersion".into(),
        serde_json::Value::from(CURRENT_CONFIG_VERSION),
    );
}

pub fn default_output_dir() -> PathBuf {
    dirs::video_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Klopping")
}

pub fn config_file_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Klopping")
        .join("config.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_even_dimensions_for_all_presets() {
        assert_eq!(QualityPreset::Hd720.resolve_dimensions(2560, 1440), (1280, 720));
        assert_eq!(QualityPreset::FullHd1080.resolve_dimensions(2560, 1440), (1920, 1080));
        assert_eq!(QualityPreset::Qhd2k.resolve_dimensions(3840, 2160), (2560, 1440));
        assert_eq!(QualityPreset::Uhd4k.resolve_dimensions(1920, 1080), (3840, 2160));
        assert_eq!(QualityPreset::Native.resolve_dimensions(1921, 1081), (1920, 1080));
        assert_eq!(
            QualityPreset::Custom {
                width: 1601,
                height: 901,
                bitrate_kbps: 20_000
            }
            .resolve_dimensions(1920, 1080),
            (1600, 900)
        );
    }

    #[test]
    fn normalizes_out_of_range_config_values() {
        let mut cfg = KloppingConfig {
            fps: 118,
            replay_duration_secs: 9999,
            clip_hotkey: "   ".to_string(),
            audio_sources: vec![AudioSourceConfig {
                id: "dev-1".into(),
                kind: AudioSourceKind::DeviceRender,
                name: "Headset".into(),
                process_id: None,
                enabled: true,
                volume: 3.5,
                muted: false,
            }],
            ..Default::default()
        };
        cfg.normalize();
        assert_eq!(cfg.fps, 118);
        assert_eq!(cfg.replay_duration_secs, MAX_REPLAY_DURATION_SECS);
        assert_eq!(cfg.clip_hotkey, "Alt+F10");
        assert_eq!(cfg.audio_sources[0].volume, 2.0);
    }

    #[test]
    fn clamps_custom_fps_to_supported_range() {
        let mut low = KloppingConfig { fps: 5, ..Default::default() };
        low.normalize();
        assert_eq!(low.fps, MIN_FPS);

        let mut custom = KloppingConfig { fps: 90, ..Default::default() };
        custom.normalize();
        assert_eq!(custom.fps, 90);

        let mut high = KloppingConfig { fps: 500, ..Default::default() };
        high.normalize();
        assert_eq!(high.fps, MAX_FPS);
    }

    #[test]
    fn defaults_enable_startup_and_auto_replay() {
        let cfg = KloppingConfig::default();
        assert!(cfg.auto_start_buffer);
        assert!(cfg.launch_on_startup);
    }

    #[test]
    fn migrates_v1_game_hook_config_to_auto_fullscreen() {
        let v1 = serde_json::json!({
            "captureTarget": { "kind": "gameHook", "pid": 1234, "exeName": "game.exe" },
            "qualityPreset": { "type": "qhd2k" },
            "fps": 60,
            "codec": "h264",
            "customBitrateKbps": null,
            "replayDurationSecs": 45,
            "outputDir": "C:/Clips",
            "clipHotkey": "Alt+F10",
            "overlayEnabled": true,
            "hookModeEnabled": true,
            "audioSources": []
        });
        let cfg = parse_config_bytes(&serde_json::to_vec(&v1).unwrap()).expect("v1 parses");
        assert_eq!(
            cfg.capture_target,
            CaptureTarget::AutoFullscreen {
                pause_on_alt_tab: false,
                record_only_in_game: false,
            }
        );
        assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(cfg.replay_duration_secs, 45);
        assert!(cfg.clear_buffer_after_save);
        assert!(cfg.auto_enable_audio_outputs);
        assert!(cfg.auto_start_buffer);
        assert!(cfg.launch_on_startup);
        assert_eq!(cfg.max_storage_gb, 0);
        assert_eq!(cfg.keyframe_interval_secs, 1);
        assert_eq!(cfg.buffer_storage, BufferStorage::Auto);
    }

    #[test]
    fn buffer_storage_picks_disk_for_large_buffers_in_auto_mode() {
        assert!(!BufferStorage::Auto.use_disk(500 * 1024 * 1024));
        assert!(BufferStorage::Auto.use_disk(AUTO_DISK_BUFFER_BYTES + 1));
        assert!(BufferStorage::Disk.use_disk(1));
        assert!(!BufferStorage::Memory.use_disk(u64::MAX));
    }

    #[test]
    fn av1_codec_parses_and_keyframe_interval_is_clamped() {
        let mut cfg: KloppingConfig = serde_json::from_value(serde_json::json!({
            "captureTarget": { "kind": "autoFullscreen", "pauseOnAltTab": false },
            "qualityPreset": { "type": "fullHd1080" },
            "fps": 60,
            "codec": "av1",
            "customBitrateKbps": null,
            "replayDurationSecs": 30,
            "outputDir": "C:/Clips",
            "clipHotkey": "Alt+F10",
            "overlayEnabled": true,
            "audioSources": [],
            "keyframeIntervalSecs": 9
        }))
        .unwrap();
        cfg.normalize();
        assert_eq!(cfg.codec, VideoCodec::Av1);
        assert_eq!(cfg.keyframe_interval_secs, 2);
        assert!(matches!(
            cfg.capture_target,
            CaptureTarget::AutoFullscreen { record_only_in_game: false, .. }
        ));
    }

    #[test]
    fn config_roundtrips_through_json() {
        let mut cfg = KloppingConfig {
            max_storage_gb: 50,
            clear_buffer_after_save: false,
            ..Default::default()
        };
        cfg.normalize();
        let bytes = serde_json::to_vec(&cfg).unwrap();
        let back = parse_config_bytes(&bytes).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn clip_quality_scales_automatic_bitrate_only() {
        let kbps = |quality, preset: QualityPreset, fps, custom| {
            KloppingConfig {
                clip_quality: quality,
                quality_preset: preset,
                fps,
                custom_bitrate_kbps: custom,
                ..Default::default()
            }
            .video_bitrate_kbps(1920, 1080)
        };
        let hd = || QualityPreset::FullHd1080;
        assert_eq!(kbps(ClipQuality::Compact, hd(), 144, None), 19_800);
        assert_eq!(kbps(ClipQuality::Balanced, hd(), 144, None), 33_000);
        assert_eq!(kbps(ClipQuality::High, hd(), 144, None), 52_800);
        assert_eq!(kbps(ClipQuality::Maximum, hd(), 144, None), 79_200);
        // Capped, and a typed-in bitrate or custom resolution wins over the level.
        assert_eq!(kbps(ClipQuality::Maximum, QualityPreset::Uhd4k, 144, None), MAX_BITRATE_KBPS);
        assert_eq!(kbps(ClipQuality::Maximum, hd(), 144, Some(25_000)), 25_000);
        let custom = QualityPreset::Custom { width: 1600, height: 900, bitrate_kbps: 18_000 };
        assert_eq!(kbps(ClipQuality::Maximum, custom, 144, None), 18_000);
    }

    #[test]
    fn config_without_clip_quality_keeps_its_bitrate() {
        let mut json = serde_json::to_value(KloppingConfig::default()).unwrap();
        assert_eq!(json["clipQuality"], "balanced");
        json.as_object_mut().unwrap().remove("clipQuality");
        let cfg = parse_config_bytes(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(cfg, KloppingConfig::default());
    }

    #[test]
    fn garbage_config_is_an_error_not_a_panic() {
        assert!(parse_config_bytes(b"{ not json").is_err());
        assert!(parse_config_bytes(br#"{"fps": "sixty"}"#).is_err());
    }
}
