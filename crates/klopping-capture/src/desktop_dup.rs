use crate::d3d::D3DContext;
use crate::wgc::WgcCaptureSource;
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

const RECOVER_RETRY_INTERVAL: Duration = Duration::from_millis(50);
// Allow up to ~3 seconds (60 * 50ms) for exclusive-fullscreen Alt-Tab mode switches
// before ever considering a WGC fallback.
const MAX_RECOVER_FAILURES_BEFORE_WGC_FALLBACK: u32 = 60;
// Games in exclusive fullscreen (Minecraft: Java Edition with OpenGL or Vulkan, and other
// Vulkan/OpenGL titles that are not presented through DXGI flip) can invalidate the
// duplication over and over even though re-creating it succeeds. Every DuplicateOutput call
// forces a display mode / composition change on the game, so a tight lose-recreate loop
// shows up as heavy in-game stutter. When the duplication is lost this many times inside
// the window below, capture switches to WGC for a while.
const ACCESS_LOST_CHURN_LIMIT: usize = 4;
const ACCESS_LOST_CHURN_WINDOW: Duration = Duration::from_secs(10);
// How long the WGC fallback stays before DXGI duplication is tried again. It doubles each
// time duplication fails again, so a game that always breaks it is only disturbed rarely,
// while a one-off burst (a few quick Alt-Tabs) does not leave WGC on for the whole session.
const WGC_FALLBACK_FIRST_RETRY: Duration = Duration::from_secs(30);
const WGC_FALLBACK_MAX_RETRY: Duration = Duration::from_secs(600);

pub struct DesktopDuplicationSource {
    d3d: D3DContext,
    monitor_index: u32,
    hmonitor: HMONITOR,
    duplication: Option<IDXGIOutputDuplication>,
    /// True while the last acquired frame is still held (released right before the next
    /// AcquireNextFrame, as Microsoft recommends). Holding it lets the scaler read the
    /// duplicated surface directly instead of copying the whole screen first.
    frame_held: bool,
    /// Texture holding the latest desktop image: the held duplication surface itself, or
    /// `staging_tex` for surfaces that are not plain BGRA.
    current_tex: Option<ID3D11Texture2D>,
    staging_tex: Option<ID3D11Texture2D>,
    width: u32,
    height: u32,
    has_initial_frame: bool,
    consecutive_recover_failures: u32,
    last_recover_attempt: Instant,
    access_lost_times: VecDeque<Instant>,
    wgc_fallback: Option<WgcCaptureSource>,
    wgc_retry_at: Instant,
    wgc_retry_backoff: Duration,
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
            width,
            height,
            has_initial_frame: false,
            consecutive_recover_failures: 0,
            last_recover_attempt: Instant::now() - RECOVER_RETRY_INTERVAL,
            access_lost_times: VecDeque::new(),
            wgc_fallback: None,
            wgc_retry_at: Instant::now(),
            wgc_retry_backoff: WGC_FALLBACK_FIRST_RETRY,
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
        self.consecutive_recover_failures = 0;
        Ok(())
    }

    fn try_activate_wgc_fallback(&mut self, reason: &str) -> bool {
        self.release_duplication();
        match WgcCaptureSource::for_monitor(&self.d3d, self.monitor_index) {
            Ok(wgc) => {
                let (w, h) = wgc.dimensions();
                self.width = w;
                self.height = h;
                self.wgc_fallback = Some(wgc);
                self.wgc_retry_at = Instant::now() + self.wgc_retry_backoff;
                tracing::warn!(
                    "{reason}; using WGC monitor capture, retrying DXGI duplication in {:?}",
                    self.wgc_retry_backoff
                );
                self.wgc_retry_backoff = (self.wgc_retry_backoff * 2).min(WGC_FALLBACK_MAX_RETRY);
                true
            }
            Err(e) => {
                tracing::warn!("WGC monitor fallback failed: {e}");
                false
            }
        }
    }

    /// While on the WGC fallback, periodically try to go back to DXGI duplication.
    fn maybe_leave_wgc_fallback(&mut self) {
        if self.wgc_fallback.is_none() || Instant::now() < self.wgc_retry_at {
            return;
        }
        match Self::init_duplication(&self.d3d, self.monitor_index) {
            Ok((duplication, hmonitor, width, height)) => {
                tracing::info!("DXGI duplication available again; leaving WGC fallback");
                self.wgc_fallback = None;
                self.duplication = Some(duplication);
                self.hmonitor = hmonitor;
                self.width = width;
                self.height = height;
                self.has_initial_frame = false;
                self.current_tex = None;
                self.access_lost_times.clear();
                self.consecutive_recover_failures = 0;
            }
            Err(e) => {
                self.wgc_retry_at = Instant::now() + self.wgc_retry_backoff;
                tracing::debug!(
                    "DXGI duplication still unavailable ({e}); next retry in {:?}",
                    self.wgc_retry_backoff
                );
                self.wgc_retry_backoff = (self.wgc_retry_backoff * 2).min(WGC_FALLBACK_MAX_RETRY);
            }
        }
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
    /// place (the frame stays held until the next acquire); anything else is copied into a
    /// staging texture of the same format and the frame is released immediately.
    fn take_acquired_surface(&mut self, tex: ID3D11Texture2D) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            tex.GetDesc(&mut desc);
        }
        self.width = desc.Width.max(1);
        self.height = desc.Height.max(1);

        if desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM && desc.ArraySize == 1 {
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
            self.current_tex = Some(staging.clone());
            self.has_initial_frame = true;
        }
    }
}

impl VideoFrameSource for DesktopDuplicationSource {
    fn dimensions(&self) -> (u32, u32) {
        if let Some(wgc) = &self.wgc_fallback {
            wgc.dimensions()
        } else {
            (self.width, self.height)
        }
    }

    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>> {
        self.maybe_leave_wgc_fallback();
        if let Some(wgc) = &mut self.wgc_fallback {
            return wgc.next_frame(timeout_ms);
        }

        // If duplication was released due to Alt-Tab / display mode switch, retry cleanly.
        if self.duplication.is_none() {
            if self.last_recover_attempt.elapsed() < RECOVER_RETRY_INTERVAL {
                return Ok(None);
            }
            self.last_recover_attempt = Instant::now();
            if let Err(err) = self.recover() {
                self.consecutive_recover_failures += 1;
                if self.consecutive_recover_failures >= MAX_RECOVER_FAILURES_BEFORE_WGC_FALLBACK {
                    let reason = format!("DXGI Desktop Duplication recovery timed out ({err})");
                    if self.try_activate_wgc_fallback(&reason) {
                        return Ok(None);
                    }
                    self.consecutive_recover_failures = 0;
                }
            }
            return Ok(None);
        }

        let dup = self.duplication.clone().unwrap();
        if self.frame_held {
            unsafe {
                let _ = dup.ReleaseFrame();
            }
            self.frame_held = false;
        }

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let acquire = unsafe { dup.AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource) };

        match acquire {
            Ok(()) => {
                self.consecutive_recover_failures = 0;
                // LastPresentTime == 0 means only the mouse pointer moved: the desktop image
                // is unchanged, so there is nothing new to scale or encode.
                let image_updated = frame_info.LastPresentTime != 0 || !self.has_initial_frame;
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
                    "DXGI desktop duplication invalidated ({}); releasing and recovering...",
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
                    let reason = format!(
                        "DXGI duplication lost {} times in {:?} (the game keeps invalidating it, \
                         e.g. Vulkan/OpenGL exclusive fullscreen)",
                        self.access_lost_times.len(),
                        ACCESS_LOST_CHURN_WINDOW
                    );
                    self.access_lost_times.clear();
                    if self.try_activate_wgc_fallback(&reason) {
                        return Ok(None);
                    }
                }
                self.last_recover_attempt = now;
                if let Err(rec_err) = self.recover() {
                    tracing::debug!("DXGI immediate recover deferred (mode switch in progress): {rec_err}");
                    self.consecutive_recover_failures += 1;
                }
                Ok(None)
            }
            Err(e) => Err(KloppingError::Capture(format!("AcquireNextFrame error: {e}"))),
        }
    }

    fn active_app_name(&self) -> Option<String> {
        crate::auto_fullscreen::detect_foreground_fullscreen().map(|d| d.process_name)
    }

    fn backend_name(&self) -> &'static str {
        if self.wgc_fallback.is_some() {
            "Windows Graphics Capture (Safe Fallback)"
        } else {
            "DXGI Desktop Duplication (HDR-Safe)"
        }
    }
}
