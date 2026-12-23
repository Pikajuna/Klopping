use crate::config::{QualityPreset, VideoContainer};
use crate::{KloppingError, Result};
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const CLIP_FILE_PREFIX: &str = "Klopping_";
pub const CLIP_EXTENSIONS: [&str; 3] = ["mp4", "mkv", "mov"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipMetadata {
    pub id: String,
    pub file_name: String,
    pub file_path: String,
    pub size_bytes: u64,
    pub created_at: DateTime<Utc>,
    pub quality_label: String,
    pub format: String,
    pub duration_hint_secs: Option<u32>,
    /// Game / app the clip was recorded from, when known.
    #[serde(default)]
    pub game_name: Option<String>,
    /// Name the user gave the clip in the library.
    #[serde(default)]
    pub title: Option<String>,
    /// Favorites are never removed by the storage limit.
    #[serde(default)]
    pub favorite: bool,
}

/// Turn a process name like `"VALORANT-Win64-Shipping.exe"` into a short, filesystem-safe
/// tag (`"VALORANT-Win64-Shipping"`). Returns `None` when nothing usable remains.
pub fn sanitize_app_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stem = trimmed
        .strip_suffix(".exe")
        .or_else(|| trimmed.strip_suffix(".EXE"))
        .unwrap_or(trimmed);
    let mut out = String::with_capacity(stem.len());
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            out.push(ch);
        } else if (ch == ' ' || ch == '.' || ch == '_') && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub fn generate_clip_filename(
    preset: &QualityPreset,
    fps: u32,
    duration_secs: u32,
    container: VideoContainer,
    app_name: Option<&str>,
) -> String {
    let now = Local::now();
    let app_part = app_name
        .and_then(sanitize_app_tag)
        .map(|a| format!("{a}_"))
        .unwrap_or_default();
    format!(
        "{CLIP_FILE_PREFIX}{app_part}{}_{}_{}fps_{}s.{}",
        now.format("%Y-%m-%d_%H-%M-%S-%3f"),
        preset.short_label(),
        fps,
        duration_secs,
        container.extension()
    )
}

/// Return `dir/file_name`, or `dir/<stem>_2.<ext>`, `_3`, … if that name is already taken,
/// so two clips can never overwrite each other.
pub fn unique_clip_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = file_name
        .rsplit_once('.')
        .map(|(s, e)| (s.to_string(), format!(".{e}")))
        .unwrap_or_else(|| (file_name.to_string(), String::new()));
    (2..10_000)
        .map(|n| dir.join(format!("{stem}_{n}{ext}")))
        .find(|p| !p.exists())
        .unwrap_or(candidate)
}

fn has_clip_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| CLIP_EXTENSIONS.iter().any(|c| e.eq_ignore_ascii_case(c)))
        .unwrap_or(false)
}

/// Security gate for any command that touches a clip file on behalf of the UI.
///
/// Accepts a path only when it resolves (after following `..` and symlinks) to an existing
/// video file with a clip extension directly inside the configured clips folder. Everything
/// else — executables, files elsewhere on disk, traversal tricks — is rejected.
pub fn validate_clip_path(clips_dir: &Path, requested: &Path) -> Result<PathBuf> {
    let reject = |why: &str| KloppingError::Config(format!("Refusing clip path: {why}"));
    let dir = std::fs::canonicalize(clips_dir).map_err(|_| reject("clips folder not found"))?;
    let file = std::fs::canonicalize(requested).map_err(|_| reject("file not found"))?;
    if !file.is_file() {
        return Err(reject("not a file"));
    }
    if file.parent() != Some(dir.as_path()) {
        return Err(reject("file is outside the clips folder"));
    }
    if !has_clip_extension(&file) {
        return Err(reject("not a .mp4/.mkv/.mov video"));
    }
    Ok(strip_verbatim_prefix(&file))
}

/// `canonicalize` returns verbatim paths (`\\?\C:\...`, `\\?\UNC\server\...`), which Media
/// Foundation rejects. Turn them back into ordinary Win32 paths.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if rest.as_bytes().get(1) == Some(&b':') {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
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
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        let format = match ext.as_deref() {
            Some("mp4") => "MP4",
            Some("mkv") => "MKV",
            Some("mov") => "MOV",
            _ => continue,
        };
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
        let tags = parse_filename_tags(&file_name);
        clips.push(ClipMetadata {
            id: file_name.clone(),
            file_name,
            file_path: path.to_string_lossy().to_string(),
            size_bytes: meta.len(),
            created_at,
            quality_label: tags.quality,
            format: format.to_string(),
            duration_hint_secs: tags.duration_secs,
            game_name: tags.game,
            title: None,
            favorite: false,
        });
    }
    clips.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(clips)
}

/// Delete the oldest Klopping-made clips in `dir` until the Klopping clips there total at
/// most `max_bytes`. Only files named `Klopping_*.{mp4,mkv,mov}` are ever considered, and
/// `keep` (the clip that was just saved) and clips whose file name is in `favorites` are never
/// deleted, though they still count toward the total. Returns the deleted paths.
pub fn enforce_storage_limit(
    dir: &Path,
    max_bytes: u64,
    keep: Option<&Path>,
    favorites: &BTreeSet<String>,
) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_str()?;
            if !name.starts_with(CLIP_FILE_PREFIX) || !has_clip_extension(&path) {
                return None;
            }
            let meta = e.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            Some((path, meta.len(), modified))
        })
        .collect();

    let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
    if total <= max_bytes {
        return Vec::new();
    }
    files.sort_by_key(|(_, _, modified)| *modified);

    let mut deleted = Vec::new();
    for (path, len, _) in files {
        if total <= max_bytes {
            break;
        }
        let favorite = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| favorites.contains(n));
        if favorite || keep.is_some_and(|k| k == path) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
            deleted.push(path);
        }
    }
    deleted
}

struct FilenameTags {
    quality: String,
    duration_secs: Option<u32>,
    game: Option<String>,
}

fn is_date_part(part: &str) -> bool {
    let b = part.as_bytes();
    b.len() == 10 && b[4] == b'-' && b[7] == b'-' && part.chars().filter(|c| c.is_ascii_digit()).count() == 8
}

fn parse_filename_tags(name: &str) -> FilenameTags {
    let stem = name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(name);
    let mut quality = "HD".to_string();
    let mut dur = None;
    let parts: Vec<&str> = stem.split('_').collect();

    // Klopping_<Game>_<YYYY-MM-DD>_... : the game tag sits between the prefix and the date.
    let game = if parts.first() == Some(&"Klopping") {
        parts
            .iter()
            .position(|p| is_date_part(p))
            .filter(|&i| i >= 2)
            .map(|i| parts[1..i].join("_"))
    } else {
        None
    };

    for part in &parts {
        if matches!(*part, "720p" | "1080p" | "2K" | "4K" | "Native" | "Custom") {
            quality = part.to_string();
        } else if let Some(sec_str) = part.strip_suffix('s') {
            if let Ok(v) = sec_str.parse::<u32>() {
                dur = Some(v);
            }
        }
    }
    FilenameTags {
        quality,
        duration_secs: dur,
        game,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "klopping-clip-test-{tag}-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn filename_generation_and_tag_parsing() {
        let name = generate_clip_filename(&QualityPreset::Uhd4k, 120, 45, VideoContainer::Mkv, None);
        assert!(name.starts_with("Klopping_"));
        assert!(name.ends_with("_4K_120fps_45s.mkv"));
        let tags = parse_filename_tags(&name);
        assert_eq!(tags.quality, "4K");
        assert_eq!(tags.duration_secs, Some(45));
        assert_eq!(tags.game, None);
    }

    #[test]
    fn filename_includes_sanitized_game_name() {
        let name = generate_clip_filename(
            &QualityPreset::Qhd2k,
            60,
            30,
            VideoContainer::Mp4,
            Some("Counter Strike 2.exe"),
        );
        assert!(name.starts_with("Klopping_Counter-Strike-2_"), "{name}");
        let tags = parse_filename_tags(&name);
        assert_eq!(tags.game.as_deref(), Some("Counter-Strike-2"));
        assert_eq!(tags.duration_secs, Some(30));
    }

    #[test]
    fn sanitize_rejects_empty_and_strips_junk() {
        assert_eq!(sanitize_app_tag("  "), None);
        assert_eq!(sanitize_app_tag("../..\\evil"), Some("evil".into()));
        assert_eq!(sanitize_app_tag("game.EXE"), Some("game".into()));
    }

    #[test]
    fn unique_path_never_overwrites() {
        let dir = temp_dir("unique");
        let first = unique_clip_path(&dir, "a.mp4");
        std::fs::write(&first, b"x").unwrap();
        let second = unique_clip_path(&dir, "a.mp4");
        assert_eq!(second.file_name().unwrap(), "a_2.mp4");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn strips_verbatim_prefixes() {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Videos\a.mp4")),
            PathBuf::from(r"C:\Videos\a.mp4")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\nas\clips\a.mp4")),
            PathBuf::from(r"\\nas\clips\a.mp4")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"C:\plain.mp4")),
            PathBuf::from(r"C:\plain.mp4")
        );
    }

    #[test]
    fn validate_clip_path_rejects_outside_and_non_video() {
        let dir = temp_dir("validate");
        let ok = dir.join("Klopping_x.mp4");
        std::fs::write(&ok, b"x").unwrap();
        let exe = dir.join("evil.exe");
        std::fs::write(&exe, b"x").unwrap();
        let outside_dir = temp_dir("outside");
        let outside = outside_dir.join("clip.mp4");
        std::fs::write(&outside, b"x").unwrap();

        assert!(validate_clip_path(&dir, &ok).is_ok());
        assert!(validate_clip_path(&dir, &exe).is_err());
        assert!(validate_clip_path(&dir, &outside).is_err());
        let traversal = dir.join("..").join(outside_dir.file_name().unwrap()).join("clip.mp4");
        assert!(validate_clip_path(&dir, &traversal).is_err());

        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(outside_dir).ok();
    }

    #[test]
    fn storage_limit_deletes_oldest_klopping_clips_only() {
        let dir = temp_dir("storage");
        let mk = |name: &str, age_secs: u64| {
            let p = dir.join(name);
            std::fs::write(&p, vec![0u8; 1000]).unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(t).unwrap();
            p
        };
        let oldest = mk("Klopping_a.mp4", 300);
        let middle = mk("Klopping_b.mp4", 200);
        let newest = mk("Klopping_c.mp4", 100);
        let foreign = mk("holiday.mp4", 999);

        let favorites = BTreeSet::from(["Klopping_a.mp4".to_string()]);
        let deleted = enforce_storage_limit(&dir, 2000, Some(&newest), &favorites);
        assert_eq!(deleted, vec![middle.clone()], "favorites are skipped");
        assert!(oldest.exists());

        let middle = mk("Klopping_b.mp4", 200);
        let deleted = enforce_storage_limit(&dir, 2000, Some(&newest), &BTreeSet::new());
        assert_eq!(deleted, vec![oldest.clone()]);
        assert!(!oldest.exists());
        assert!(middle.exists());
        assert!(newest.exists());
        assert!(foreign.exists(), "non-Klopping files are never touched");

        std::fs::remove_dir_all(dir).ok();
    }
}
