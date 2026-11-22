use crate::config::QualityPreset;
use crate::Result;
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipMetadata {
    pub id: String,
    pub file_name: String,
    pub file_path: String,
    pub size_bytes: u64,
    pub created_at: DateTime<Utc>,
    pub quality_label: String,
    pub duration_hint_secs: Option<u32>,
}

pub fn generate_clip_filename(preset: &QualityPreset, fps: u32, duration_secs: u32) -> String {
    let now = Local::now();
    format!(
        "Klopping_{}_{}_{}fps_{}s.mp4",
        now.format("%Y-%m-%d_%H-%M-%S"),
        preset.short_label(),
        fps,
        duration_secs
    )
}

pub fn scan_clips(dir: &Path) -> Result<Vec<ClipMetadata>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut clips = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path: PathBuf = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_mp4 = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("mp4"))
            .unwrap_or(false);
        if !is_mp4 {
            continue;
        }
        let meta = entry.metadata()?;
        let created_at = meta
            .modified()
            .or_else(|_| meta.created())
            .map(DateTime::<Utc>::from)
            .unwrap_or_else(|_| Utc::now());
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("clip.mp4")
            .to_string();
        let (quality_label, duration_hint_secs) = parse_filename_tags(&file_name);
        clips.push(ClipMetadata {
            id: file_name.clone(),
            file_name,
            file_path: path.to_string_lossy().to_string(),
            size_bytes: meta.len(),
            created_at,
            quality_label,
            duration_hint_secs,
        });
    }
    clips.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(clips)
}

fn parse_filename_tags(name: &str) -> (String, Option<u32>) {
    let stem = name.strip_suffix(".mp4").unwrap_or(name);
    let mut quality = "HD".to_string();
    let mut dur = None;
    for part in stem.split('_') {
        if matches!(part, "720p" | "1080p" | "2K" | "4K" | "Native" | "Custom") {
            quality = part.to_string();
        } else if let Some(sec_str) = part.strip_suffix('s') {
            if let Ok(v) = sec_str.parse::<u32>() {
                dur = Some(v);
            }
        }
    }
    (quality, dur)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_generation_and_tag_parsing() {
        let name = generate_clip_filename(&QualityPreset::Uhd4k, 120, 45);
        assert!(name.starts_with("Klopping_"));
        assert!(name.ends_with("_4K_120fps_45s.mp4"));
        let (q, d) = parse_filename_tags(&name);
        assert_eq!(q, "4K");
        assert_eq!(d, Some(45));
    }
}
