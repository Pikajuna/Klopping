use crate::d3d::D3DContext;
use crate::{CapturedFrame, VideoFrameSource};
use klopping_core::{KloppingError, Result};
use windows::core::Interface;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureAccess, GraphicsCaptureAccessKind,
    GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_BOX, D3D11_TEXTURE2D_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

/// Ask Windows (once per process) to allow capture without the yellow highlight border.
/// Unpackaged desktop apps are granted this without a prompt on Windows 11.
fn request_borderless_access() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let result = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
            .and_then(|op| op.get());
        match result {
            Ok(status) => tracing::debug!("WGC borderless access: {status:?}"),
            Err(e) => tracing::warn!("WGC borderless access request failed: {e}"),
        }
    });
}

pub struct WgcCaptureSource {
    d3d: D3DContext,
    winrt_device: IDirect3DDevice,
    _item: GraphicsCaptureItem,
    frame_pool: Direct3D11CaptureFramePool,
    _session: GraphicsCaptureSession,
    staging_bgra: ID3D11Texture2D,
    pool_size: SizeInt32,
    width: u32,
    height: u32,
    has_initial_frame: bool,
    app_name: Option<String>,
}

unsafe impl Send for WgcCaptureSource {}

impl WgcCaptureSource {
    pub fn for_window(d3d: &D3DContext, hwnd: isize) -> Result<Self> {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| KloppingError::Capture(format!("WGC interop factory failed: {e}")))?;
        let item: GraphicsCaptureItem = unsafe {
            interop
                .CreateForWindow(HWND(hwnd as *mut core::ffi::c_void))
                .map_err(|e| KloppingError::Capture(format!("WGC CreateForWindow failed: {e}")))?
        };
        Self::from_item(d3d, item)
    }

    pub fn for_monitor(d3d: &D3DContext, monitor_index: u32) -> Result<Self> {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let hmonitor = crate::enumerator::hmonitor_by_index(monitor_index)?;
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| KloppingError::Capture(format!("WGC interop factory failed: {e}")))?;
        let item: GraphicsCaptureItem = unsafe {
            interop
                .CreateForMonitor(hmonitor)
                .map_err(|e| KloppingError::Capture(format!("WGC CreateForMonitor failed: {e}")))?
        };
        Self::from_item(d3d, item)
    }

    fn from_item(d3d: &D3DContext, item: GraphicsCaptureItem) -> Result<Self> {
        let size = item
            .Size()
            .map_err(|e| KloppingError::Capture(format!("WGC item.Size() failed: {e}")))?;
        let width = (size.Width.max(1)) as u32;
        let height = (size.Height.max(1)) as u32;

        let dxgi_device: IDXGIDevice = d3d
            .device
            .cast()
            .map_err(|e| KloppingError::Capture(format!("IDXGIDevice cast failed: {e}")))?;
        let inspectable = unsafe {
            CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)
                .map_err(|e| KloppingError::Capture(format!("CreateDirect3D11Device failed: {e}")))?
        };
        let winrt_device: IDirect3DDevice = inspectable
            .cast()
            .map_err(|e| KloppingError::Capture(format!("IDirect3DDevice cast failed: {e}")))?;

        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )
        .map_err(|e| KloppingError::Capture(format!("CreateFreeThreaded failed: {e}")))?;

        let session = frame_pool
            .CreateCaptureSession(&item)
            .map_err(|e| KloppingError::Capture(format!("CreateCaptureSession failed: {e}")))?;
        // Windows ignores IsBorderRequired=false unless borderless access was granted first.
        request_borderless_access();
        if let Err(e) = session.SetIsBorderRequired(false) {
            tracing::warn!("WGC SetIsBorderRequired(false) failed: {e}");
        }
        let _ = session.SetIsCursorCaptureEnabled(true);
        session
            .StartCapture()
            .map_err(|e| KloppingError::Capture(format!("StartCapture failed: {e}")))?;

        let staging_bgra = d3d.create_bgra_texture(width, height)?;

        Ok(Self {
            d3d: d3d.clone(),
            winrt_device,
            _item: item,
            frame_pool,
            _session: session,
            staging_bgra,
            pool_size: size,
            width,
            height,
            has_initial_frame: false,
            app_name: None,
        })
    }

    pub fn with_app_name(mut self, name: String) -> Self {
        let trimmed = name.trim();
        self.app_name = (!trimmed.is_empty()).then(|| trimmed.to_string());
        self
    }
}

impl VideoFrameSource for WgcCaptureSource {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn next_frame(&mut self, _timeout_ms: u32) -> Result<Option<CapturedFrame>> {
        let mut latest_frame = None;
        while let Ok(frame) = self.frame_pool.TryGetNextFrame() {
            latest_frame = Some(frame);
        }

        if let Some(frame) = latest_frame {
            let content_size = frame
                .ContentSize()
                .map_err(|e| KloppingError::Capture(format!("ContentSize failed: {e}")))?;
            let w = content_size.Width.max(1) as u32;
            let h = content_size.Height.max(1) as u32;

            // Recreate the WGC frame pool when the window enters/exits fullscreen or changes resolution.
            if content_size.Width != self.pool_size.Width
                || content_size.Height != self.pool_size.Height
            {
                let target_size = SizeInt32 {
                    Width: w as i32,
                    Height: h as i32,
                };
                if let Err(e) = self.frame_pool.Recreate(
                    &self.winrt_device,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    2,
                    target_size,
                ) {
                    tracing::warn!("WGC frame_pool.Recreate({w}x{h}) failed: {e}");
                } else {
                    self.pool_size = target_size;
                }
            }

            if w != self.width || h != self.height {
                self.width = w;
                self.height = h;
                self.staging_bgra = self.d3d.create_bgra_texture(w, h)?;
            }

            let surface = frame
                .Surface()
                .map_err(|e| KloppingError::Capture(format!("frame.Surface() failed: {e}")))?;
            let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(|e| {
                KloppingError::Capture(format!("IDirect3DDxgiInterfaceAccess cast failed: {e}"))
            })?;
            let tex: ID3D11Texture2D = unsafe {
                access
                    .GetInterface()
                    .map_err(|e| KloppingError::Capture(format!("GetInterface texture failed: {e}")))?
            };

            let mut src_desc = D3D11_TEXTURE2D_DESC::default();
            unsafe {
                tex.GetDesc(&mut src_desc);
                if src_desc.Width == self.width && src_desc.Height == self.height {
                    self.d3d.context.CopyResource(&self.staging_bgra, &tex);
                } else {
                    let copy_w = src_desc.Width.min(self.width);
                    let copy_h = src_desc.Height.min(self.height);
                    if copy_w > 0 && copy_h > 0 {
                        let region = D3D11_BOX {
                            left: 0,
                            top: 0,
                            front: 0,
                            right: copy_w,
                            bottom: copy_h,
                            back: 1,
                        };
                        self.d3d.context.CopySubresourceRegion(
                            &self.staging_bgra,
                            0,
                            0,
                            0,
                            0,
                            &tex,
                            0,
                            Some(&region),
                        );
                    }
                }
            }
            self.has_initial_frame = true;

            return Ok(Some(CapturedFrame {
                texture: self.staging_bgra.clone(),
                width: self.width,
                height: self.height,
                updated: true,
            }));
        }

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

    fn backend_name(&self) -> &'static str {
        "Windows Graphics Capture (Safe)"
    }

    fn active_app_name(&self) -> Option<String> {
        self.app_name.clone()
    }
}
