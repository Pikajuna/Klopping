use crate::d3d::D3DContext;
use crate::{CapturedFrame, VideoFrameSource};
use klopping_core::{KloppingError, Result};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, DXGI_ERROR_ACCESS_LOST,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};

pub struct DesktopDuplicationSource {
    d3d: D3DContext,
    monitor_index: u32,
    duplication: IDXGIOutputDuplication,
    staging_bgra: ID3D11Texture2D,
    width: u32,
    height: u32,
    has_initial_frame: bool,
}

unsafe impl Send for DesktopDuplicationSource {}

impl DesktopDuplicationSource {
    pub fn new(d3d: &D3DContext, monitor_index: u32) -> Result<Self> {
        let (duplication, width, height) = Self::init_duplication(d3d, monitor_index)?;
        let staging_bgra = d3d.create_bgra_texture(width, height)?;
        Ok(Self {
            d3d: d3d.clone(),
            monitor_index,
            duplication,
            staging_bgra,
            width,
            height,
            has_initial_frame: false,
        })
    }

    fn init_duplication(
        d3d: &D3DContext,
        monitor_index: u32,
    ) -> Result<(IDXGIOutputDuplication, u32, u32)> {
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
            let output1: IDXGIOutput1 = output
                .cast()
                .map_err(|e| KloppingError::Capture(format!("IDXGIOutput1 cast failed: {e}")))?;
            let desc = output
                .GetDesc()
                .map_err(|e| KloppingError::Capture(format!("Output GetDesc failed: {e}")))?;
            let width = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left).max(1) as u32;
            let height = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top).max(1) as u32;

            let duplication = output1.DuplicateOutput(&d3d.device).map_err(|e| {
                KloppingError::Capture(format!("DuplicateOutput failed (monitor {monitor_index}): {e}"))
            })?;
            Ok((duplication, width, height))
        }
    }

    fn recover(&mut self) -> Result<()> {
        let (duplication, width, height) = Self::init_duplication(&self.d3d, self.monitor_index)?;
        if width != self.width || height != self.height {
            self.staging_bgra = self.d3d.create_bgra_texture(width, height)?;
            self.width = width;
            self.height = height;
        }
        self.duplication = duplication;
        Ok(())
    }
}

impl VideoFrameSource for DesktopDuplicationSource {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>> {
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;

        let acquire = unsafe {
            self.duplication
                .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource)
        };

        match acquire {
            Ok(()) => {
                if let Some(res) = resource {
                    if let Ok(tex) = res.cast::<ID3D11Texture2D>() {
                        unsafe {
                            self.d3d.context.CopyResource(&self.staging_bgra, &tex);
                        }
                        self.has_initial_frame = true;
                    }
                }
                unsafe {
                    let _ = self.duplication.ReleaseFrame();
                }
                Ok(Some(CapturedFrame {
                    texture: self.staging_bgra.clone(),
                    width: self.width,
                    height: self.height,
                    updated: true,
                }))
            }
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                if self.has_initial_frame {
                    Ok(Some(CapturedFrame {
                        texture: self.staging_bgra.clone(),
                        width: self.width,
                        height: self.height,
                        updated: false,
                    }))
                } else {
                    Ok(None)
                }
            }
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                tracing::info!("DXGI desktop duplication access lost; reinitializing...");
                self.recover()?;
                Ok(None)
            }
            Err(e) => Err(KloppingError::Capture(format!("AcquireNextFrame error: {e}"))),
        }
    }

    fn backend_name(&self) -> &'static str {
        "DXGI Desktop Duplication"
    }
}
