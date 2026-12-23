//! What the user added to their clips: display titles and favorites. Kept in one small JSON
//! file next to the config, keyed by clip file name, so clip files are never renamed and
//! their name tags (game, date, quality) stay readable.

use crate::clip::ClipMetadata;
use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MAX_TITLE_CHARS: usize = 80;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ClipLibrary {
    pub favorites: BTreeSet<String>,
    pub titles: BTreeMap<String, String>,
}

pub fn library_file_path() -> PathBuf {
    crate::config::config_file_path().with_file_name("library.json")
}

/// Trim, drop control characters and cap the length. `None` when nothing is left.
fn clean_title(raw: &str) -> Option<String> {
    let title: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    let title = title.trim().to_string();
    (!title.is_empty()).then_some(title)
}

impl ClipLibrary {
    /// Read the library. An unreadable file is set aside (`.bad`) instead of being overwritten.
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice(&raw).unwrap_or_else(|_| {
            let _ = std::fs::rename(path, path.with_extension("json.bad"));
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn set_favorite(&mut self, file_name: &str, favorite: bool) {
        if favorite {
            self.favorites.insert(file_name.to_string());
        } else {
            self.favorites.remove(file_name);
        }
    }

    /// Set a clip's display title; blank text removes it. Returns the stored title.
    pub fn set_title(&mut self, file_name: &str, raw: &str) -> Option<String> {
        let title = clean_title(raw);
        match &title {
            Some(t) => {
                self.titles.insert(file_name.to_string(), t.clone());
            }
            None => {
                self.titles.remove(file_name);
            }
        }
        title
    }

    pub fn apply(&self, clip: &mut ClipMetadata) {
        clip.favorite = self.favorites.contains(&clip.file_name);
        clip.title = self.titles.get(&clip.file_name).cloned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_cleaned_and_blank_removes() {
        let mut lib = ClipLibrary::default();
        assert_eq!(lib.set_title("a.mp4", "  Ace\n clutch "), Some("Ace clutch".into()));
        assert_eq!(lib.set_title("a.mp4", &"x".repeat(200)).unwrap().len(), MAX_TITLE_CHARS);
        assert_eq!(lib.set_title("a.mp4", "   "), None);
        assert!(lib.titles.is_empty());
    }

    #[test]
    fn round_trips_and_sets_corrupt_file_aside() {
        let dir = std::env::temp_dir().join(format!("klopping-library-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.json");
        let mut lib = ClipLibrary::default();
        lib.set_favorite("a.mp4", true);
        lib.set_title("b.mp4", "Nice");
        lib.save(&path).unwrap();
        assert_eq!(ClipLibrary::load(&path), lib);

        std::fs::write(&path, b"not json").unwrap();
        assert_eq!(ClipLibrary::load(&path), ClipLibrary::default());
        assert!(dir.join("library.json.bad").exists());
        std::fs::remove_dir_all(dir).ok();
    }
}
