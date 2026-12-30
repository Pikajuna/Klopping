use crate::cursor::PointerOverlay;
use crate::d3d::D3DContext;
use crate::{CapturedFrame, VideoFrameSource};
use klopping_core::{KloppingError, Result};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput1, IDXGIOutput5, IDXGIOutputDuplication, DXGI_ERROR_ACCESS_LOST,
    DXGI_ERROR_INVALID_CALL, DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic};

// Re-creating the duplication (DuplicateOutput) while an exclusive-fullscreen game is still
// switching display modes after Alt-Tab can leave the game stuck on a black screen. So after
// the duplication is lost, re-creation waits until the foreground window has stayed the same
// (and not minimized) for FOREGROUND_SETTLE, and is tried at most once per RECOVER_RETRY_INTERVAL.
const RECOVER_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const FOREGROUND_SETTLE: Duration = Duration::from_millis(1500);
// Games in exclusive fullscreen (Minecraft: Java Edition with OpenGL or Vulkan, and other
// Vulkan/OpenGL titles that are not presented through DXGI flip) can invalidate the
// duplication over and over even though re-creating it succeeds. Every DuplicateOutput call
// forces a display mode / composition change on the game, so a tight lose-recreate loop
// shows up as heavy in-game stutter. When the duplication is lost this many times inside
// the window below, re-creation pauses for a cooldown instead.
//
// Capture never switches to Windows Graphics Capture here: for monitor capture Windows
// draws its yellow capture border even when borderless access is granted.
const ACCESS_LOST_CHURN_LIMIT: usize = 4;
const ACCESS_LOST_CHURN_WINDOW: Duration = Duration::from_secs(10);
// Cooldown before re-creating the duplication after churn. It doubles each time churn comes
// back, and resets once the duplication has stayed alive for CHURN_RESET_AFTER.
const CHURN_FIRST_COOLDOWN: Duration = Duration::from_secs(1);
const CHURN_MAX_COOLDOWN: Duration = Duration::from_secs(8);
const CHURN_RESET_AFTER: Duration = Duration::from_secs(30);

pub struct DesktopDuplicationSource {
    d3d: D3DContext,
    monitor_index: u32,
    hmonitor: HMONITOR,
    duplication: Option<IDXGIOutputDuplication>,
    /// True while the last acquired frame is still held. Holding it lets the scaler read the
    /// duplicated surface directly instead of copying the whole screen first. The pipeline
    /// gives it back through `release_frame` as soon as it has been converted: Windows does
    /// not deliver new images while a frame is held, so releasing only right before the next
    /// AcquireNextFrame makes that call wait for the next screen refresh.
    frame_held: bool,
    /// Texture holding the latest desktop image: the held duplication surface itself, or
    /// `staging_tex` while the mouse pointer is drawn on it and for surfaces that are not
    /// plain BGRA.
    current_tex: Option<ID3D11Texture2D>,
    staging_tex: Option<ID3D11Texture2D>,
    pointer: PointerOverlay,
    width: u32,
    height: u32,
    has_initial_frame: bool,
    consecutive_recover_failures: u32,
    last_recover_attempt: Instant,
    access_lost_times: VecDeque<Instant>,
    /// No re-creation before this instant (set after churn).
    cooldown_until: Instant,
    churn_cooldown: Duration,
    /// When the current duplication was created, to reset the churn backoff once stable.
    duplication_since: Instant,
    /// Foreground window seen while waiting to re-create, and since when it has been there.
    settle_hwnd: isize,
    settle_since: Instant,
}

unsafe impl Send for DesktopDuplicationSource {}

impl DesktopDuplicationSource {
    pub fn new(d3d: &D3DContext, monitor_index: u32) -> Result<Self> {
        // Stay on DXGI Desktop Duplication (DuplicateOutput1) so Windows never draws
        // the yellow WGC capture border and Alt-Tab transitions recover cleanly.
        Self::new_raw(d3d, monitor_index)
    }

    /// Raw monitor duplication for a single output.
    pub(crate) fn new_raw(d3d: &D3DContext, monitor_index: u32) -> Result<Self> {
        let (duplication, hmonitor, width, height) = Self::init_duplication(d3d, monitor_index)?;
        Ok(Self {
            d3d: d3d.clone(),
            monitor_index,
            hmonitor,
            duplication: Some(duplication),
            frame_held: false,
            current_tex: None,
            staging_tex: None,
            pointer: PointerOverlay::new(d3d),
            width,
            height,
            has_initial_frame: false,
            consecutive_recover_failures: 0,
            last_recover_attempt: Instant::now() - RECOVER_RETRY_INTERVAL,
            access_lost_times: VecDeque::new(),
            cooldown_until: Instant::now(),
            churn_cooldown: CHURN_FIRST_COOLDOWN,
            duplication_since: Instant::now(),
            settle_hwnd: 0,
            settle_since: Instant::now(),
        })
    }

    fn init_duplication(
        d3d: &D3DContext,
        monitor_index: u32,
    ) -> Result<(IDXGIOutputDuplication, HMONITOR, u32, u32)> {
        unsafe {
            let dxgi_device: IDXGIDevice = d3d
                .device
                .cast()
                .map_err(|e| KloppingError::Capture(format!("IDXGIDevice cast failed: {e}")))?;
            let adapter = dxgi_device
                .GetAdapter()
                .map_err(|e| KloppingError::Capture(format!("GetAdapter failed: {e}")))?;
            let output = adapter
                .EnumOutputs(monitor_index)
                .or_else(|_| adapter.EnumOutputs(0))
                .map_err(|e| {
                    KloppingError::Capture(format!("EnumOutputs({monitor_index}) failed: {e}"))
                })?;
            let desc = output
                .GetDesc()
                .map_err(|e| KloppingError::Capture(format!("Output GetDesc failed: {e}")))?;
            let width = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left).max(1) as u32;
            let height = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top).max(1) as u32;
            let hmonitor = desc.Monitor;

            // Prefer IDXGIOutput5::DuplicateOutput1 requesting 8-bit BGRA so Windows DWM
            // automatically tone-maps HDR fullscreen games into SDR BGRA without breaking capture.
            let supported_formats = [DXGI_FORMAT_B8G8R8A8_UNORM];
            let duplication = if let Ok(output5) = output.cast::<IDXGIOutput5>() {
                match output5.DuplicateOutput1(&d3d.device, 0, &supported_formats) {
                    Ok(dup) => dup,
                    Err(e) => {
                        tracing::debug!(
                            "DuplicateOutput1 failed ({e}), falling back to IDXGIOutput1::DuplicateOutput"
                        );
                        let output1: IDXGIOutput1 = output.cast().map_err(|e| {
                            KloppingError::Capture(format!("IDXGIOutput1 cast failed: {e}"))
                        })?;
                        output1.DuplicateOutput(&d3d.device).map_err(|e| {
                            KloppingError::Capture(format!(
                                "DuplicateOutput failed (monitor {monitor_index}): {e}"
                            ))
                        })?
                    }
                }
            } else {
                let output1: IDXGIOutput1 = output.cast().map_err(|e| {
                    KloppingError::Capture(format!("IDXGIOutput1 cast failed: {e}"))
                })?;
                output1.DuplicateOutput(&d3d.device).map_err(|e| {
                    KloppingError::Capture(format!(
                        "DuplicateOutput failed (monitor {monitor_index}): {e}"
                    ))
                })?
            };

            Ok((duplication, hmonitor, width, height))
        }
    }

    /// Drop the duplication (and the frame it may hold).
    fn release_duplication(&mut self) {
        self.duplication = None;
        self.frame_held = false;
    }

    /// True once the foreground window has stayed the same, and not minimized, for
    /// FOREGROUND_SETTLE: an Alt-Tab into an exclusive-fullscreen game has then finished.
    fn foreground_settled(&mut self) -> bool {
        let (hwnd, minimized) = unsafe {
            let hwnd = GetForegroundWindow();
            (hwnd.0 as isize, !hwnd.0.is_null() && IsIconic(hwnd).as_bool())
        };
        let now = Instant::now();
        if hwnd != self.settle_hwnd || minimized || hwnd == 0 {
            self.settle_hwnd = hwnd;
            self.settle_since = now;
            return false;
        }
        now.duration_since(self.settle_since) >= FOREGROUND_SETTLE
    }

    /// Release the duplication after it was lost and start waiting for things to settle.
    fn on_duplication_lost(&mut self) {
        self.release_duplication();
        self.settle_hwnd = 0;
        self.settle_since = Instant::now();
    }

    fn recover(&mut self) -> Result<()> {
        // CRITICAL: Drop the old IDXGIOutputDuplication COM object and flush the D3D11 context
        // BEFORE calling DuplicateOutput1 again, otherwise DXGI fails with
        // DXGI_ERROR_NOT_CURRENTLY_AVAILABLE during Alt-Tab / display mode switches.
        self.release_duplication();
        unsafe {
            self.d3d.context.Flush();
        }

        let (duplication, hmonitor, width, height) =
            Self::init_duplication(&self.d3d, self.monitor_index)?;
        self.width = width;
        self.height = height;
        self.hmonitor = hmonitor;
        self.duplication = Some(duplication);
        self.duplication_since = Instant::now();
        self.consecutive_recover_failures = 0;
        Ok(())
    }

    fn current_frame(&self, updated: bool) -> Option<CapturedFrame> {
        if !self.has_initial_frame {
            return None;
        }
        self.current_tex.as_ref().map(|tex| CapturedFrame {
            texture: tex.clone(),
            width: self.width,
            height: self.height,
            updated,
        })
    }

    /// Point `current_tex` at a freshly acquired surface. Plain BGRA surfaces are used in
    /// place (the frame stays held until the next acquire) unless the mouse pointer has to be
    /// drawn on them; anything else is copied into a staging texture of the same format and
    /// the frame is released immediately.
    fn take_acquired_surface(&mut self, tex: ID3D11Texture2D) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            tex.GetDesc(&mut desc);
        }
        self.width = desc.Width.max(1);
        self.height = desc.Height.max(1);

        if desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM
            && desc.ArraySize == 1
            && !self.pointer.is_visible()
        {
            self.current_tex = Some(tex);
            self.frame_held = true;
            self.has_initial_frame = true;
            return;
        }

        let staging_matches = self.staging_tex.as_ref().is_some_and(|s| {
            let mut sd = D3D11_TEXTURE2D_DESC::default();
            unsafe { s.GetDesc(&mut sd) };
            sd.Width == desc.Width && sd.Height == desc.Height && sd.Format == desc.Format
        });
        if !staging_matches {
            self.staging_tex = self
                .d3d
                .create_texture_with_format(self.width, self.height, desc.Format)
                .ok();
        }
        if let Some(staging) = &self.staging_tex {
            unsafe {
                self.d3d.context.CopyResource(staging, &tex);
            }
            self.pointer.draw(staging);
            self.current_tex = Some(staging.clone());
            self.has_initial_frame = true;
        }
    }
}

impl VideoFrameSource for DesktopDuplicationSource {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>> {
        // If duplication was released due to Alt-Tab / display mode switch, retry cleanly.
        if self.duplication.is_none() {
            // Always track the foreground window, so the settle time counts from the moment
            // the Alt-Tab really ended.
            let settled = self.foreground_settled();
            if !settled
                || Instant::now() < self.cooldown_until
                || self.last_recover_attempt.elapsed() < RECOVER_RETRY_INTERVAL
            {
                return Ok(None);
            }
            self.last_recover_attempt = Instant::now();
            if let Err(err) = self.recover() {
                self.consecutive_recover_failures =
                    self.consecutive_recover_failures.saturating_add(1);
                if self.consecutive_recover_failures == 5 {
                    tracing::warn!("DXGI Desktop Duplication recovery still failing ({err})");
                }
            }
            return Ok(None);
        }

        if self.duplication_since.elapsed() >= CHURN_RESET_AFTER {
            self.churn_cooldown = CHURN_FIRST_COOLDOWN;
        }

        // Still held only when the last frame was never converted.
        self.release_frame();
        let dup = self.duplication.clone().unwrap();

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let acquire = unsafe { dup.AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource) };

        match acquire {
            Ok(()) => {
                self.consecutive_recover_failures = 0;
                // LastPresentTime == 0 means only the mouse pointer changed. The surface still
                // holds the whole desktop image, so the pointer can be redrawn on a fresh copy.
                let pointer_changed = self.pointer.update(&dup, &frame_info);
                let image_updated =
                    frame_info.LastPresentTime != 0 || pointer_changed || !self.has_initial_frame;
                let surface = resource
                    .filter(|_| image_updated)
                    .and_then(|res| res.cast::<ID3D11Texture2D>().ok());
                if let Some(tex) = surface {
                    self.take_acquired_surface(tex);
                }
                if !self.frame_held {
                    unsafe {
                        let _ = dup.ReleaseFrame();
                    }
                }
                Ok(self.current_frame(image_updated))
            }
            // No new image. The texture handed out stays the last one: once its frame has
            // been released its contents are no longer guaranteed, so `updated: false` tells
            // the pipeline to keep re-encoding its own last converted frame instead.
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => Ok(self.current_frame(false)),
            Err(e)
                if e.code() == DXGI_ERROR_ACCESS_LOST
                    || e.code() == DXGI_ERROR_INVALID_CALL
                    || e.code() == DXGI_ERROR_SESSION_DISCONNECTED =>
            {
                tracing::info!(
                    "DXGI desktop duplication invalidated ({}); releasing, re-creating once settled",
                    e.code()
                );
                let now = Instant::now();
                self.access_lost_times.push_back(now);
                while self
                    .access_lost_times
                    .front()
                    .is_some_and(|t| now.duration_since(*t) > ACCESS_LOST_CHURN_WINDOW)
                {
                    self.access_lost_times.pop_front();
                }
                if self.access_lost_times.len() >= ACCESS_LOST_CHURN_LIMIT {
                    tracing::warn!(
                        "DXGI duplication lost {} times in {:?} (the game keeps invalidating it, \
                         e.g. Vulkan/OpenGL exclusive fullscreen); pausing re-creation for {:?}",
                        self.access_lost_times.len(),
                        ACCESS_LOST_CHURN_WINDOW,
                        self.churn_cooldown
                    );
                    self.access_lost_times.clear();
                    self.cooldown_until = now + self.churn_cooldown;
                    self.churn_cooldown = (self.churn_cooldown * 2).min(CHURN_MAX_COOLDOWN);
                }
                // No immediate re-creation: wait until the mode switch has settled.
                self.on_duplication_lost();
                Ok(None)
            }
            Err(e) => Err(KloppingError::Capture(format!("AcquireNextFrame error: {e}"))),
        }
    }

    fn release_frame(&mut self) {
        if !self.frame_held {
            return;
        }
        if let Some(dup) = &self.duplication {
            unsafe {
                let _ = dup.ReleaseFrame();
            }
        }
        self.frame_held = false;
    }

    fn active_app_name(&self) -> Option<String> {
        crate::auto_fullscreen::detect_foreground_fullscreen().map(|d| d.process_name)
    }

    fn backend_name(&self) -> &'static str {
        "DXGI Desktop Duplication (HDR-Safe)"
    }
}
