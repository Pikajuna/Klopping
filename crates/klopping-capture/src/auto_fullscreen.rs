use crate::d3d::D3DContext;
use crate::desktop_dup::DesktopDuplicationSource;
use crate::enumerator::{list_monitors, resolve_process_name};
use crate::{CapturedFrame, VideoFrameSource};
use klopping_core::Result;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Wait this long before re-creating a capture source that failed to open or errored.
/// Without it a failing source is rebuilt on every frame tick, and each DuplicateOutput /
/// re-creation disturbs the game's presentation (visible as stutter).
const SOURCE_RETRY_BACKOFF: Duration = Duration::from_secs(1);
const FULLSCREEN_TOLERANCE_PX: i32 = 8;
/// In record-only-in-game mode, release the desktop duplication after this long without a
/// game, so an idle Klopping adds no capture work to the desktop compositor.
const IDLE_RELEASE_AFTER: Duration = Duration::from_secs(5);

pub(crate) struct DetectedFullscreen {
    pub monitor_index: u32,
    pub process_name: String,
}

/// Anti-cheat-safe automatic fullscreen game capture with seamless desktop fallback.
///
/// Maintains a single active DXGI Desktop Duplication source on the monitor hosting the
/// foreground fullscreen game (or active desktop monitor after Alt-Tab), never opening two
/// duplications on the same output and never getting stuck on an unfocused app's window handle.
pub struct AutoFullscreenSource {
    d3d: D3DContext,
    pause_on_alt_tab: bool,
    record_only_in_game: bool,
    /// When the source went idle (no game focused, record-only-in-game on).
    idle_since: Option<Instant>,
    primary_monitor_index: u32,
    target_monitor_index: u32,
    active_source: Option<(u32, Box<dyn VideoFrameSource>)>,
    is_game_focused: bool,
    focused_process: Option<String>,
    last_poll: Instant,
    next_source_attempt: Instant,
    width: u32,
    height: u32,
}

unsafe impl Send for AutoFullscreenSource {}

impl AutoFullscreenSource {
    pub fn new(d3d: &D3DContext, pause_on_alt_tab: bool, record_only_in_game: bool) -> Result<Self> {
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
            record_only_in_game,
            idle_since: None,
            primary_monitor_index: primary_idx,
            target_monitor_index: primary_idx,
            active_source: None,
            is_game_focused: false,
            focused_process: None,
            last_poll: Instant::now() - POLL_INTERVAL,
            next_source_attempt: Instant::now(),
            width: init_w.max(320),
            height: init_h.max(240),
        };

        this.poll_foreground();
        Ok(this)
    }

    fn ensure_monitor_source(&mut self, monitor_index: u32) -> Option<&mut Box<dyn VideoFrameSource>> {
        let already_on_monitor = self
            .active_source
            .as_ref()
            .map(|(idx, _)| *idx == monitor_index)
            .unwrap_or(false);

        if !already_on_monitor {
            if Instant::now() < self.next_source_attempt {
                return None;
            }
            // Release any previous monitor's IDXGIOutputDuplication BEFORE opening a new one.
            self.active_source = None;
            let src: Option<Box<dyn VideoFrameSource>> =
                match DesktopDuplicationSource::new_raw(&self.d3d, monitor_index) {
                    Ok(dxgi) => Some(Box::new(dxgi)),
                    // No WGC fallback: Windows draws its yellow border on WGC monitor
                    // capture even when borderless access is granted. Retry after backoff.
                    Err(err) => {
                        tracing::warn!(
                            "AutoFullscreen: DXGI duplication failed on monitor {monitor_index} ({err}); retrying"
                        );
                        None
                    }
                };
            if let Some(s) = src {
                let (w, h) = s.dimensions();
                self.width = w.max(1);
                self.height = h.max(1);
                self.active_source = Some((monitor_index, s));
            } else {
                self.next_source_attempt = Instant::now() + SOURCE_RETRY_BACKOFF;
            }
        }

        self.active_source.as_mut().map(|(_, s)| s)
    }

    fn poll_foreground(&mut self) {
        self.last_poll = Instant::now();

        if let Some(detected) = detect_foreground_fullscreen() {
            if !self.is_game_focused || self.target_monitor_index != detected.monitor_index {
                tracing::info!(
                    "AutoFullscreen: tracking '{}' on monitor {}",
                    detected.process_name,
                    detected.monitor_index
                );
            }
            self.is_game_focused = true;
            self.target_monitor_index = detected.monitor_index;
            self.focused_process = Some(detected.process_name);
        } else {
            if self.is_game_focused {
                tracing::info!(
                    "AutoFullscreen: fullscreen app unfocused; switching to {}",
                    if self.pause_on_alt_tab {
                        "paused (hold last frame)"
                    } else {
                        "desktop capture"
                    }
                );
            }
            self.is_game_focused = false;
            if !self.pause_on_alt_tab {
                self.focused_process = None;
                self.target_monitor_index =
                    foreground_monitor_index().unwrap_or(self.primary_monitor_index);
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

        if self.is_idle() {
            let since = *self.idle_since.get_or_insert_with(Instant::now);
            if self.active_source.is_some() && since.elapsed() >= IDLE_RELEASE_AFTER {
                tracing::info!("AutoFullscreen: no game for a while; releasing desktop capture");
                self.active_source = None;
            }
            return Ok(None);
        }
        self.idle_since = None;

        if !self.is_game_focused && self.pause_on_alt_tab {
            return Ok(None);
        }

        let target_mon = self.target_monitor_index;
        if let Some(src) = self.ensure_monitor_source(target_mon) {
            match src.next_frame(timeout_ms) {
                Ok(Some(frame)) => {
                    self.width = frame.width;
                    self.height = frame.height;
                    Ok(Some(frame))
                }
                Ok(None) => Ok(None),
                Err(e) => {
                    tracing::warn!("AutoFullscreen capture error ({e}); reinitializing monitor {target_mon}");
                    self.active_source = None;
                    self.next_source_attempt = Instant::now() + SOURCE_RETRY_BACKOFF;
                    Ok(None)
                }
            }
        } else {
            Ok(None)
        }
    }

    fn release_frame(&mut self) {
        if let Some((_, src)) = self.active_source.as_mut() {
            src.release_frame();
        }
    }

    fn active_app_name(&self) -> Option<String> {
        self.focused_process.clone()
    }

    fn is_idle(&self) -> bool {
        self.record_only_in_game && !self.is_game_focused
    }

    fn backend_name(&self) -> &'static str {
        "Auto Fullscreen + Desktop (DXGI Borderless)"
    }
}

fn foreground_monitor_index() -> Option<u32> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.0.is_null() {
            return None;
        }
        Some(monitor_index_for_hmonitor(hmon))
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

        let process_name = cached_process_name(pid);
        if process_name.eq_ignore_ascii_case("explorer") {
            return None;
        }

        let monitor_index = monitor_index_for_hmonitor(hmon);
        Some(DetectedFullscreen {
            monitor_index,
            process_name,
        })
    }
}

/// `resolve_process_name` opens the process every call; the foreground is polled several
/// times a second, so remember the last pid's name.
fn cached_process_name(pid: u32) -> String {
    static CACHE: std::sync::Mutex<Option<(u32, String)>> = std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_pid, name)) = cache.as_ref() {
        if *cached_pid == pid {
            return name.clone();
        }
    }
    let name = resolve_process_name(pid).unwrap_or_else(|| "Fullscreen Game".into());
    *cache = Some((pid, name.clone()));
    name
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
