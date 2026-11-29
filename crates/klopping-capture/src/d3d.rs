use klopping_core::{KloppingError, Result};
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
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

/// Number of NV12 output surfaces the scaler rotates through. The hardware encoder runs
/// asynchronously and may still hold the previous frames' surfaces, so each conversion
/// writes into the next one instead of overwriting a frame the encoder has not read yet.
const NV12_RING_SIZE: usize = 4;
/// Number of source textures whose video processor input views are kept.
const INPUT_VIEW_CACHE_SIZE: usize = 4;

/// GPU-accelerated single-pass aspect-preserving scaler and BGRA -> NV12 color converter
/// built on `ID3D11VideoProcessor`.
pub struct GpuScalerNv12 {
    d3d: D3DContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    outputs: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next_output: usize,
    /// Input views for the most recent source textures, newest last. Capture sources cycle
    /// through a few textures (DXGI duplication rotates its surfaces), so views are created
    /// once instead of on every frame. Each view holds a reference to its texture, so a
    /// cached pointer can never be recycled for another texture.
    cached_inputs: Vec<(usize, ID3D11VideoProcessorInputView)>,
    /// Set when a source texture cannot be read by the video processor directly; inputs are
    /// then copied into `input_copy` first.
    copy_inputs: bool,
    input_copy: Option<ID3D11Texture2D>,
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
        let pov_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut outputs = Vec::with_capacity(NV12_RING_SIZE);
        for _ in 0..NV12_RING_SIZE {
            let mut output_texture = None;
            unsafe {
                d3d.device
                    .CreateTexture2D(&out_desc, None, Some(&mut output_texture))
                    .map_err(|e| KloppingError::Windows(format!("CreateTexture2D NV12 failed: {e}")))?;
            }
            let output_texture =
                output_texture.ok_or_else(|| KloppingError::Windows("NV12 texture None".into()))?;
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
            outputs.push((output_texture, output_view));
        }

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
            d3d: d3d.clone(),
            video_device,
            video_context,
            enumerator,
            processor,
            outputs,
            next_output: 0,
            cached_inputs: Vec::with_capacity(INPUT_VIEW_CACHE_SIZE),
            copy_inputs: false,
            input_copy: None,
            in_w,
            in_h,
            out_w,
            out_h,
        })
    }

    pub fn dimensions(&self) -> (u32, u32, u32, u32) {
        (self.in_w, self.in_h, self.out_w, self.out_h)
    }

    fn create_input_view(&self, tex: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorInputView> {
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
        let mut view = None;
        unsafe {
            self.video_device
                .CreateVideoProcessorInputView(tex, &self.enumerator, &piv_desc, Some(&mut view))
                .map_err(|e| {
                    KloppingError::Windows(format!("CreateVideoProcessorInputView failed: {e}"))
                })?;
        }
        view.ok_or_else(|| KloppingError::Windows("Input view None".into()))
    }

    fn cached_input_view(&mut self, tex: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorInputView> {
        let key = tex.as_raw() as usize;
        if let Some((_, view)) = self.cached_inputs.iter().find(|(k, _)| *k == key) {
            return Ok(view.clone());
        }
        let view = self.create_input_view(tex)?;
        if self.cached_inputs.len() >= INPUT_VIEW_CACHE_SIZE {
            self.cached_inputs.remove(0);
        }
        self.cached_inputs.push((key, view.clone()));
        Ok(view)
    }

    /// Copy `tex` into the scaler's own input texture (recreated if the size or format
    /// changed) and return that copy.
    fn copy_input(&mut self, tex: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        let mut src = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut src) };
        let reusable = self.input_copy.as_ref().is_some_and(|c| {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { c.GetDesc(&mut d) };
            d.Width == src.Width && d.Height == src.Height && d.Format == src.Format
        });
        if !reusable {
            self.input_copy =
                Some(self.d3d.create_texture_with_format(src.Width, src.Height, src.Format)?);
        }
        let copy = self.input_copy.clone().unwrap();
        unsafe { self.d3d.context.CopyResource(&copy, tex) };
        Ok(copy)
    }

    /// Scale + convert `bgra_input` into the next NV12 surface of the ring and return it.
    pub fn convert(&mut self, bgra_input: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        let input_view = if self.copy_inputs {
            let copy = self.copy_input(bgra_input)?;
            self.cached_input_view(&copy)?
        } else {
            match self.cached_input_view(bgra_input) {
                Ok(view) => view,
                Err(e) => {
                    // Some capture surfaces (e.g. a driver's duplication surface without the
                    // bind flags the video processor needs) cannot be read in place.
                    tracing::info!("Source texture not usable as video input ({e}); copying frames first");
                    self.copy_inputs = true;
                    let copy = self.copy_input(bgra_input)?;
                    self.cached_input_view(&copy)?
                }
            }
        };

        let (output_texture, output_view) = &self.outputs[self.next_output];
        self.next_output = (self.next_output + 1) % self.outputs.len();

        unsafe {
            let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(input_view)),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            }];

            let res = self
                .video_context
                .VideoProcessorBlt(&self.processor, output_view, 0, &streams);
            let _ = std::mem::ManuallyDrop::take(&mut streams[0].pInputSurface);
            let _ = std::mem::ManuallyDrop::take(&mut streams[0].pInputSurfaceRight);
            res.map_err(|e| KloppingError::Windows(format!("VideoProcessorBlt failed: {e}")))?;
        }
        Ok(output_texture.clone())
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
