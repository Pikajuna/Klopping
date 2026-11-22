use crate::d3d::D3DContext;
use crate::{CapturedFrame, VideoFrameSource};
use klopping_core::ipc::{KloppingHookHeader, KLOPPING_HOOK_MAGIC};
use klopping_core::{KloppingError, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{PCWSTR, PCSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualAllocEx, VirtualFreeEx,
    FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE,
    PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, OpenProcess, WaitForSingleObject, PROCESS_CREATE_THREAD,
    PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
};

pub struct HookCaptureReceiver {
    d3d: D3DContext,
    map_handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    last_handle: u64,
    last_frame_counter: u64,
    shared_tex: Option<ID3D11Texture2D>,
    staging_bgra: Option<ID3D11Texture2D>,
    width: u32,
    height: u32,
}

unsafe impl Send for HookCaptureReceiver {}

impl HookCaptureReceiver {
    pub fn connect(d3d: &D3DContext, pid: u32) -> Result<Self> {
        let name = KloppingHookHeader::shm_name_for_pid(pid);
        let wide: Vec<u16> = OsStr::new(&name).encode_wide().chain(Some(0)).collect();

        let map_handle = unsafe {
            OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(wide.as_ptr())).map_err(|e| {
                KloppingError::Capture(format!(
                    "Hook shared memory not found for PID {pid} (attach klopping_hook.dll first): {e}"
                ))
            })?
        };

        let view = unsafe {
            MapViewOfFile(
                map_handle,
                FILE_MAP_ALL_ACCESS,
                0,
                0,
                std::mem::size_of::<KloppingHookHeader>(),
            )
        };
        if view.Value.is_null() {
            unsafe {
                let _ = CloseHandle(map_handle);
            }
            return Err(KloppingError::Capture(
                "MapViewOfFile for hook shared memory failed".into(),
            ));
        }

        let header = unsafe { &*(view.Value as *const KloppingHookHeader) };
        if header.magic != KLOPPING_HOOK_MAGIC {
            unsafe {
                let _ = UnmapViewOfFile(view);
                let _ = CloseHandle(map_handle);
            }
            return Err(KloppingError::Capture("Invalid hook IPC magic".into()));
        }

        let width = header.width.max(1920);
        let height = header.height.max(1080);

        Ok(Self {
            d3d: d3d.clone(),
            map_handle,
            view,
            last_handle: 0,
            last_frame_counter: 0,
            shared_tex: None,
            staging_bgra: None,
            width,
            height,
        })
    }

    pub fn push_in_game_toast(&self, msg: &str) {
        if !self.view.Value.is_null() {
            let header = unsafe { &mut *(self.view.Value as *mut KloppingHookHeader) };
            header.set_toast(msg);
        }
    }
}

impl Drop for HookCaptureReceiver {
    fn drop(&mut self) {
        unsafe {
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
            }
            if !self.map_handle.is_invalid() {
                let _ = CloseHandle(self.map_handle);
            }
        }
    }
}

impl VideoFrameSource for HookCaptureReceiver {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn next_frame(&mut self, _timeout_ms: u32) -> Result<Option<CapturedFrame>> {
        let header = unsafe { &*(self.view.Value as *const KloppingHookHeader) };
        let handle_val = header.shared_handle;
        let frame_counter = header.frame_counter;
        let w = header.width;
        let h = header.height;

        if handle_val == 0 || w == 0 || h == 0 {
            return Ok(None);
        }

        if handle_val != self.last_handle || self.shared_tex.is_none() || w != self.width || h != self.height {
            let mut opened: Option<ID3D11Texture2D> = None;
            unsafe {
                self.d3d
                    .device
                    .OpenSharedResource(HANDLE(handle_val as *mut core::ffi::c_void), &mut opened)
                    .map_err(|e| {
                        KloppingError::Capture(format!("OpenSharedResource failed: {e}"))
                    })?;
            }
            self.shared_tex = opened;
            self.staging_bgra = Some(self.d3d.create_bgra_texture(w, h)?);
            self.width = w;
            self.height = h;
            self.last_handle = handle_val;
        }

        let updated = frame_counter != self.last_frame_counter;
        if let (Some(src), Some(dst)) = (&self.shared_tex, &self.staging_bgra) {
            if updated {
                unsafe {
                    self.d3d.context.CopyResource(dst, src);
                }
                self.last_frame_counter = frame_counter;
            }
            return Ok(Some(CapturedFrame {
                texture: dst.clone(),
                width: self.width,
                height: self.height,
                updated,
            }));
        }

        Ok(None)
    }

    fn backend_name(&self) -> &'static str {
        "DirectX Exclusive Fullscreen Hook"
    }
}

/// Known kernel anti-cheat processes that must never be active when injecting a hook DLL.
const ANTICHEAT_PROCESSES: &[(&str, &str)] = &[
    ("vgc.exe", "Riot Vanguard"),
    ("vgtray.exe", "Riot Vanguard"),
    ("easyanticheat.exe", "Easy Anti-Cheat"),
    ("easyanticheat_eos.exe", "Easy Anti-Cheat (EOS)"),
    ("beservice.exe", "BattlEye"),
    ("bedaisy.exe", "BattlEye"),
    ("faceitclient.exe", "FACEIT Anti-Cheat"),
    ("faceitservice.exe", "FACEIT Anti-Cheat"),
    ("eaanticheat.gameservice.exe", "EA Javelin AntiCheat"),
    ("eaanticheat.gameservicelauncher.exe", "EA Javelin AntiCheat"),
    ("xhunter1.exe", "XIGNCODE3"),
    ("gamemon.des", "nProtect GameGuard"),
    ("gamemon64.des", "nProtect GameGuard"),
];

/// Read-only process snapshot check for active kernel anti-cheats.
/// Never opens any process handles.
pub fn detect_running_anticheat() -> Option<&'static str> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found: Option<&'static str> = None;
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe_lower = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                if let Some((_, label)) = ANTICHEAT_PROCESSES
                    .iter()
                    .find(|(proc_name, _)| *proc_name == exe_lower)
                {
                    found = Some(*label);
                    break;
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

/// Opt-in injector for `klopping_hook.dll` into a user-selected legacy exclusive-fullscreen game.
pub fn inject_hook_dll(pid: u32, dll_path: &Path) -> Result<()> {
    if let Some(ac_name) = detect_running_anticheat() {
        return Err(KloppingError::Capture(format!(
            "Blocked hook injection for safety: {ac_name} is currently running. Use Auto Fullscreen or Display Capture instead (100% anti-cheat safe)."
        )));
    }
    if !dll_path.exists() {
        return Err(KloppingError::Capture(format!(
            "Hook DLL not found at {}",
            dll_path.display()
        )));
    }
    let abs = std::fs::canonicalize(dll_path)?;
    let wide: Vec<u16> = abs.as_os_str().encode_wide().chain(Some(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        let access = PROCESS_CREATE_THREAD
            | PROCESS_QUERY_INFORMATION
            | PROCESS_VM_OPERATION
            | PROCESS_VM_WRITE
            | PROCESS_VM_READ;
        let proc_handle = OpenProcess(access, false, pid).map_err(|e| {
            KloppingError::Capture(format!(
                "OpenProcess({pid}) failed (anti-cheat or elevated game may block injection): {e}"
            ))
        })?;

        let remote_mem = VirtualAllocEx(
            proc_handle,
            None,
            byte_len,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote_mem.is_null() {
            let _ = CloseHandle(proc_handle);
            return Err(KloppingError::Capture("VirtualAllocEx failed".into()));
        }

        let write_ok = WriteProcessMemory(
            proc_handle,
            remote_mem,
            wide.as_ptr() as *const core::ffi::c_void,
            byte_len,
            None,
        );
        if let Err(e) = write_ok {
            let _ = VirtualFreeEx(proc_handle, remote_mem, 0, MEM_RELEASE);
            let _ = CloseHandle(proc_handle);
            return Err(KloppingError::Capture(format!(
                "WriteProcessMemory failed: {e}"
            )));
        }

        let kernel32_name: Vec<u16> = OsStr::new("kernel32.dll")
            .encode_wide()
            .chain(Some(0))
            .collect();
        let kernel32 = GetModuleHandleW(PCWSTR(kernel32_name.as_ptr()))
            .map_err(|e| KloppingError::Capture(format!("GetModuleHandleW kernel32 failed: {e}")))?;
        let load_lib = GetProcAddress(kernel32, PCSTR(b"LoadLibraryW\0".as_ptr()));
        let Some(start_fn) = load_lib else {
            let _ = VirtualFreeEx(proc_handle, remote_mem, 0, MEM_RELEASE);
            let _ = CloseHandle(proc_handle);
            return Err(KloppingError::Capture("LoadLibraryW export not found".into()));
        };

        let thread = CreateRemoteThread(
            proc_handle,
            None,
            0,
            Some(std::mem::transmute(start_fn)),
            Some(remote_mem),
            0,
            None,
        );
        match thread {
            Ok(t) => {
                WaitForSingleObject(t, 5_000);
                let _ = CloseHandle(t);
            }
            Err(e) => {
                let _ = VirtualFreeEx(proc_handle, remote_mem, 0, MEM_RELEASE);
                let _ = CloseHandle(proc_handle);
                return Err(KloppingError::Capture(format!(
                    "CreateRemoteThread failed: {e}"
                )));
            }
        }

        let _ = VirtualFreeEx(proc_handle, remote_mem, 0, MEM_RELEASE);
        let _ = CloseHandle(proc_handle);
    }

    Ok(())
}
