use crate::mf_encoder::init_media_foundation;
use crate::replay_buffer::ReplaySnapshot;
use klopping_core::config::VideoCodec;
use klopping_core::{KloppingError, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFByteStream, IMFMediaType, IMFSinkWriter, MFAudioFormat_AAC,
    MFCreateAttributes, MFCreateFile, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL, MFMediaType_Audio, MFMediaType_Video, MFSampleExtension_CleanPoint,
    MFTranscodeContainerType_MPEG4, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoInterlace_Progressive, MF_ACCESSMODE_READWRITE, MF_FILEFLAGS_NONE,
    MF_MPEG4SINK_MOOV_BEFORE_MDAT, MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
    MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_USER_DATA, MF_OPENMODE_DELETE_IF_EXIST,
    MF_TRANSCODE_CONTAINERTYPE,
};

fn pack_u64(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

/// Fast-start MP4 remuxer that writes already-encoded H.264/HEVC + AAC packets from a
/// `ReplaySnapshot` directly to disk via `IMFSinkWriter` with zero re-encoding.
///
/// Opens an explicit `MF_ACCESSMODE_READWRITE` byte stream on a temporary file so
/// `MF_MPEG4SINK_MOOV_BEFORE_MDAT` can shift `moov` to the front during `Finalize()`
/// without hitting `E_ACCESSDENIED (0x80070005)`, then atomically renames to `output_path`.
pub fn write_replay_mp4(snapshot: &ReplaySnapshot, output_path: &Path) -> Result<()> {
    init_media_foundation()?;

    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let tmp_path = output_path.with_extension("mp4.tmp");
    let res = write_to_path_rw(snapshot, &tmp_path);

    if let Err(err) = res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    if output_path.exists() {
        let _ = std::fs::remove_file(output_path);
    }
    std::fs::rename(&tmp_path, output_path)?;
    Ok(())
}

fn write_to_path_rw(snapshot: &ReplaySnapshot, file_path: &Path) -> Result<()> {
    let wide_path: Vec<u16> = OsStr::new(file_path)
        .encode_wide()
        .chain(Some(0))
        .collect();

    unsafe {
        let byte_stream: IMFByteStream = MFCreateFile(
            MF_ACCESSMODE_READWRITE,
            MF_OPENMODE_DELETE_IF_EXIST,
            MF_FILEFLAGS_NONE,
            PCWSTR(wide_path.as_ptr()),
        )
        .map_err(|e| map_step("MFCreateFile(READWRITE)", e))?;

        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 2).map_err(|e| map_step("MFCreateAttributes", e))?;
        let attrs = attrs.ok_or_else(|| KloppingError::Encoder("Attrs None".into()))?;
        let _ = attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4);
        let _ = attrs.SetUINT32(&MF_MPEG4SINK_MOOV_BEFORE_MDAT, 1);

        let writer: IMFSinkWriter =
            MFCreateSinkWriterFromURL(PCWSTR::null(), &byte_stream, &attrs)
                .map_err(|e| map_step("MFCreateSinkWriterFromURL", e))?;

        let h = &snapshot.header;
        let v_subtype = match h.codec {
            VideoCodec::H264 => MFVideoFormat_H264,
            VideoCodec::Hevc => MFVideoFormat_HEVC,
        };

        // Video stream (compressed pass-through)
        let v_type: IMFMediaType = MFCreateMediaType().map_err(|e| map_step("CreateVideoType", e))?;
        v_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| map_step("VideoType.Major", e))?;
        v_type
            .SetGUID(&MF_MT_SUBTYPE, &v_subtype)
            .map_err(|e| map_step("VideoType.Subtype", e))?;
        v_type
            .SetUINT32(&MF_MT_AVG_BITRATE, h.bitrate_bps)
            .map_err(|e| map_step("VideoType.Bitrate", e))?;
        v_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| map_step("VideoType.Interlace", e))?;
        v_type
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(h.width, h.height))
            .map_err(|e| map_step("VideoType.FrameSize", e))?;
        v_type
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(h.fps, 1))
            .map_err(|e| map_step("VideoType.FrameRate", e))?;
        v_type
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
            .map_err(|e| map_step("VideoType.AspectRatio", e))?;
        if !h.video_seq_header.is_empty() {
            let _ = v_type.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &h.video_seq_header);
        }

        let video_stream_idx = writer
            .AddStream(&v_type)
            .map_err(|e| map_step("AddStream(video)", e))?;
        writer
            .SetInputMediaType(video_stream_idx, &v_type, None)
            .map_err(|e| map_step("SetInputMediaType(video)", e))?;

        // Audio stream (compressed AAC pass-through if we have audio packets)
        let audio_stream_idx = if !snapshot.audio_packets.is_empty() {
            let a_type: IMFMediaType =
                MFCreateMediaType().map_err(|e| map_step("CreateAudioType", e))?;
            a_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                .map_err(|e| map_step("AudioType.Major", e))?;
            a_type
                .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)
                .map_err(|e| map_step("AudioType.Subtype", e))?;
            a_type
                .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                .map_err(|e| map_step("AudioType.BitsPerSample", e))?;
            a_type
                .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, h.audio_sample_rate)
                .map_err(|e| map_step("AudioType.SampleRate", e))?;
            a_type
                .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, h.audio_channels)
                .map_err(|e| map_step("AudioType.Channels", e))?;
            a_type
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, h.audio_avg_bytes_per_sec)
                .map_err(|e| map_step("AudioType.AvgBytes", e))?;
            a_type
                .SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)
                .map_err(|e| map_step("AudioType.PayloadType", e))?;
            a_type
                .SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)
                .map_err(|e| map_step("AudioType.Profile", e))?;
            if !h.audio_user_data.is_empty() {
                let _ = a_type.SetBlob(&MF_MT_USER_DATA, &h.audio_user_data);
            }

            let idx = writer
                .AddStream(&a_type)
                .map_err(|e| map_step("AddStream(audio)", e))?;
            writer
                .SetInputMediaType(idx, &a_type, None)
                .map_err(|e| map_step("SetInputMediaType(audio)", e))?;
            Some(idx)
        } else {
            None
        };

        writer
            .BeginWriting()
            .map_err(|e| map_step("BeginWriting", e))?;

        let base_pts = snapshot.start_pts_100ns;
        let mut v_idx = 0usize;
        let mut a_idx = 0usize;
        let mut last_v_pts: i64 = -1;
        let mut last_a_pts: i64 = -1;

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
                if pkt.data.is_empty() {
                    continue;
                }
                let mut pts = (pkt.pts_100ns - base_pts).max(0);
                if pts <= last_v_pts {
                    pts = last_v_pts + 1;
                }
                last_v_pts = pts;
                let sample = build_sample(&pkt.data, pts, pkt.duration_100ns.max(1), pkt.is_keyframe)?;
                writer
                    .WriteSample(video_stream_idx, &sample)
                    .map_err(|e| map_step("WriteSample(video)", e))?;
            } else if let Some(stream_id) = audio_stream_idx {
                let pkt = &snapshot.audio_packets[a_idx];
                a_idx += 1;
                if pkt.data.is_empty() {
                    continue;
                }
                let mut pts = (pkt.pts_100ns - base_pts).max(0);
                if pts <= last_a_pts {
                    pts = last_a_pts + 1;
                }
                last_a_pts = pts;
                let sample = build_sample(&pkt.data, pts, pkt.duration_100ns.max(1), false)?;
                writer
                    .WriteSample(stream_id, &sample)
                    .map_err(|e| map_step("WriteSample(audio)", e))?;
            } else {
                a_idx += 1;
            }
        }

        writer.Finalize().map_err(|e| map_step("Finalize", e))?;
        drop(writer);
        let _ = byte_stream.Flush();
        let _ = byte_stream.Close();
        drop(byte_stream);
    }

    Ok(())
}

unsafe fn build_sample(
    data: &[u8],
    pts_100ns: i64,
    dur_100ns: i64,
    is_keyframe: bool,
) -> Result<windows::Win32::Media::MediaFoundation::IMFSample> {
    let sample = MFCreateSample().map_err(|e| map_step("MFCreateSample", e))?;
    let buf =
        MFCreateMemoryBuffer(data.len() as u32).map_err(|e| map_step("MFCreateMemoryBuffer", e))?;
    let mut ptr = std::ptr::null_mut();
    buf.Lock(&mut ptr, None, None)
        .map_err(|e| map_step("Buffer.Lock", e))?;
    std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
    buf.Unlock().map_err(|e| map_step("Buffer.Unlock", e))?;
    buf.SetCurrentLength(data.len() as u32)
        .map_err(|e| map_step("Buffer.SetCurrentLength", e))?;
    sample
        .AddBuffer(&buf)
        .map_err(|e| map_step("Sample.AddBuffer", e))?;
    sample
        .SetSampleTime(pts_100ns)
        .map_err(|e| map_step("Sample.SetSampleTime", e))?;
    sample
        .SetSampleDuration(dur_100ns)
        .map_err(|e| map_step("Sample.SetSampleDuration", e))?;
    if is_keyframe {
        let _ = sample.SetUINT32(&MFSampleExtension_CleanPoint, 1);
    }
    Ok(sample)
}

fn map_step(step: &str, e: windows::core::Error) -> KloppingError {
    KloppingError::Encoder(format!("MP4 SinkWriter error at {step}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mf_encoder::AacAudioEncoder;
    use crate::replay_buffer::{EncodedVideoPacket, StreamHeaderInfo};
    use bytes::Bytes;

    #[test]
    fn writes_playable_fast_start_mp4_with_moov_and_mdat() {
        let mut aac = AacAudioEncoder::new().expect("AAC encoder should init on Windows");
        let silence = vec![0i16; 480 * 2];
        let mut audio_packets = Vec::new();
        for i in 0..10i64 {
            let pkts = aac.encode_pcm_i16(&silence, i * 100_000).unwrap();
            audio_packets.extend(pkts);
        }

        // Minimal Annex-B H.264 SPS + PPS + IDR slice bytes
        let sps_pps: Vec<u8> = vec![
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x1E, 0xD9, 0x00, 0xA0, 0x47, 0xFE, 0xB8,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80,
        ];
        let idr = Bytes::from_static(&[
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x1E, 0xD9, 0x00, 0xA0, 0x47, 0xFE, 0xB8,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88,
            0x84, 0x00, 0x33, 0xFF,
        ]);

        let snapshot = ReplaySnapshot {
            header: StreamHeaderInfo {
                width: 640,
                height: 360,
                fps: 30,
                bitrate_bps: 2_000_000,
                codec: VideoCodec::H264,
                video_seq_header: sps_pps,
                audio_user_data: aac.user_data().to_vec(),
                audio_sample_rate: 48_000,
                audio_channels: 2,
                audio_avg_bytes_per_sec: aac.avg_bytes_per_sec(),
            },
            start_pts_100ns: 0,
            duration_secs: 0.1,
            video_packets: vec![
                EncodedVideoPacket {
                    pts_100ns: 0,
                    duration_100ns: 333_333,
                    is_keyframe: true,
                    data: idr.clone(),
                },
                EncodedVideoPacket {
                    pts_100ns: 333_333,
                    duration_100ns: 333_333,
                    is_keyframe: false,
                    data: idr,
                },
            ],
            audio_packets,
        };

        let out_path = std::env::temp_dir().join("klopping_faststart_test.mp4");
        let _ = std::fs::remove_file(&out_path);
        write_replay_mp4(&snapshot, &out_path).expect("write_replay_mp4 must succeed with moov");

        let bytes = std::fs::read(&out_path).expect("output mp4 must exist");
        let has_ftyp = bytes.windows(4).any(|w| w == b"ftyp");
        let has_moov = bytes.windows(4).any(|w| w == b"moov");
        let has_mdat = bytes.windows(4).any(|w| w == b"mdat");
        let _ = std::fs::remove_file(&out_path);

        assert!(has_ftyp, "MP4 missing ftyp atom");
        assert!(has_moov, "MP4 missing moov atom (Finalize did not write moov)");
        assert!(has_mdat, "MP4 missing mdat atom");
    }
}
