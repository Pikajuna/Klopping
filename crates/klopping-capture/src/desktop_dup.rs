use crate::d3d::D3DContext;
use crate::wgc::WgcCaptureSource;
use crate::{CapturedFrame, VideoFrameSource};
use klopping_core::{KloppingError, Result};
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM};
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

pub struct DesktopDuplicationSource {
    d3d: D3DContext,
    monitor_index: u32,
    hmonitor: HMONITOR,
    duplication: Option<IDXGIOutputDuplication>,
    staging_tex: ID3D11Texture2D,
    staging_format: DXGI_FORMAT,
    width: u32,
    height: u32,
    has_initial_frame: bool,
    consecutive_recover_failures: u32,
    last_recover_attempt: Instant,
    wgc_fallback: Option<WgcCaptureSource>,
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
        let staging_format = DXGI_FORMAT_B8G8R8A8_UNORM;
        let staging_tex = d3d.create_texture_with_format(width, height, staging_format)?;
        Ok(Self {
            d3d: d3d.clone(),
            monitor_index,
            hmonitor,
            duplication: Some(duplication),
            staging_tex,
            staging_format,
            width,
            height,
            has_initial_frame: false,
            consecutive_recover_failures: 0,
            last_recover_attempt: Instant::now() - RECOVER_RETRY_INTERVAL,
            wgc_fallback: None,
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

    fn recover(&mut self) -> Result<()> {
        // CRITICAL: Drop the old IDXGIOutputDuplication COM object and flush the D3D11 context
        // BEFORE calling DuplicateOutput1 again, otherwise DXGI fails with
        // DXGI_ERROR_NOT_CURRENTLY_AVAILABLE during Alt-Tab / display mode switches.
        self.duplication = None;
        unsafe {
            self.d3d.context.Flush();
        }

        let (duplication, hmonitor, width, height) =
            Self::init_duplication(&self.d3d, self.monitor_index)?;
        if width != self.width || height != self.height {
            self.staging_tex =
                self.d3d
                    .create_texture_with_format(width, height, self.staging_format)?;
            self.width = width;
            self.height = height;
        }
        self.hmonitor = hmonitor;
        self.duplication = Some(duplication);
        self.consecutive_recover_failures = 0;
        Ok(())
    }

    fn try_activate_wgc_fallback(&mut self) -> bool {
        match WgcCaptureSource::for_monitor(&self.d3d, self.monitor_index) {
            Ok(wgc) => {
                let (w, h) = wgc.dimensions();
                self.width = w;
                self.height = h;
                self.wgc_fallback = Some(wgc);
                tracing::warn!(
                    "DXGI Desktop Duplication stayed unavailable; switched to WGC monitor fallback"
                );
                true
            }
            Err(e) => {
                tracing::warn!("WGC monitor fallback failed: {e}");
                false
            }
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
                    tracing::warn!("DXGI Desktop Duplication recovery timed out ({err})");
                    if self.try_activate_wgc_fallback() {
                        return Ok(None);
                    }
                    self.consecutive_recover_failures = 0;
                }
            }
            return Ok(None);
        }

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;

        let acquire = unsafe {
            self.duplication
                .as_ref()
                .unwrap()
                .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource)
        };

        match acquire {
            Ok(()) => {
                self.consecutive_recover_failures = 0;
                if let Some(res) = resource {
                    if let Ok(tex) = res.cast::<ID3D11Texture2D>() {
                        let mut desc = D3D11_TEXTURE2D_DESC::default();
                        unsafe {
                            tex.GetDesc(&mut desc);
                        }
                        if desc.Width != self.width
                            || desc.Height != self.height
                            || desc.Format != self.staging_format
                        {
                            if let Ok(new_staging) = self.d3d.create_texture_with_format(
                                desc.Width.max(1),
                                desc.Height.max(1),
                                desc.Format,
                            ) {
                                self.staging_tex = new_staging;
                                self.width = desc.Width.max(1);
                                self.height = desc.Height.max(1);
                                self.staging_format = desc.Format;
                            }
                        }
                        unsafe {
                            self.d3d.context.CopyResource(&self.staging_tex, &tex);
                        }
                        self.has_initial_frame = true;
                    }
                }
                if let Some(dup) = &self.duplication {
                    unsafe {
                        let _ = dup.ReleaseFrame();
                    }
                }
                Ok(Some(CapturedFrame {
                    texture: self.staging_tex.clone(),
                    width: self.width,
                    height: self.height,
                    updated: true,
                }))
            }
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                if self.has_initial_frame {
                    Ok(Some(CapturedFrame {
                        texture: self.staging_tex.clone(),
                        width: self.width,
                        height: self.height,
                        updated: false,
                    }))
                } else {
                    Ok(None)
                }
            }
            Err(e)
                if e.code() == DXGI_ERROR_ACCESS_LOST
                    || e.code() == DXGI_ERROR_INVALID_CALL
                    || e.code() == DXGI_ERROR_SESSION_DISCONNECTED =>
            {
                tracing::info!(
                    "DXGI desktop duplication invalidated ({}); releasing and recovering...",
                    e.code()
                );
                self.last_recover_attempt = Instant::now();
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
