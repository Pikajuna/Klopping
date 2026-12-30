//! Mouse pointer for DXGI Desktop Duplication. Windows leaves the hardware pointer out of the
//! duplicated image and reports its position and shape separately, so it is drawn on top here.

use crate::d3d::D3DContext;
use klopping_core::{KloppingError, Result};
use windows::core::{s, PCSTR};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11BlendState, ID3D11PixelShader, ID3D11ShaderResourceView, ID3D11Texture2D,
    ID3D11VertexShader, D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND, D3D11_BLEND_DESC,
    D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_INV_SRC_COLOR,
    D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_ZERO,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_IMMUTABLE, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIOutputDuplication, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
};

/// The viewport is the pointer's rectangle, so the quad only has to fill it.
const SHADER: &str = r"
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
V vs(uint i : SV_VertexID) {
    V o;
    o.uv = float2(i & 1, i >> 1);
    o.pos = float4(o.uv.x * 2 - 1, 1 - o.uv.y * 2, 0, 1);
    return o;
}
Texture2D image : register(t0);
float4 ps(V v) : SV_Target {
    uint w, h;
    image.GetDimensions(w, h);
    return image.Load(int3(v.uv * float2(w, h), 0));
}";

/// A pointer shape split by how it is drawn, both as BGRA rows of `width` pixels.
#[derive(Debug, PartialEq)]
struct PointerImage {
    width: u32,
    height: u32,
    /// Alpha-blended over the screen.
    paint: Vec<u8>,
    /// Inverts the screen where white (text cursors, for example). `None` when unused.
    invert: Option<Vec<u8>>,
}

/// Decode a shape as delivered by `GetFramePointerShape`. `None` if it is malformed.
fn decode_shape(info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, data: &[u8]) -> Option<PointerImage> {
    let (width, pitch) = (info.Width as usize, info.Pitch as usize);
    let monochrome = info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
    let masked = info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
    if !monochrome && !masked && info.Type != DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32 {
        return None;
    }
    // A monochrome shape is an AND mask with an XOR mask of the same size below it.
    let height = info.Height as usize / if monochrome { 2 } else { 1 };
    let row_bytes = if monochrome { width.div_ceil(8) } else { width * 4 };
    if width == 0 || height == 0 || pitch < row_bytes || data.len() < pitch * info.Height as usize {
        return None;
    }

    let mut paint = vec![0u8; width * height * 4];
    let mut invert = vec![0u8; width * height * 4];
    let mut inverts = false;
    for y in 0..height {
        for x in 0..width {
            let out = (y * width + x) * 4;
            let (bgra, xor) = if monochrome {
                let bit = |row: usize| data[row * pitch + x / 8] & (0x80 >> (x % 8)) != 0;
                match (bit(y), bit(y + height)) {
                    (false, false) => ([0, 0, 0, 255], false),
                    (false, true) => ([255, 255, 255, 255], false),
                    (true, false) => ([0, 0, 0, 0], false),
                    (true, true) => ([255, 255, 255, 255], true),
                }
            } else {
                let p = y * pitch + x * 4;
                let (b, g, r, a) = (data[p], data[p + 1], data[p + 2], data[p + 3]);
                match (masked, a) {
                    (false, _) => ([b, g, r, a], false),
                    (true, 0) => ([b, g, r, 255], false),
                    // XOR with black leaves the screen as it is.
                    (true, _) if (b, g, r) == (0, 0, 0) => ([0; 4], false),
                    (true, _) => ([b, g, r, 255], true),
                }
            };
            let layer = if xor { &mut invert } else { &mut paint };
            layer[out..out + 4].copy_from_slice(&bgra);
            inverts |= xor;
        }
    }
    Some(PointerImage {
        width: width as u32,
        height: height as u32,
        paint,
        invert: inverts.then_some(invert),
    })
}

struct Shape {
    width: u32,
    height: u32,
    paint: ID3D11ShaderResourceView,
    invert: Option<ID3D11ShaderResourceView>,
}

struct Pipeline {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    paint_blend: ID3D11BlendState,
    invert_blend: ID3D11BlendState,
}

fn failed(step: &'static str) -> impl Fn(windows::core::Error) -> KloppingError {
    move |e| KloppingError::Capture(format!("Mouse pointer: {step} failed: {e}"))
}

fn missing() -> KloppingError {
    KloppingError::Capture("Mouse pointer: Direct3D returned nothing".into())
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut code: Option<ID3DBlob> = None;
    unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            None,
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            None,
        )
        .map_err(failed("compile shader"))?;
        let code = code.ok_or_else(missing)?;
        let bytes =
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        Ok(bytes.to_vec())
    }
}

impl Pipeline {
    fn new(d3d: &D3DContext) -> Result<Self> {
        let blend = |src: D3D11_BLEND, dest: D3D11_BLEND| -> Result<ID3D11BlendState> {
            let mut desc = D3D11_BLEND_DESC::default();
            let target = &mut desc.RenderTarget[0];
            target.BlendEnable = true.into();
            target.SrcBlend = src;
            target.DestBlend = dest;
            target.BlendOp = D3D11_BLEND_OP_ADD;
            target.SrcBlendAlpha = D3D11_BLEND_ZERO;
            target.DestBlendAlpha = D3D11_BLEND_ONE;
            target.BlendOpAlpha = D3D11_BLEND_OP_ADD;
            target.RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let mut state = None;
            unsafe { d3d.device.CreateBlendState(&desc, Some(&mut state)) }
                .map_err(failed("create blend state"))?;
            state.ok_or_else(missing)
        };
        let (vs_code, ps_code) = (compile(s!("vs"), s!("vs_4_0"))?, compile(s!("ps"), s!("ps_4_0"))?);
        let (mut vs, mut ps) = (None, None);
        unsafe {
            d3d.device
                .CreateVertexShader(&vs_code, None, Some(&mut vs))
                .map_err(failed("create vertex shader"))?;
            d3d.device
                .CreatePixelShader(&ps_code, None, Some(&mut ps))
                .map_err(failed("create pixel shader"))?;
        }
        Ok(Self {
            vs: vs.ok_or_else(missing)?,
            ps: ps.ok_or_else(missing)?,
            paint_blend: blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA)?,
            // White inverts, black keeps: src * (1 - dest) + dest * (1 - src).
            invert_blend: blend(D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_INV_SRC_COLOR)?,
        })
    }
}

fn upload(d3d: &D3DContext, width: u32, height: u32, bgra: &[u8]) -> Result<ID3D11ShaderResourceView> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: bgra.as_ptr().cast(),
        SysMemPitch: width * 4,
        SysMemSlicePitch: 0,
    };
    let (mut texture, mut view) = (None, None);
    unsafe {
        d3d.device
            .CreateTexture2D(&desc, Some(&data), Some(&mut texture))
            .map_err(failed("create texture"))?;
        d3d.device
            .CreateShaderResourceView(&texture.ok_or_else(missing)?, None, Some(&mut view))
            .map_err(failed("create texture view"))?;
    }
    view.ok_or_else(missing)
}

/// The pointer as last reported by a duplication.
pub(crate) struct PointerOverlay {
    d3d: D3DContext,
    position: POINT,
    visible: bool,
    shape: Option<Shape>,
    pipeline: Option<Pipeline>,
    shape_buffer: Vec<u8>,
    /// Drawing failed once: record without the pointer rather than fail on every frame.
    broken: bool,
}

impl PointerOverlay {
    pub fn new(d3d: &D3DContext) -> Self {
        Self {
            d3d: d3d.clone(),
            position: POINT::default(),
            visible: false,
            shape: None,
            pipeline: None,
            shape_buffer: Vec::new(),
            broken: false,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible && self.shape.is_some() && !self.broken
    }

    /// Take over what an acquired frame says about the pointer. True when that changes how the
    /// screen looks, even if the desktop image itself is unchanged.
    pub fn update(&mut self, dup: &IDXGIOutputDuplication, info: &DXGI_OUTDUPL_FRAME_INFO) -> bool {
        // Zero means the pointer fields are not filled in.
        if info.LastMouseUpdateTime == 0 {
            return false;
        }
        let was_visible = self.is_visible();
        // A turned screen is duplicated unturned, where the reported position does not apply.
        let rotation = unsafe { dup.GetDesc() }.Rotation;
        let turned = rotation != DXGI_MODE_ROTATION_IDENTITY && rotation != DXGI_MODE_ROTATION_UNSPECIFIED;
        self.visible = info.PointerPosition.Visible.as_bool() && !turned;
        // The position is meaningless while the pointer is hidden or on another screen.
        if self.visible {
            self.position = info.PointerPosition.Position;
        }
        if info.PointerShapeBufferSize > 0 {
            if let Err(e) = self.read_shape(dup, info.PointerShapeBufferSize) {
                tracing::debug!("{e}");
            }
        }
        was_visible || self.is_visible()
    }

    fn read_shape(&mut self, dup: &IDXGIOutputDuplication, size: u32) -> Result<()> {
        self.shape_buffer.resize(size as usize, 0);
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        let mut required = 0u32;
        unsafe {
            dup.GetFramePointerShape(
                size,
                self.shape_buffer.as_mut_ptr().cast(),
                &mut required,
                &mut info,
            )
            .map_err(failed("read shape"))?;
        }
        if let Some(image) = decode_shape(&info, &self.shape_buffer) {
            self.set_shape(&image)?;
        }
        Ok(())
    }

    fn set_shape(&mut self, image: &PointerImage) -> Result<()> {
        let (width, height) = (image.width, image.height);
        self.shape = Some(Shape {
            width,
            height,
            paint: upload(&self.d3d, width, height, &image.paint)?,
            invert: image
                .invert
                .as_ref()
                .map(|pixels| upload(&self.d3d, width, height, pixels))
                .transpose()?,
        });
        Ok(())
    }

    /// Draw the pointer onto `target`, a copy of the desktop image. Does nothing while hidden.
    pub fn draw(&mut self, target: &ID3D11Texture2D) {
        if !self.is_visible() {
            return;
        }
        if let Err(e) = self.try_draw(target) {
            tracing::warn!("{e}; recording without the mouse pointer");
            self.broken = true;
        }
    }

    fn try_draw(&mut self, target: &ID3D11Texture2D) -> Result<()> {
        if self.pipeline.is_none() {
            self.pipeline = Some(Pipeline::new(&self.d3d)?);
        }
        let (Some(pipeline), Some(shape)) = (&self.pipeline, &self.shape) else {
            return Ok(());
        };
        let context = &self.d3d.context;
        let viewport = D3D11_VIEWPORT {
            TopLeftX: self.position.x as f32,
            TopLeftY: self.position.y as f32,
            Width: shape.width as f32,
            Height: shape.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            let mut view = None;
            self.d3d
                .device
                .CreateRenderTargetView(target, None, Some(&mut view))
                .map_err(failed("create render target"))?;
            context.OMSetRenderTargets(Some(&[view]), None);
            context.RSSetViewports(Some(&[viewport]));
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&pipeline.vs, None);
            context.PSSetShader(&pipeline.ps, None);
            let passes = [
                (Some(&shape.paint), &pipeline.paint_blend),
                (shape.invert.as_ref(), &pipeline.invert_blend),
            ];
            for (image, blend) in passes {
                let Some(image) = image else { continue };
                context.OMSetBlendState(blend, None, u32::MAX);
                context.PSSetShaderResources(0, Some(&[Some(image.clone())]));
                context.Draw(4, 0);
            }
            // The video processor reads this texture next; it must not stay bound for writing.
            context.OMSetRenderTargets(Some(&[None]), None);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_USAGE_STAGING,
    };

    fn info(kind: i32, width: u32, height: u32, pitch: u32) -> DXGI_OUTDUPL_POINTER_SHAPE_INFO {
        DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: kind as u32,
            Width: width,
            Height: height,
            Pitch: pitch,
            HotSpot: POINT::default(),
        }
    }

    #[test]
    fn decodes_monochrome_masks() {
        // One row, AND 0b0011 and XOR 0b0101: black, white, transparent, inverted.
        let shape = info(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0, 4, 2, 1);
        let image = decode_shape(&shape, &[0b0011_0000, 0b0101_0000]).unwrap();
        assert_eq!((image.width, image.height), (4, 1));
        assert_eq!(
            image.paint,
            [[0, 0, 0, 255], [255; 4], [0; 4], [0; 4]].concat()
        );
        assert_eq!(image.invert.unwrap(), [[0; 4], [0; 4], [0; 4], [255; 4]].concat());
    }

    #[test]
    fn decodes_color_and_masked_color() {
        let pixels = [[1, 2, 3, 0], [4, 5, 6, 255], [0, 0, 0, 255]].concat();
        let color = info(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0, 3, 1, 12);
        let image = decode_shape(&color, &pixels).unwrap();
        assert_eq!((image.paint, image.invert), (pixels.clone(), None));

        let masked = info(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0, 3, 1, 12);
        let image = decode_shape(&masked, &pixels).unwrap();
        assert_eq!(image.paint, [[1, 2, 3, 255], [0; 4], [0; 4]].concat());
        assert_eq!(image.invert.unwrap(), [[0; 4], [4, 5, 6, 255], [0; 4]].concat());
    }

    #[test]
    fn rejects_malformed_shapes() {
        let color = DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0;
        assert_eq!(decode_shape(&info(color, 4, 4, 16), &[0; 63]), None);
        assert_eq!(decode_shape(&info(color, 4, 4, 8), &[0; 64]), None);
        assert_eq!(decode_shape(&info(color, 0, 4, 16), &[0; 64]), None);
        assert_eq!(decode_shape(&info(99, 4, 4, 16), &[0; 64]), None);
    }

    fn read_back(d3d: &D3DContext, texture: &ID3D11Texture2D, x: usize, y: usize) -> [u8; 3] {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            d3d.device.CreateTexture2D(&desc, None, Some(&mut staging)).unwrap();
            let staging = staging.unwrap();
            d3d.context.CopyResource(&staging, texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            d3d.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let pixel = map.pData.cast::<u8>().add(y * map.RowPitch as usize + x * 4);
            let bgr = [*pixel, *pixel.add(1), *pixel.add(2)];
            d3d.context.Unmap(&staging, 0);
            bgr
        }
    }

    #[test]
    fn draws_on_the_gpu_and_clips_at_the_screen_edge() {
        let Ok(d3d) = D3DContext::new() else {
            return; // No GPU on this machine.
        };
        let target = d3d.create_bgra_texture(8, 8).unwrap();
        unsafe {
            let mut view = None;
            d3d.device.CreateRenderTargetView(&target, None, Some(&mut view)).unwrap();
            d3d.context.ClearRenderTargetView(&view.unwrap(), &[0.0, 0.0, 1.0, 1.0]);
        }
        const BLUE: [u8; 3] = [255, 0, 0];

        // White, transparent / inverted, black.
        let shape = info(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0, 2, 4, 1);
        let image = decode_shape(&shape, &[0b0100_0000, 0b1000_0000, 0b1000_0000, 0b1000_0000]);
        let mut pointer = PointerOverlay::new(&d3d);
        pointer.set_shape(&image.unwrap()).unwrap();

        pointer.position = POINT { x: 3, y: 3 };
        pointer.draw(&target);
        assert_eq!(read_back(&d3d, &target, 3, 3), BLUE, "hidden pointer is not drawn");

        pointer.visible = true;
        pointer.draw(&target);
        assert!(!pointer.broken);
        assert_eq!(read_back(&d3d, &target, 3, 3), [255, 255, 255]);
        assert_eq!(read_back(&d3d, &target, 4, 3), BLUE);
        assert_eq!(read_back(&d3d, &target, 3, 4), [0, 255, 255], "blue inverts to yellow");
        assert_eq!(read_back(&d3d, &target, 4, 4), [0, 0, 0]);
        assert_eq!(read_back(&d3d, &target, 5, 5), BLUE);

        pointer.position = POINT { x: -1, y: -1 };
        pointer.draw(&target);
        assert_eq!(read_back(&d3d, &target, 0, 0), [0, 0, 0]);
        assert_eq!(read_back(&d3d, &target, 1, 0), BLUE);
    }
}
