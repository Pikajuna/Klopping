//! Clip thumbnails: decode one frame with Media Foundation's source reader, scale it down on
//! the CPU and save it as a small JPEG through WIC.
//!
//! The clip library shows these instead of starting a video decoder in the web view for
//! every visible card.

use crate::mf_encoder::init_media_foundation;
use crate::HNS_PER_SEC;
use klopping_core::{KloppingError, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{Interface, GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR,
    IWICBitmapFrameEncode, IWICImagingFactory, WICBitmapEncoderNoCache,
};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFMediaType, IMFSample, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Video, MFVideoFormat_RGB32, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE,
};
use windows::Win32::System::Com::StructuredStorage::IPropertyBag2;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

fn map(step: &'static str) -> impl Fn(windows::core::Error) -> KloppingError {
    move |e| KloppingError::Encoder(format!("Thumbnail: {step} failed: {e}"))
}

fn wide(path: &Path) -> Vec<u16> {
    OsStr::new(path).encode_wide().chain(Some(0)).collect()
}

/// A decoded frame as top-down BGRA rows.
pub(crate) struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Decode the frame at about `position` (0.0–1.0 of the clip) as BGRA.
pub(crate) fn decode_frame(clip: &Path, position: f64) -> Result<Frame> {
    init_media_foundation()?;
    let path = wide(clip);
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1).map_err(map("create attributes"))?;
        let attrs = attrs.ok_or_else(|| KloppingError::Encoder("Thumbnail: no attributes".into()))?;
        // Let the reader convert the decoder's YUV output to RGB32 for us.
        attrs
            .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
            .map_err(map("enable video processing"))?;
        let reader = MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), &attrs)
            .map_err(map("open clip"))?;

        let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        reader
            .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
            .map_err(map("deselect streams"))?;
        reader
            .SetStreamSelection(video, true)
            .map_err(map("select video"))?;
        let mt: IMFMediaType = MFCreateMediaType().map_err(map("create media type"))?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(map("set major type"))?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(map("set RGB32"))?;
        reader
            .SetCurrentMediaType(video, None, &mt)
            .map_err(map("decode to RGB32 (is a decoder for this codec installed?)"))?;

        let duration_hns = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()
            .and_then(|pv| u64::try_from(&pv).ok())
            .unwrap_or(0) as i64;
        if duration_hns > 2 * HNS_PER_SEC {
            let target = (duration_hns as f64 * position.clamp(0.0, 0.95)) as i64;
            let _ = reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(target));
        }

        let current = reader
            .GetCurrentMediaType(video)
            .map_err(map("read output type"))?;
        let size = current.GetUINT64(&MF_MT_FRAME_SIZE).map_err(map("read frame size"))?;
        let (width, height) = ((size >> 32) as u32, (size & 0xFFFF_FFFF) as u32);
        if width == 0 || height == 0 {
            return Err(KloppingError::Encoder("Thumbnail: empty frame size".into()));
        }

        let mut sample: Option<IMFSample> = None;
        for _ in 0..240 {
            let mut flags = 0u32;
            reader
                .ReadSample(video, 0, None, Some(&mut flags), None, Some(&mut sample))
                .map_err(map("read frame"))?;
            if flags & (MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                return Err(KloppingError::Encoder("Thumbnail: stream error".into()));
            }
            if sample.is_some() || flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                break;
            }
        }
        let sample =
            sample.ok_or_else(|| KloppingError::Encoder("Thumbnail: no frame decoded".into()))?;
        let buffer = sample
            .ConvertToContiguousBuffer()
            .map_err(map("get frame buffer"))?;

        let row_bytes = width as usize * 4;
        let mut bgra = vec![0u8; row_bytes * height as usize];
        if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
            // Lock2D reports the real pitch (negative for bottom-up images).
            let mut scan0 = std::ptr::null_mut();
            let mut pitch = 0i32;
            buf2d.Lock2D(&mut scan0, &mut pitch).map_err(map("lock frame"))?;
            for y in 0..height as usize {
                let src = scan0.offset(pitch as isize * y as isize);
                std::ptr::copy_nonoverlapping(src, bgra.as_mut_ptr().add(y * row_bytes), row_bytes);
            }
            let _ = buf2d.Unlock2D();
        } else {
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            buffer.Lock(&mut ptr, None, Some(&mut len)).map_err(map("lock frame"))?;
            let n = (len as usize).min(bgra.len());
            std::ptr::copy_nonoverlapping(ptr, bgra.as_mut_ptr(), n);
            let _ = buffer.Unlock();
        }
        Ok(Frame {
            width,
            height,
            bgra,
        })
    }
}

/// Area-average downscale of BGRA to BGR at `out_w` x `out_h`.
fn downscale_to_bgr(frame: &Frame, out_w: u32, out_h: u32) -> Vec<u8> {
    let (sw, sh) = (frame.width as usize, frame.height as usize);
    let (ow, oh) = (out_w as usize, out_h as usize);
    let mut out = vec![0u8; ow * oh * 3];
    for oy in 0..oh {
        let y0 = oy * sh / oh;
        let y1 = ((oy + 1) * sh / oh).max(y0 + 1).min(sh);
        for ox in 0..ow {
            let x0 = ox * sw / ow;
            let x1 = ((ox + 1) * sw / ow).max(x0 + 1).min(sw);
            let mut acc = [0u32; 3];
            for y in y0..y1 {
                let row = &frame.bgra[y * sw * 4..];
                for x in x0..x1 {
                    acc[0] += row[x * 4] as u32;
                    acc[1] += row[x * 4 + 1] as u32;
                    acc[2] += row[x * 4 + 2] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let o = (oy * ow + ox) * 3;
            out[o] = (acc[0] / n) as u8;
            out[o + 1] = (acc[1] / n) as u8;
            out[o + 2] = (acc[2] / n) as u8;
        }
    }
    out
}

/// Create the image file `path` and let `write` fill its only frame.
fn write_image(
    path: &Path,
    container: &GUID,
    write: impl FnOnce(&IWICImagingFactory, &IWICBitmapFrameEncode) -> Result<()>,
) -> Result<()> {
    let target = wide(path);
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(map("create WIC factory"))?;
        let stream = factory.CreateStream().map_err(map("create stream"))?;
        stream
            .InitializeFromFilename(PCWSTR(target.as_ptr()), GENERIC_WRITE.0)
            .map_err(map("open output"))?;
        let encoder = factory
            .CreateEncoder(container, std::ptr::null())
            .map_err(map("create image encoder"))?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .map_err(map("init encoder"))?;
        let mut frame: Option<IWICBitmapFrameEncode> = None;
        let mut props: Option<IPropertyBag2> = None;
        encoder
            .CreateNewFrame(&mut frame, &mut props)
            .map_err(map("create frame"))?;
        let frame = frame.ok_or_else(|| KloppingError::Encoder("Thumbnail: no WIC frame".into()))?;
        frame.Initialize(props.as_ref()).map_err(map("init frame"))?;
        write(&factory, &frame)?;
        frame.Commit().map_err(map("commit frame"))?;
        encoder.Commit().map_err(map("commit image"))?;
    }
    Ok(())
}

fn write_jpeg(path: &Path, width: u32, height: u32, bgr: &[u8]) -> Result<()> {
    write_image(path, &GUID_ContainerFormatJpeg, |_, frame| unsafe {
        frame.SetSize(width, height).map_err(map("set size"))?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut format).map_err(map("set pixel format"))?;
        frame
            .WritePixels(height, width * 3, bgr)
            .map_err(map("write pixels"))
    })
}

/// Save through a temporary file, so a failed write never leaves half an image behind.
fn save_atomically(out: &Path, write: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = crate::mp4_writer::part_path(out);
    if let Err(e) = write(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, out)?;
    Ok(())
}

/// Save the icon of the program `exe` as a PNG of `size` x `size` pixels.
pub fn save_app_icon(exe: &Path, out: &Path, size: u16) -> Result<()> {
    init_media_foundation()?;
    let source = wide(exe);
    let mut icon = HICON::default();
    unsafe {
        SHDefExtractIconW(PCWSTR(source.as_ptr()), 0, 0, Some(&mut icon), None, size as u32)
            .ok()
            .map_err(map("read app icon"))?;
    }
    if icon.is_invalid() {
        return Err(KloppingError::Encoder("The app has no icon".into()));
    }
    let saved = save_atomically(out, |tmp| {
        write_image(tmp, &GUID_ContainerFormatPng, |factory, frame| unsafe {
            let bitmap = factory.CreateBitmapFromHICON(icon).map_err(map("convert icon"))?;
            frame.WriteSource(&bitmap, std::ptr::null()).map_err(map("write icon"))
        })
    });
    unsafe {
        let _ = DestroyIcon(icon);
    }
    saved
}

/// Write a JPEG thumbnail (at most `max_width` wide) of the frame in the middle of `clip`.
pub fn generate_thumbnail(clip: &Path, out: &Path, max_width: u32) -> Result<()> {
    let frame = decode_frame(clip, 0.5)?;
    let out_w = frame.width.min(max_width.max(16));
    let out_h = ((frame.height as u64 * out_w as u64) / frame.width as u64).max(1) as u32;
    let bgr = downscale_to_bgr(&frame, out_w, out_h);
    save_atomically(out, |tmp| write_jpeg(tmp, out_w, out_h, &bgr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_averages_blocks() {
        // 2x2 BGRA: two black and two white pixels average to mid grey at 1x1.
        let frame = Frame {
            width: 2,
            height: 2,
            bgra: vec![0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255],
        };
        assert_eq!(downscale_to_bgr(&frame, 1, 1), vec![127, 127, 127]);
    }

    #[test]
    fn saves_an_app_icon_as_png() {
        let out = std::env::temp_dir().join(format!("klopping-icon-{}.png", std::process::id()));
        let windows = std::env::var("SystemRoot").unwrap();
        save_app_icon(&Path::new(&windows).join("explorer.exe"), &out, 64).expect("icon is saved");
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        // Width and height from the PNG header.
        assert_eq!((bytes[19], bytes[23]), (64, 64));
        std::fs::remove_file(&out).unwrap();

        assert!(save_app_icon(Path::new("C:\\missing.exe"), &out, 64).is_err());
        assert!(!out.exists());
    }

    #[test]
    fn writes_a_jpeg_file() {
        let path = std::env::temp_dir().join(format!("klopping-thumb-{}.jpg", std::process::id()));
        let bgr: Vec<u8> = (0..32 * 18 * 3).map(|i| (i % 256) as u8).collect();
        crate::mf_encoder::init_media_foundation().unwrap();
        write_jpeg(&path, 32, 18, &bgr).expect("WIC writes JPEG");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8], "JPEG SOI marker");
        std::fs::remove_file(path).ok();
    }
}
