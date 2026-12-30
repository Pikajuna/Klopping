//! Icons of the games and apps clips were recorded from. A clip only knows the app's process
//! name, so the program is looked up among the apps seen while recording and in what Windows
//! remembers about programs that have been run. Icons are kept as PNG files, so they stay
//! available after a game is uninstalled.

use klopping_core::clip::sanitize_app_tag;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ,
};

const ICON_SIZE: u16 = 64;
/// Games Windows has detected (Game Bar), one subkey each.
const GAMES_KEY: PCWSTR = w!("System\\GameConfigStore\\Children");
/// Display names of programs that have been run; the value names hold their paths.
const PROGRAMS_KEY: PCWSTR =
    w!("Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache");
const PROGRAM_VALUE_SUFFIX: &str = ".FriendlyAppName";
/// Longest registry value name, plus the terminating NUL.
const MAX_NAME: usize = 16_384;

struct Key(HKEY);

impl Key {
    fn open(path: PCWSTR) -> Option<Self> {
        let mut key = HKEY::default();
        let opened = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path, 0, KEY_READ, &mut key) };
        (opened == ERROR_SUCCESS).then_some(Self(key))
    }

    /// Names of the subkeys, or of the values when `values` is set.
    fn names(&self, values: bool) -> Vec<Vec<u16>> {
        let mut buf = vec![0u16; MAX_NAME];
        let mut names = Vec::new();
        for index in 0.. {
            let mut len = buf.len() as u32;
            let name = PWSTR(buf.as_mut_ptr());
            let result = unsafe {
                if values {
                    RegEnumValueW(self.0, index, name, &mut len, None, None, None, None)
                } else {
                    RegEnumKeyExW(self.0, index, name, &mut len, None, PWSTR::null(), None, None)
                }
            };
            if result != ERROR_SUCCESS {
                break;
            }
            // Keep the NUL, so that a name can be passed straight back to Windows.
            names.push(buf[..=len as usize].to_vec());
        }
        names
    }

    fn string(&self, subkey: &[u16], value: PCWSTR) -> Option<String> {
        let mut buf = vec![0u16; 1024];
        let mut bytes = (buf.len() * 2) as u32;
        let result = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR(subkey.as_ptr()),
                value,
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        (result == ERROR_SUCCESS).then(|| text(&buf))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// The text before the first NUL.
fn text(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Programs that may belong to a clip, best guess first.
fn known_programs() -> Vec<PathBuf> {
    let mut programs = klopping_capture::enumerator::seen_app_paths();
    if let Some(games) = Key::open(GAMES_KEY) {
        let paths = games.names(false);
        programs.extend(
            paths
                .iter()
                .filter_map(|game| games.string(game, w!("MatchedExeFullPath")))
                .map(PathBuf::from),
        );
    }
    if let Some(run) = Key::open(PROGRAMS_KEY) {
        programs.extend(
            run.names(true)
                .iter()
                .filter_map(|name| text(name).strip_suffix(PROGRAM_VALUE_SUFFIX).map(PathBuf::from)),
        );
    }
    programs
}

fn is_program_for(program: &Path, game: &str) -> bool {
    program
        .file_stem()
        .and_then(|stem| sanitize_app_tag(stem.to_str()?))
        .is_some_and(|tag| tag.eq_ignore_ascii_case(game))
}

/// Saved icon for each of `games` (names as found in clips) that has one, creating the missing
/// ones in `dir`.
pub fn icons_for(dir: &Path, games: &[String]) -> HashMap<String, PathBuf> {
    let mut icons = HashMap::new();
    let mut programs: Option<Vec<PathBuf>> = None;
    for game in games {
        // Names come from file names; only one Klopping could have written is safe in a path.
        if sanitize_app_tag(game).as_deref() != Some(game) {
            continue;
        }
        let icon = dir.join(format!("{game}.png"));
        let ready = icon.exists()
            || programs
                .get_or_insert_with(known_programs)
                .iter()
                .filter(|program| is_program_for(program, game) && program.is_file())
                .any(|program| {
                    klopping_encoder::thumbnail::save_app_icon(program, &icon, ICON_SIZE)
                        .inspect_err(|e| tracing::debug!("No icon for {game}: {e}"))
                        .is_ok()
                });
        if ready {
            icons.insert(game.clone(), icon);
        }
    }
    icons
}
