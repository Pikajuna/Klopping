use klopping_core::{KloppingError, Result};
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};

#[derive(Clone)]
pub struct D3DContext {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

impl D3DContext {
    pub fn new() -> Result<Self> {
        let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let mut achieved = D3D_FEATURE_LEVEL::default();

        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;

        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                flags,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut achieved),
                Some(&mut context),
            )
            .map_err(|e| KloppingError::Windows(format!("D3D11CreateDevice failed: {e}")))?;
        }

        let device = device.ok_or_else(|| KloppingError::Windows("No D3D11 device".into()))?;
        let context = context.ok_or_else(|| KloppingError::Windows("No D3D11 context".into()))?;

        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }

        Ok(Self { device, context })
    }

    pub fn create_bgra_texture(&self, width: u32, height: u32) -> Result<ID3D11Texture2D> {
        self.create_texture_with_format(width, height, DXGI_FORMAT_B8G8R8A8_UNORM)
    }

    pub fn create_texture_with_format(
        &self,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .map_err(|e| KloppingError::Windows(format!("CreateTexture2D failed: {e}")))?;
        }
        tex.ok_or_else(|| KloppingError::Windows("CreateTexture2D returned None".into()))
    }
}

/// GPU-accelerated single-pass aspect-preserving scaler and BGRA -> NV12 color converter
/// built on `ID3D11VideoProcessor`.
pub struct GpuScalerNv12 {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    output_texture: ID3D11Texture2D,
    output_view: ID3D11VideoProcessorOutputView,
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
}

impl GpuScalerNv12 {
    pub fn new(
        d3d: &D3DContext,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        fps: u32,
    ) -> Result<Self> {
        let video_device: ID3D11VideoDevice = d3d
            .device
            .cast()
            .map_err(|e| KloppingError::Windows(format!("ID3D11VideoDevice unavailable: {e}")))?;
        let video_context: ID3D11VideoContext = d3d
            .context
            .cast()
            .map_err(|e| KloppingError::Windows(format!("ID3D11VideoContext unavailable: {e}")))?;

        let rate = fps.max(30);
        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: rate,
                Denominator: 1,
            },
            InputWidth: in_w,
            InputHeight: in_h,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: rate,
                Denominator: 1,
            },
            OutputWidth: out_w,
            OutputHeight: out_h,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
        };

        let enumerator = unsafe {
            video_device
                .CreateVideoProcessorEnumerator(&content_desc)
                .map_err(|e| {
                    KloppingError::Windows(format!("CreateVideoProcessorEnumerator failed: {e}"))
                })?
        };
        let processor = unsafe {
            video_device
                .CreateVideoProcessor(&enumerator, 0)
                .map_err(|e| KloppingError::Windows(format!("CreateVideoProcessor failed: {e}")))?
        };

        let out_desc = D3D11_TEXTURE2D_DESC {
            Width: out_w,
            Height: out_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut output_texture = None;
        unsafe {
            d3d.device
                .CreateTexture2D(&out_desc, None, Some(&mut output_texture))
                .map_err(|e| KloppingError::Windows(format!("CreateTexture2D NV12 failed: {e}")))?;
        }
        let output_texture =
            output_texture.ok_or_else(|| KloppingError::Windows("NV12 texture None".into()))?;

        let pov_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output_view = None;
        unsafe {
            video_device
                .CreateVideoProcessorOutputView(
                    &output_texture,
                    &enumerator,
                    &pov_desc,
                    Some(&mut output_view),
                )
                .map_err(|e| {
                    KloppingError::Windows(format!("CreateVideoProcessorOutputView failed: {e}"))
                })?;
        }
        let output_view =
            output_view.ok_or_else(|| KloppingError::Windows("Output view None".into()))?;

        let src_rect = RECT {
            left: 0,
            top: 0,
            right: in_w as i32,
            bottom: in_h as i32,
        };
        let dst_rect = compute_aspect_fit_rect(in_w, in_h, out_w, out_h);

        // Configure crisp BT.709 RGB Full (0..255) -> YCbCr Studio (16..235) color conversion
        // and disable driver auto-processing filters that soften sharp text/HUD edges.
        let mut in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE::default();
        // Usage=0 (playback), RGB_Range=0 (full 0..255), YCbCr_Matrix=1 (BT.709), Nominal_Range=2 (0..255)
        in_cs._bitfield = (1 << 2) | (2 << 4);

        let mut out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE::default();
        // Usage=0, RGB_Range=0, YCbCr_Matrix=1 (BT.709), YCbCr_xvYCC=0, Nominal_Range=1 (16..235 studio)
        out_cs._bitfield = (1 << 2) | (1 << 4);

        unsafe {
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &in_cs);
            video_context.VideoProcessorSetOutputColorSpace(&processor, &out_cs);
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src_rect));
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_rect));
            video_context.VideoProcessorSetOutputTargetRect(
                &processor,
                true,
                Some(&RECT {
                    left: 0,
                    top: 0,
                    right: out_w as i32,
                    bottom: out_h as i32,
                }),
            );
        }

        Ok(Self {
            video_device,
            video_context,
            enumerator,
            processor,
            output_texture,
            output_view,
            in_w,
            in_h,
            out_w,
            out_h,
        })
    }

    pub fn dimensions(&self) -> (u32, u32, u32, u32) {
        (self.in_w, self.in_h, self.out_w, self.out_h)
    }

    pub fn convert(&self, bgra_input: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        let piv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut input_view = None;
        unsafe {
            self.video_device
                .CreateVideoProcessorInputView(
                    bgra_input,
                    &self.enumerator,
                    &piv_desc,
                    Some(&mut input_view),
                )
                .map_err(|e| {
                    KloppingError::Windows(format!("CreateVideoProcessorInputView failed: {e}"))
                })?;

            let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: std::mem::ManuallyDrop::new(input_view),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            }];

            let res = self.video_context.VideoProcessorBlt(
                &self.processor,
                &self.output_view,
                0,
                &streams,
            );
            let _ = std::mem::ManuallyDrop::take(&mut streams[0].pInputSurface);
            let _ = std::mem::ManuallyDrop::take(&mut streams[0].pInputSurfaceRight);
            res.map_err(|e| KloppingError::Windows(format!("VideoProcessorBlt failed: {e}")))?;
        }
        Ok(self.output_texture.clone())
    }
}

pub fn compute_aspect_fit_rect(in_w: u32, in_h: u32, out_w: u32, out_h: u32) -> RECT {
    if in_w == 0 || in_h == 0 {
        return RECT {
            left: 0,
            top: 0,
            right: out_w as i32,
            bottom: out_h as i32,
        };
    }
    let scale = (out_w as f64 / in_w as f64).min(out_h as f64 / in_h as f64);
    let fit_w = ((in_w as f64 * scale).round() as i32).min(out_w as i32);
    let fit_h = ((in_h as f64 * scale).round() as i32).min(out_h as i32);
    let left = ((out_w as i32) - fit_w) / 2;
    let top = ((out_h as i32) - fit_h) / 2;
    RECT {
        left,
        top,
        right: left + fit_w,
        bottom: top + fit_h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_fit_letterboxes_ultrawide_into_16_9() {
        let r = compute_aspect_fit_rect(3440, 1440, 1920, 1080);
        assert_eq!(r.left, 0);
        assert_eq!(r.right, 1920);
        assert!(r.top > 100 && r.bottom < 980);
    }
}
