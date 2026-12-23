//! Small Windows integrations: free disk space, the clip-saved sound and
//! "launch on startup".

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::UI::Shell::{
    SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW,
};

/// Command-line flag passed by the startup entry so Klopping starts hidden in the tray.
pub const MINIMIZED_FLAG: &str = "--minimized";
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Klopping");

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Bytes available to the current user on the volume that holds `path`.
pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    let p = wide(path.as_os_str());
    let mut free = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(p.as_ptr()), Some(&mut free), None, None) }
        .ok()
        .map(|_| free)
}

/// Move a file to the Recycle Bin. On drives without one, Windows asks before deleting it for
/// good (`FOF_WANTNUKEWARNING`).
pub fn move_to_recycle_bin(path: &Path) -> Result<(), String> {
    // `pFrom` is a list: each path ends with NUL and the list ends with a second NUL.
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING;
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: flags.0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        return Err(format!("Windows could not move the file to the Recycle Bin (code {code})."));
    }
    // `SHFILEOPSTRUCTW` is packed on 32-bit targets, so copy the field out before using it.
    let aborted = op.fAnyOperationsAborted;
    if aborted.as_bool() || path.exists() {
        return Err("The clip was not deleted.".into());
    }
    Ok(())
}

pub fn format_bytes(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{:.0} MB", b / MB)
    }
}

/// A short two-note "blip" rendered once as an in-memory WAV.
fn save_sound_wav() -> &'static [u8] {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    WAV.get_or_init(|| {
        const RATE: u32 = 44_100;
        let notes = [(880.0f32, 0.06f32), (1320.0, 0.09)];
        let mut pcm: Vec<i16> = Vec::new();
        for (freq, secs) in notes {
            let n = (RATE as f32 * secs) as usize;
            for i in 0..n {
                let t = i as f32 / RATE as f32;
                // Short attack/release envelope so the tone never clicks.
                let env = (i as f32 / 200.0).min(1.0) * ((n - i) as f32 / 600.0).min(1.0);
                let s = (t * freq * std::f32::consts::TAU).sin() * env * 0.25;
                pcm.push((s * i16::MAX as f32) as i16);
            }
        }
        let data_len = (pcm.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_len as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&RATE.to_le_bytes());
        wav.extend_from_slice(&(RATE * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for s in pcm {
            wav.extend_from_slice(&s.to_le_bytes());
        }
        wav
    })
}

/// Play the clip-saved confirmation sound without blocking.
pub fn play_save_sound() {
    let wav = save_sound_wav();
    unsafe {
        // SND_MEMORY: pszSound points at the WAV image (static, so valid for async playback).
        let _ = PlaySoundW(
            PCWSTR(wav.as_ptr() as *const u16),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

/// Add or remove the per-user "Run at sign-in" entry for Klopping.
pub fn set_launch_on_startup(enabled: bool) -> Result<(), String> {
    unsafe {
        let mut key = HKEY::default();
        let open = RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_SET_VALUE, &mut key);
        if open != ERROR_SUCCESS {
            return Err(format!("Could not open the Windows startup registry key ({open:?})."));
        }
        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Could not locate Klopping.exe: {e}"))?;
            let command = format!("\"{}\" {MINIMIZED_FLAG}", exe.display());
            let data = wide(OsStr::new(&command));
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            RegSetValueExW(key, RUN_VALUE, 0, REG_SZ, Some(bytes))
        } else {
            match RegDeleteValueW(key, RUN_VALUE) {
                e if e == ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                e => e,
            }
        };
        let _ = RegCloseKey(key);
        if result == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("Could not update the Windows startup entry ({result:?})."))
        }
    }
}

pub fn launched_minimized() -> bool {
    std::env::args().any(|a| a == MINIMIZED_FLAG)
}
