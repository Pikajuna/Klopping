use crate::mf_encoder::init_media_foundation;
use crate::replay_buffer::ReplaySnapshot;
use klopping_core::config::VideoCodec;
use klopping_core::{KloppingError, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaType, IMFSinkWriter, MFAudioFormat_AAC, MFCreateAttributes,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
    MFMediaType_Audio, MFMediaType_Video, MFSampleExtension_CleanPoint,
    MFTranscodeContainerType_MPEG4, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoInterlace_Progressive, MF_MPEG4SINK_MOOV_BEFORE_MDAT,
    MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, MF_MT_AAC_PAYLOAD_TYPE,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_USER_DATA, MF_TRANSCODE_CONTAINERTYPE,
};

fn pack_u64(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

/// Fast-start MP4 remuxer that writes already-encoded H.264/HEVC + AAC packets from a
/// `ReplaySnapshot` directly to disk via `IMFSinkWriter` with zero re-encoding.
pub fn write_replay_mp4(snapshot: &ReplaySnapshot, output_path: &Path) -> Result<()> {
    init_media_foundation()?;

    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let wide_path: Vec<u16> = OsStr::new(output_path)
        .encode_wide()
        .chain(Some(0))
        .collect();

    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 2)
            .map_err(|e| KloppingError::Encoder(format!("MFCreateAttributes: {e}")))?;
        let attrs = attrs.ok_or_else(|| KloppingError::Encoder("Attrs None".into()))?;
        let _ = attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4);
        let _ = attrs.SetUINT32(&MF_MPEG4SINK_MOOV_BEFORE_MDAT, 1);

        let writer: IMFSinkWriter =
            MFCreateSinkWriterFromURL(PCWSTR(wide_path.as_ptr()), None, &attrs).map_err(|e| {
                KloppingError::Encoder(format!("MFCreateSinkWriterFromURL failed: {e}"))
            })?;

        let h = &snapshot.header;
        let v_subtype = match h.codec {
            VideoCodec::H264 => MFVideoFormat_H264,
            VideoCodec::Hevc => MFVideoFormat_HEVC,
        };

        // Video stream (compressed pass-through)
        let v_type: IMFMediaType = MFCreateMediaType().map_err(map_mf)?;
        v_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(map_mf)?;
        v_type.SetGUID(&MF_MT_SUBTYPE, &v_subtype).map_err(map_mf)?;
        v_type.SetUINT32(&MF_MT_AVG_BITRATE, h.bitrate_bps).map_err(map_mf)?;
        v_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(map_mf)?;
        v_type
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(h.width, h.height))
            .map_err(map_mf)?;
        v_type
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(h.fps, 1))
            .map_err(map_mf)?;
        v_type
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
            .map_err(map_mf)?;
        if !h.video_seq_header.is_empty() {
            let _ = v_type.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &h.video_seq_header);
        }

        let video_stream_idx = writer.AddStream(&v_type).map_err(map_mf)?;
        writer
            .SetInputMediaType(video_stream_idx, &v_type, None)
            .map_err(map_mf)?;

        // Audio stream (compressed AAC pass-through if we have audio packets)
        let audio_stream_idx = if !snapshot.audio_packets.is_empty() {
            let a_type: IMFMediaType = MFCreateMediaType().map_err(map_mf)?;
            a_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(map_mf)?;
            a_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).map_err(map_mf)?;
            a_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(map_mf)?;
            a_type
                .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, h.audio_sample_rate)
                .map_err(map_mf)?;
            a_type
                .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, h.audio_channels)
                .map_err(map_mf)?;
            a_type
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, h.audio_avg_bytes_per_sec)
                .map_err(map_mf)?;
            a_type.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).map_err(map_mf)?;
            a_type
                .SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)
                .map_err(map_mf)?;
            if !h.audio_user_data.is_empty() {
                let _ = a_type.SetBlob(&MF_MT_USER_DATA, &h.audio_user_data);
            }

            let idx = writer.AddStream(&a_type).map_err(map_mf)?;
            writer
                .SetInputMediaType(idx, &a_type, None)
                .map_err(map_mf)?;
            Some(idx)
        } else {
            None
        };

        writer.BeginWriting().map_err(map_mf)?;

        let base_pts = snapshot.start_pts_100ns;
        let mut v_idx = 0usize;
        let mut a_idx = 0usize;

        // Interleave video and audio in timestamp order for optimal MP4 chunk layout
        while v_idx < snapshot.video_packets.len() || a_idx < snapshot.audio_packets.len() {
            let write_video = match (
                snapshot.video_packets.get(v_idx),
                snapshot.audio_packets.get(a_idx),
            ) {
                (Some(v), Some(a)) => v.pts_100ns <= a.pts_100ns,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };

            if write_video {
                let pkt = &snapshot.video_packets[v_idx];
                v_idx += 1;
                let sample = build_sample(
                    &pkt.data,
                    (pkt.pts_100ns - base_pts).max(0),
                    pkt.duration_100ns.max(1),
                    pkt.is_keyframe,
                )?;
                writer.WriteSample(video_stream_idx, &sample).map_err(map_mf)?;
            } else if let Some(stream_id) = audio_stream_idx {
                let pkt = &snapshot.audio_packets[a_idx];
                a_idx += 1;
                let sample = build_sample(
                    &pkt.data,
                    (pkt.pts_100ns - base_pts).max(0),
                    pkt.duration_100ns.max(1),
                    false,
                )?;
                writer.WriteSample(stream_id, &sample).map_err(map_mf)?;
            } else {
                a_idx += 1;
            }
        }

        writer.Finalize().map_err(map_mf)?;
    }

    Ok(())
}

unsafe fn build_sample(
    data: &[u8],
    pts_100ns: i64,
    dur_100ns: i64,
    is_keyframe: bool,
) -> Result<windows::Win32::Media::MediaFoundation::IMFSample> {
    let sample = MFCreateSample().map_err(map_mf)?;
    let buf = MFCreateMemoryBuffer(data.len() as u32).map_err(map_mf)?;
    let mut ptr = std::ptr::null_mut();
    buf.Lock(&mut ptr, None, None).map_err(map_mf)?;
    std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
    buf.Unlock().map_err(map_mf)?;
    buf.SetCurrentLength(data.len() as u32).map_err(map_mf)?;
    sample.AddBuffer(&buf).map_err(map_mf)?;
    sample.SetSampleTime(pts_100ns).map_err(map_mf)?;
    sample.SetSampleDuration(dur_100ns).map_err(map_mf)?;
    if is_keyframe {
        let _ = sample.SetUINT32(&MFSampleExtension_CleanPoint, 1);
    }
    Ok(sample)
}

fn map_mf(e: windows::core::Error) -> KloppingError {
    KloppingError::Encoder(format!("MP4 SinkWriter error: {e}"))
}
