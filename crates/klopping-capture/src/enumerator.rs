use klopping_core::{KloppingError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::core::PWSTR;
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub index: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub pid: u32,
    pub process_name: String,
    pub width: u32,
    pub height: u32,
}

pub fn list_monitors() -> Result<Vec<MonitorInfo>> {
    let mut monitors = Vec::new();
    unsafe {
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            if let Ok(adapter) = factory.EnumAdapters1(0) {
                let mut idx = 0u32;
                while let Ok(output) = adapter.EnumOutputs(idx) {
                    if let Ok(desc) = output.GetDesc() {
                        let w = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left)
                            .max(1) as u32;
                        let h = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top)
                            .max(1) as u32;
                        let is_primary =
                            desc.DesktopCoordinates.left == 0 && desc.DesktopCoordinates.top == 0;
                        let raw_name = String::from_utf16_lossy(
                            &desc
                                .DeviceName
                                .iter()
                                .copied()
                                .take_while(|&c| c != 0)
                                .collect::<Vec<u16>>(),
                        );
                        let label = if is_primary {
                            format!("Primary Display ({w}×{h})")
                        } else {
                            format!("Display {} · {raw_name} ({w}×{h})", idx + 1)
                        };
                        monitors.push(MonitorInfo {
                            index: idx,
                            name: label,
                            width: w,
                            height: h,
                            is_primary,
                        });
                    }
                    idx += 1;
                }
            }
        }
    }
    if monitors.is_empty() {
        monitors.push(MonitorInfo {
            index: 0,
            name: "Primary Display".to_string(),
            width: 1920,
            height: 1080,
            is_primary: true,
        });
    }
    Ok(monitors)
}

pub fn hmonitor_by_index(target_index: u32) -> Result<HMONITOR> {
    let mut list: Vec<HMONITOR> = Vec::new();
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let vec = &mut *(data.0 as *mut Vec<HMONITOR>);
        vec.push(hmon);
        BOOL(1)
    }
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(cb),
            LPARAM(&mut list as *mut Vec<HMONITOR> as isize),
        );
    }
    if let Some(&m) = list.get(target_index as usize).or_else(|| list.first()) {
        Ok(m)
    } else {
        Err(KloppingError::Capture("No display monitors found".into()))
    }
}

pub fn monitor_rect_by_index(target_index: u32) -> RECT {
    if let Ok(hmon) = hmonitor_by_index(target_index) {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        unsafe {
            if GetMonitorInfoW(hmon, &mut info.monitorInfo).as_bool() {
                return info.monitorInfo.rcMonitor;
            }
        }
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    }
}

pub fn list_windows() -> Result<Vec<WindowInfo>> {
    let mut windows = Vec::new();
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam.0 as *mut Vec<WindowInfo>);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return BOOL(1);
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return BOOL(1);
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize]).trim().to_string();
        if title.is_empty() || title == "Klopping" || title == "Program Manager" {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return BOOL(1);
        }
        let w = (rect.right - rect.left).max(0) as u32;
        let h = (rect.bottom - rect.top).max(0) as u32;
        if w < 200 || h < 120 {
            return BOOL(1);
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process_name = resolve_process_name(pid).unwrap_or_else(|| "Application".to_string());

        out.push(WindowInfo {
            hwnd: hwnd.0 as isize,
            title,
            pid,
            process_name,
            width: w,
            height: h,
        });
        BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(
            Some(enum_cb),
            LPARAM(&mut windows as *mut Vec<WindowInfo> as isize),
        );
    }
    Ok(windows)
}

/// Where the apps seen so far are installed, by process name, so their icons can be read.
static SEEN_APPS: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);

/// Executables of the apps `resolve_process_name` has seen since Klopping started.
pub fn seen_app_paths() -> Vec<PathBuf> {
    let seen = SEEN_APPS.lock().unwrap_or_else(|e| e.into_inner());
    seen.iter().flat_map(|apps| apps.values().cloned()).collect()
}

pub fn resolve_process_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 512];
        let mut len = buf.len() as u32;
        let res = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        if res.is_ok() && len > 0 {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            let name = Path::new(&full)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&full)
                .to_string();
            SEEN_APPS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_with(HashMap::new)
                .insert(name.clone(), PathBuf::from(full));
            return Some(name);
        }
    }
    None
}
