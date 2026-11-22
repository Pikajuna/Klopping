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
            QualityPreset::Custom { bitrate_kbps, .. } => return (*bitrate_kbps).clamp(2_000, 150_000),
        };
        let fps_factor = match fps {
            0..=35 => 0.72,
            36..=65 => 1.0,
            66..=125 => 1.45,
            _ => 1.65,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VideoCodec {
    H264,
    Hevc,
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
    GameHook {
        pid: u32,
        #[serde(rename = "exeName")]
        exe_name: String,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KloppingConfig {
    pub capture_target: CaptureTarget,
    pub quality_preset: QualityPreset,
    pub fps: u32,
    pub codec: VideoCodec,
    #[serde(default)]
    pub container: VideoContainer,
    pub custom_bitrate_kbps: Option<u32>,
    pub replay_duration_secs: u32,
    pub output_dir: PathBuf,
    pub clip_hotkey: String,
    pub overlay_enabled: bool,
    pub hook_mode_enabled: bool,
    pub audio_sources: Vec<AudioSourceConfig>,
}

impl Default for KloppingConfig {
    fn default() -> Self {
        Self {
            capture_target: CaptureTarget::Monitor {
                index: 0,
                name: "Primary Display".to_string(),
            },
            quality_preset: QualityPreset::Qhd2k,
            fps: 60,
            codec: VideoCodec::H264,
            container: VideoContainer::Mp4,
            custom_bitrate_kbps: None,
            replay_duration_secs: 30,
            output_dir: default_output_dir(),
            clip_hotkey: "Alt+F10".to_string(),
            overlay_enabled: true,
            hook_mode_enabled: false,
            audio_sources: Vec::new(),
        }
    }
}

pub const MIN_REPLAY_DURATION_SECS: u32 = 5;
pub const MAX_REPLAY_DURATION_SECS: u32 = 1800;

impl KloppingConfig {
    /// Postel's Law normalization: forgive noisy/out-of-range user inputs before persisting.
    pub fn normalize(&mut self) {
        self.fps = match self.fps {
            0..=45 => 30,
            46..=90 => 60,
            91..=132 => 120,
            _ => 144,
        };
        self.replay_duration_secs = self
            .replay_duration_secs
            .clamp(MIN_REPLAY_DURATION_SECS, MAX_REPLAY_DURATION_SECS);
        if let Some(br) = self.custom_bitrate_kbps {
            self.custom_bitrate_kbps = Some(br.clamp(2_000, 150_000));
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
        let path = config_file_path();
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(mut cfg) = serde_json::from_slice::<KloppingConfig>(&bytes) {
                cfg.normalize();
                return cfg;
            }
        }
        Self::default()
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
        assert_eq!(cfg.fps, 120);
        assert_eq!(cfg.replay_duration_secs, MAX_REPLAY_DURATION_SECS);
        assert_eq!(cfg.clip_hotkey, "Alt+F10");
        assert_eq!(cfg.audio_sources[0].volume, 2.0);
    }
}
