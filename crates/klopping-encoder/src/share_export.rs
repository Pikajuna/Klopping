//! Re-encode a clip (or a part of it) to an H.264/AAC MP4 that fits an upload limit, such as
//! Discord's 10 MB.
//!
//! Decoding and scaling go through Media Foundation's source reader and encoding through its
//! sink writer, which picks the GPU encoder when there is one.

use crate::clip_reader::{canonical_audio_track_map, map, resample_pcm_to_48k_stereo, sample_bytes};
use crate::mf_encoder::{init_media_foundation, pack_u64};
use crate::HNS_PER_SEC;
use klopping_core::{KloppingError, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaType, IMFSample, IMFSinkWriter, IMFSourceReader, MFAudioFormat_AAC,
    MFAudioFormat_PCM, MFCreateAttributes, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFMediaType_Video,
    MFTranscodeContainerType_MPEG4, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_DISABLE_THROTTLING,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ANY_STREAM, MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_TRANSCODE_CONTAINERTYPE,
};

/// Aim a little under the limit: container overhead and encoder drift come on top.
const SIZE_SAFETY: f64 = 0.94;
const MAX_ATTEMPTS: u32 = 3;
const MIN_VIDEO_KBPS: f64 = 250.0;
const MAX_VIDEO_KBPS: f64 = 20_000.0;
const AUDIO_RATE: u32 = 48_000;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    video_kbps: f64,
    audio_kbps: f64,
    max_height: u32,
    max_fps: f64,
}

/// Split the size budget into bitrates, and pick a resolution that still looks clean at them.
fn plan_for(secs: f64, max_bytes: u64) -> Result<Plan> {
    let total_kbps = max_bytes as f64 * SIZE_SAFETY * 8.0 / 1000.0 / secs.max(0.1);
    let audio_kbps = if total_kbps < 1200.0 { 96.0 } else { 128.0 };
    let video_kbps = (total_kbps - audio_kbps).min(MAX_VIDEO_KBPS);
    if video_kbps < MIN_VIDEO_KBPS {
        return Err(KloppingError::Encoder(
            "This clip is too long for that size. Trim it or pick a bigger size.".into(),
        ));
    }
    let (max_height, max_fps) = match video_kbps {
        k if k >= 8000.0 => (1080, 60.0),
        k if k >= 4500.0 => (720, 60.0),
        k if k >= 2000.0 => (720, 30.0),
        k if k >= 900.0 => (540, 30.0),
        _ => (360, 30.0),
    };
    Ok(Plan {
        video_kbps,
        audio_kbps,
        max_height,
        max_fps,
    })
}

/// Scale down (never up) to `max_height`, keeping the shape and even dimensions.
fn fit(width: u32, height: u32, max_height: u32) -> (u32, u32) {
    let scale = (max_height as f64 / height as f64).min(1.0);
    let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
    (even(width as f64 * scale), even(height as f64 * scale))
}

fn wide(path: &Path) -> Vec<u16> {
    OsStr::new(path).encode_wide().chain(Some(0)).collect()
}

fn attributes(flags: &[&GUID]) -> Result<IMFAttributes> {
    let mut attrs: Option<IMFAttributes> = None;
    unsafe {
        MFCreateAttributes(&mut attrs, flags.len() as u32 + 1).map_err(map("Create attributes"))?;
        let attrs = attrs.ok_or_else(|| KloppingError::Encoder("No attribute store".into()))?;
        for flag in flags {
            attrs.SetUINT32(*flag, 1).map_err(map("Set attribute"))?;
        }
        Ok(attrs)
    }
}

fn video_type(subtype: &GUID, w: u32, h: u32, fps: u64, bitrate: Option<u32>) -> Result<IMFMediaType> {
    unsafe {
        let mt = MFCreateMediaType().map_err(map("Create video type"))?;
        let set = || -> windows::core::Result<()> {
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            mt.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(w, h))?;
            mt.SetUINT64(&MF_MT_FRAME_RATE, fps)?;
            mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
            mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            if let Some(b) = bitrate {
                mt.SetUINT32(&MF_MT_AVG_BITRATE, b)?;
            }
            Ok(())
        };
        set().map_err(map("Set video type"))?;
        Ok(mt)
    }
}

fn audio_type(subtype: &GUID, bytes_per_sec: u32) -> Result<IMFMediaType> {
    unsafe {
        let mt = MFCreateMediaType().map_err(map("Create audio type"))?;
        let set = || -> windows::core::Result<()> {
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            mt.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_RATE)?;
            mt.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_sec)?;
            if *subtype == MFAudioFormat_PCM {
                mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            }
            Ok(())
        };
        set().map_err(map("Set audio type"))?;
        Ok(mt)
    }
}

fn pcm_sample(pcm: &[i16], pts: i64) -> Result<IMFSample> {
    let bytes = pcm.len() * 2;
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes as u32).map_err(map("Create audio buffer"))?;
        let mut ptr = std::ptr::null_mut();
        buffer.Lock(&mut ptr, None, None).map_err(map("Lock audio buffer"))?;
        std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, ptr, bytes);
        let _ = buffer.Unlock();
        buffer.SetCurrentLength(bytes as u32).map_err(map("Set audio length"))?;
        let sample = MFCreateSample().map_err(map("Create audio sample"))?;
        sample.AddBuffer(&buffer).map_err(map("Attach audio buffer"))?;
        sample.SetSampleTime(pts).map_err(map("Set audio time"))?;
        let frames = pcm.len() as i64 / 2;
        sample
            .SetSampleDuration(frames * HNS_PER_SEC / AUDIO_RATE as i64)
            .map_err(map("Set audio duration"))?;
        Ok(sample)
    }
}

/// Export `[start_secs, end_secs]` of `input` to `output` (MP4) at no more than `max_bytes`.
/// `progress` receives 0.0–1.0. Only the first audio track (the full mix) is kept, since
/// that is the one chat apps play. Returns the length of the written clip in seconds.
pub fn export_for_sharing(
    input: &Path,
    output: &Path,
    start_secs: f64,
    end_secs: f64,
    max_bytes: u64,
    progress: &mut dyn FnMut(f64),
) -> Result<f64> {
    init_media_foundation()?;
    let end_secs = end_secs.min(crate::clip_reader::probe_duration_secs(input)?);
    let secs = end_secs - start_secs.max(0.0);
    if !secs.is_finite() || secs < 0.5 {
        return Err(KloppingError::Encoder("Select at least half a second to export.".into()));
    }

    let partial = output.with_extension("part");
    let mut budget = max_bytes;
    let mut outcome = Err(KloppingError::Encoder(
        "Could not get the clip under that size. Trim it or pick a bigger size.".into(),
    ));
    for _ in 0..MAX_ATTEMPTS {
        let result = plan_for(secs, budget)
            .and_then(|plan| encode(input, &partial, start_secs.max(0.0), end_secs, plan, progress));
        if let Err(e) = result {
            outcome = Err(e);
            break;
        }
        crate::mp4_writer::repair_mf_gap_if_needed(&partial)?;
        let size = std::fs::metadata(&partial)?.len();
        if size <= max_bytes {
            std::fs::rename(&partial, output)?;
            outcome = Ok(secs);
            break;
        }
        // The encoder overshot: shrink the budget by as much as it missed, plus a margin.
        budget = (budget as f64 * max_bytes as f64 / size as f64 * 0.95) as u64;
    }
    if outcome.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    outcome
}

fn encode(
    input: &Path,
    output: &Path,
    start_secs: f64,
    end_secs: f64,
    plan: Plan,
    progress: &mut dyn FnMut(f64),
) -> Result<()> {
    let start = (start_secs * HNS_PER_SEC as f64) as i64;
    let end = (end_secs * HNS_PER_SEC as f64) as i64;
    let video_in = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

    unsafe {
        let reader: IMFSourceReader = MFCreateSourceReaderFromURL(
            PCWSTR(wide(input).as_ptr()),
            &attributes(&[
                &MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
                &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
            ])?,
        )
        .map_err(map("Open clip"))?;
        let first_audio = canonical_audio_track_map(&reader)
            .into_iter()
            .find_map(|(stream, track)| (track == 0).then_some(stream));

        let native = reader.GetNativeMediaType(video_in, 0).map_err(map("Read video type"))?;
        let size = native.GetUINT64(&MF_MT_FRAME_SIZE).map_err(map("Read frame size"))?;
        let (src_w, src_h) = ((size >> 32) as u32, size as u32);
        if src_w == 0 || src_h == 0 {
            return Err(KloppingError::Encoder("Clip has no picture size".into()));
        }
        let (w, h) = fit(src_w, src_h, plan.max_height);
        let rate = native.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(pack_u64(60, 1));
        let src_fps = (rate >> 32) as f64 / ((rate & 0xFFFF_FFFF) as f64).max(1.0);
        let fps = if src_fps > 1.0 { src_fps.min(plan.max_fps) } else { plan.max_fps };
        let out_rate = pack_u64((fps * 1000.0).round() as u32, 1000);
        // Fraction of a frame of slack, so timestamp rounding never drops a wanted frame.
        let frame_hns = HNS_PER_SEC as f64 / fps;

        reader
            .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
            .map_err(map("Deselect streams"))?;
        reader.SetStreamSelection(video_in, true).map_err(map("Select video"))?;
        let nv12 = MFCreateMediaType().map_err(map("Create NV12 type"))?;
        nv12.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(map("Set NV12 type"))?;
        nv12.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(map("Set NV12 type"))?;
        nv12.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(w, h)).map_err(map("Set NV12 size"))?;
        reader
            .SetCurrentMediaType(video_in, None, &nv12)
            .map_err(map("Decode video (is a decoder for this codec installed?)"))?;

        let mut audio_format = (AUDIO_RATE, 2u32);
        if let Some(stream) = first_audio {
            reader.SetStreamSelection(stream, true).map_err(map("Select audio"))?;
            let pcm = MFCreateMediaType().map_err(map("Create PCM type"))?;
            pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(map("Set PCM type"))?;
            pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).map_err(map("Set PCM type"))?;
            pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(map("Set PCM bits"))?;
            reader.SetCurrentMediaType(stream, None, &pcm).map_err(map("Decode audio"))?;
            let actual = reader.GetCurrentMediaType(stream).map_err(map("Read PCM type"))?;
            audio_format = (
                actual.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(AUDIO_RATE).max(1),
                actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2).max(1),
            );
        }

        let writer_attrs = attributes(&[
            &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
            // One thread feeds both streams, so the writer must never block one on the other.
            &MF_SINK_WRITER_DISABLE_THROTTLING,
        ])?;
        writer_attrs
            .SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)
            .map_err(map("Set MP4 container"))?;
        let writer: IMFSinkWriter =
            MFCreateSinkWriterFromURL(PCWSTR(wide(output).as_ptr()), None, &writer_attrs)
                .map_err(map("Create MP4 writer"))?;

        let bitrate = (plan.video_kbps * 1000.0) as u32;
        let video_out = writer
            .AddStream(&video_type(&MFVideoFormat_H264, w, h, out_rate, Some(bitrate))?)
            .map_err(map("Add video stream"))?;
        writer
            .SetInputMediaType(video_out, &video_type(&MFVideoFormat_NV12, w, h, out_rate, None)?, None)
            .map_err(map("Set up H.264 encoder"))?;
        let audio_out = match first_audio {
            Some(_) => {
                let aac_bytes = (plan.audio_kbps * 1000.0 / 8.0) as u32;
                let out = writer
                    .AddStream(&audio_type(&MFAudioFormat_AAC, aac_bytes)?)
                    .map_err(map("Add audio stream"))?;
                writer
                    .SetInputMediaType(out, &audio_type(&MFAudioFormat_PCM, AUDIO_RATE * 4)?, None)
                    .map_err(map("Set up AAC encoder"))?;
                Some(out)
            }
            None => None,
        };
        writer.BeginWriting().map_err(map("Start writing"))?;

        if start > 0 {
            reader
                .SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(start))
                .map_err(map("Seek"))?;
        }

        let mut open_streams = 1 + first_audio.is_some() as u32;
        let mut frames_written = 0u64;
        while open_streams > 0 {
            let (mut actual, mut flags, mut ts) = (0u32, 0u32, 0i64);
            let mut sample: Option<IMFSample> = None;
            reader
                .ReadSample(
                    MF_SOURCE_READER_ANY_STREAM.0 as u32,
                    0,
                    Some(&mut actual),
                    Some(&mut flags),
                    Some(&mut ts),
                    Some(&mut sample),
                )
                .map_err(map("Read clip"))?;
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(KloppingError::Encoder("The clip could not be read to the end.".into()));
            }
            let mut done = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            if let Some(sample) = sample {
                if ts >= end {
                    done = true;
                } else if ts >= start {
                    let pts = ts - start;
                    if Some(actual) == first_audio {
                        if let Some(out) = audio_out {
                            let raw = sample_bytes(&sample)?;
                            let pcm = resample_pcm_to_48k_stereo(&raw, audio_format.0, audio_format.1);
                            if !pcm.is_empty() {
                                writer
                                    .WriteSample(out, &pcm_sample(&pcm, pts)?)
                                    .map_err(map("Encode audio"))?;
                            }
                        }
                    } else if pts as f64 >= (frames_written as f64 - 0.25) * frame_hns {
                        sample.SetSampleTime(pts).map_err(map("Set frame time"))?;
                        sample.SetSampleDuration(frame_hns as i64).map_err(map("Set frame time"))?;
                        writer.WriteSample(video_out, &sample).map_err(map("Encode video"))?;
                        // Re-anchor on the source clock so a gap does not cause a burst.
                        frames_written = (pts as f64 / frame_hns).round() as u64 + 1;
                        if frames_written % 15 == 0 {
                            progress((pts as f64 / (end - start) as f64).clamp(0.0, 1.0));
                        }
                    }
                }
            }
            if done {
                open_streams -= 1;
                let _ = reader.SetStreamSelection(actual, false);
            }
        }
        if frames_written == 0 {
            return Err(KloppingError::Encoder("No video frames in the selected part.".into()));
        }
        writer.Finalize().map_err(map("Finish MP4"))?;
        progress(1.0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    #[test]
    fn plan_fits_budget_and_rejects_hopeless_lengths() {
        for (secs, mb) in [(15.0, 10), (60.0, 10), (120.0, 50), (30.0, 500)] {
            let p = plan_for(secs, mb * MB).unwrap();
            let bytes = (p.video_kbps + p.audio_kbps) * 1000.0 / 8.0 * secs;
            assert!(bytes <= (mb * MB) as f64, "{secs}s in {mb} MB");
        }
        assert_eq!(plan_for(60.0, 10 * MB).unwrap().max_height, 540);
        assert!(plan_for(1800.0, 10 * MB).is_err());
    }

    #[test]
    fn fit_keeps_shape_and_never_upscales() {
        assert_eq!(fit(2560, 1440, 720), (1280, 720));
        assert_eq!(fit(640, 360, 1080), (640, 360));
        assert_eq!(fit(3440, 1440, 540), (1290, 540));
    }
}
