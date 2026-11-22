use crate::d3d::D3DContext;
use crate::desktop_dup::DesktopDuplicationSource;
use crate::enumerator::{list_monitors, resolve_process_name};
use crate::wgc::WgcCaptureSource;
use crate::{CapturedFrame, VideoFrameSource};
use klopping_core::Result;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
};

pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(250);
const FULLSCREEN_TOLERANCE_PX: i32 = 8;

pub(crate) struct DetectedFullscreen {
    pub hwnd: isize,
    pub hmonitor: HMONITOR,
    pub monitor_index: u32,
    pub process_name: String,
}

/// Anti-cheat-safe automatic fullscreen game capture with seamless desktop fallback.
///
/// Watches the foreground window and automatically binds Windows Graphics Capture (WGC)
/// to whichever fullscreen game is active. When you alt-tab or exit back to the desktop,
/// it automatically switches back to capturing the desktop (unless `pause_on_alt_tab` is enabled).
/// Zero DLL injection and zero process memory access.
pub struct AutoFullscreenSource {
    d3d: D3DContext,
    pause_on_alt_tab: bool,
    active_hwnd: Option<isize>,
    active_name: String,
    active_game_source: Option<Box<dyn VideoFrameSource>>,
    desktop_source: Option<Box<dyn VideoFrameSource>>,
    desktop_monitor_index: u32,
    is_game_focused: bool,
    last_poll: Instant,
    width: u32,
    height: u32,
}

unsafe impl Send for AutoFullscreenSource {}

impl AutoFullscreenSource {
    pub fn new(d3d: &D3DContext, pause_on_alt_tab: bool) -> Result<Self> {
        let (primary_idx, init_w, init_h) = list_monitors()
            .ok()
            .and_then(|m| {
                m.iter()
                    .find(|mon| mon.is_primary)
                    .or_else(|| m.first())
                    .map(|mon| (mon.index, mon.width, mon.height))
            })
            .unwrap_or((0, 1920, 1080));

        let mut this = Self {
            d3d: d3d.clone(),
            pause_on_alt_tab,
            active_hwnd: None,
            active_name: String::new(),
            active_game_source: None,
            desktop_source: None,
            desktop_monitor_index: primary_idx,
            is_game_focused: false,
            last_poll: Instant::now() - POLL_INTERVAL,
            width: init_w.max(320),
            height: init_h.max(240),
        };

        this.poll_foreground();
        Ok(this)
    }

    fn ensure_desktop_source(&mut self) -> Option<&mut Box<dyn VideoFrameSource>> {
        if self.desktop_source.is_none() {
            // Prefer DXGI Desktop Duplication so Windows never displays the yellow WGC capture border.
            let src: Option<Box<dyn VideoFrameSource>> =
                match DesktopDuplicationSource::new_raw(&self.d3d, self.desktop_monitor_index) {
                    Ok(dxgi) => Some(Box::new(dxgi)),
                    Err(_) => WgcCaptureSource::for_monitor(&self.d3d, self.desktop_monitor_index)
                        .ok()
                        .map(|wgc| Box::new(wgc) as Box<dyn VideoFrameSource>),
                };
            if let Some(s) = src {
                let (w, h) = s.dimensions();
                self.width = w.max(1);
                self.height = h.max(1);
                self.desktop_source = Some(s);
            }
        }
        self.desktop_source.as_mut()
    }

    fn poll_foreground(&mut self) {
        self.last_poll = Instant::now();

        // Drop tracked game source if its window was closed.
        if let Some(hwnd_val) = self.active_hwnd {
            let still_valid = unsafe {
                IsWindow(HWND(hwnd_val as *mut core::ffi::c_void)).as_bool()
            };
            if !still_valid {
                tracing::info!(
                    "AutoFullscreen: tracked window '{}' closed; switching back to desktop",
                    self.active_name
                );
                self.active_hwnd = None;
                self.active_game_source = None;
                self.active_name.clear();
                self.is_game_focused = false;
            }
        }

        if let Some(detected) = detect_foreground_fullscreen() {
            self.is_game_focused = true;
            self.desktop_monitor_index = detected.monitor_index;
            if self.active_hwnd != Some(detected.hwnd) {
                tracing::info!(
                    "AutoFullscreen: attaching safe capture to '{}' (HWND {:#x}, monitor {})",
                    detected.process_name,
                    detected.hwnd,
                    detected.monitor_index
                );
                match self.create_safe_game_source(&detected) {
                    Ok(src) => {
                        let (w, h) = src.dimensions();
                        self.width = w.max(1);
                        self.height = h.max(1);
                        self.active_hwnd = Some(detected.hwnd);
                        self.active_name = detected.process_name;
                        self.active_game_source = Some(src);
                    }
                    Err(e) => {
                        tracing::warn!(
                            "AutoFullscreen: failed attaching to '{}': {e}",
                            detected.process_name
                        );
                    }
                }
            }
        } else {
            if self.is_game_focused {
                tracing::info!(
                    "AutoFullscreen: '{}' unfocused; switching to {}",
                    self.active_name,
                    if self.pause_on_alt_tab {
                        "paused (hold last frame)"
                    } else {
                        "desktop capture"
                    }
                );
                // Release the unfocused game's WGC session and recreate desktop source cleanly
                // so the desktop renders immediately on the next frame.
                self.active_hwnd = None;
                self.active_game_source = None;
                self.desktop_source = None;
            }
            self.is_game_focused = false;
        }
    }

    fn create_safe_game_source(
        &self,
        detected: &DetectedFullscreen,
    ) -> Result<Box<dyn VideoFrameSource>> {
        // Prefer DXGI Desktop Duplication on the game's monitor: anti-cheat safe, HDR tone-mapped,
        // and avoids the Windows Graphics Capture yellow privacy border on unpackaged Win32 apps.
        match DesktopDuplicationSource::new_raw(&self.d3d, detected.monitor_index) {
            Ok(dxgi) => Ok(Box::new(dxgi)),
            Err(dxgi_err) => {
                tracing::warn!(
                    "AutoFullscreen: DXGI duplication failed for monitor {} ({dxgi_err}); falling back to WGC for '{}'",
                    detected.monitor_index,
                    detected.process_name
                );
                match WgcCaptureSource::for_window(&self.d3d, detected.hwnd) {
                    Ok(wgc) => Ok(Box::new(wgc)),
                    Err(_) => {
                        let wgc_mon =
                            WgcCaptureSource::for_monitor(&self.d3d, detected.monitor_index)?;
                        Ok(Box::new(wgc_mon))
                    }
                }
            }
        }
    }
}

impl VideoFrameSource for AutoFullscreenSource {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>> {
        if self.last_poll.elapsed() >= POLL_INTERVAL {
            self.poll_foreground();
        }

        if self.is_game_focused {
            if let Some(src) = &mut self.active_game_source {
                match src.next_frame(timeout_ms) {
                    Ok(Some(frame)) => {
                        self.width = frame.width;
                        self.height = frame.height;
                        return Ok(Some(frame));
                    }
                    Ok(None) => return Ok(None),
                    Err(e) => {
                        tracing::warn!("AutoFullscreen game capture error ({e}); resetting target");
                        self.active_hwnd = None;
                        self.active_game_source = None;
                        return Ok(None);
                    }
                }
            }
        }

        // Not focused on a fullscreen game: either pause (hold last game frame) or capture desktop.
        if self.pause_on_alt_tab {
            return Ok(None);
        }

        if let Some(desktop) = self.ensure_desktop_source() {
            match desktop.next_frame(timeout_ms) {
                Ok(Some(frame)) => {
                    self.width = frame.width;
                    self.height = frame.height;
                    Ok(Some(frame))
                }
                Ok(None) => Ok(None),
                Err(e) => {
                    tracing::warn!("AutoFullscreen desktop fallback error ({e}); reinitializing");
                    self.desktop_source = None;
                    Ok(None)
                }
            }
        } else {
            Ok(None)
        }
    }

    fn backend_name(&self) -> &'static str {
        "Auto Fullscreen + Desktop (Anti-Cheat Safe)"
    }
}

pub(crate) fn detect_foreground_fullscreen() -> Option<DetectedFullscreen> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        if hwnd == GetDesktopWindow() || hwnd == GetShellWindow() {
            return None;
        }
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }

        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return None;
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return None;
        }

        // Exclude Windows desktop/shell host classes
        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        if class_len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if matches!(
                class_name.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
            ) {
                return None;
            }
        }

        let mut win_rect = RECT::default();
        if GetWindowRect(hwnd, &mut win_rect).is_err() {
            return None;
        }

        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.0.is_null() {
            return None;
        }
        let mut mon_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mon_info).as_bool() {
            return None;
        }
        let mon = mon_info.rcMonitor;

        let covers_monitor = win_rect.left <= mon.left + FULLSCREEN_TOLERANCE_PX
            && win_rect.top <= mon.top + FULLSCREEN_TOLERANCE_PX
            && win_rect.right >= mon.right - FULLSCREEN_TOLERANCE_PX
            && win_rect.bottom >= mon.bottom - FULLSCREEN_TOLERANCE_PX;

        if !covers_monitor {
            return None;
        }

        let process_name = resolve_process_name(pid).unwrap_or_else(|| "Fullscreen Game".into());
        if process_name.eq_ignore_ascii_case("explorer") {
            return None;
        }

        let monitor_index = monitor_index_for_hmonitor(hmon);
        Some(DetectedFullscreen {
            hwnd: hwnd.0 as isize,
            hmonitor: hmon,
            monitor_index,
            process_name,
        })
    }
}

fn monitor_index_for_hmonitor(target: HMONITOR) -> u32 {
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
    list.iter()
        .position(|&m| m == target)
        .unwrap_or(0) as u32
}
