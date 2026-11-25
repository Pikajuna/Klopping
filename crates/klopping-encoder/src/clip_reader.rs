//! Read back saved clips with Media Foundation's source reader — without decoding — to
//! probe their real duration and to cut lossless (keyframe-aligned, stream-copy) trims.

use crate::mf_encoder::init_media_foundation;
use crate::replay_buffer::{
    AudioTrackInfo, EncodedAudioPacket, EncodedVideoPacket, ReplayAudioTrack, ReplaySnapshot,
    StreamHeaderInfo,
};
use crate::HNS_PER_SEC;
use bytes::Bytes;
use klopping_core::config::{VideoCodec, VideoContainer};
use klopping_core::{KloppingError, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFSourceReader, MFCreateSourceReaderFromURL, MFMediaType_Audio,
    MFMediaType_Video, MFSampleExtension_CleanPoint, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_SUBTYPE, MF_MT_USER_DATA, MF_PD_DURATION,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_MEDIASOURCE,
};

fn map(step: &str) -> impl Fn(windows::core::Error) -> KloppingError + '_ {
    move |e| KloppingError::Encoder(format!("{step} failed: {e}"))
}

fn open_reader(path: &Path) -> Result<IMFSourceReader> {
    init_media_foundation()?;
    let wide: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
    unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), None) }
        .map_err(map("Open clip (MFCreateSourceReaderFromURL)"))
}

/// Real playback duration of a clip file in seconds.
pub fn probe_duration_secs(path: &Path) -> Result<f64> {
    let reader = open_reader(path)?;
    let pv = unsafe {
        reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
    }
    .map_err(map("Read clip duration"))?;
    let hns = u64::try_from(&pv).map_err(map("Decode clip duration"))?;
    Ok(hns as f64 / HNS_PER_SEC as f64)
}

fn blob(mt: &IMFMediaType, key: &GUID) -> Vec<u8> {
    unsafe {
        match mt.GetBlobSize(key) {
            Ok(len) if len > 0 => {
                let mut buf = vec![0u8; len as usize];
                if mt.GetBlob(key, &mut buf, None).is_ok() {
                    buf
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }
}

fn sample_bytes(sample: &IMFSample) -> Result<Bytes> {
    unsafe {
        let buffer = sample
            .ConvertToContiguousBuffer()
            .map_err(map("ConvertToContiguousBuffer"))?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        buffer
            .Lock(&mut ptr, None, Some(&mut len))
            .map_err(map("Lock sample buffer"))?;
        let data = std::slice::from_raw_parts(ptr, len as usize).to_vec();
        let _ = buffer.Unlock();
        Ok(Bytes::from(data))
    }
}

/// True when a subtype's first GUID field is the FOURCC `code`, in either byte order
/// (Media Foundation uses both spellings for `avc1`/`hvc1`).
fn is_fourcc(data1: u32, code: &[u8; 4]) -> bool {
    data1 == u32::from_be_bytes(*code) || data1 == u32::from_le_bytes(*code)
}

/// Convert length-prefixed (AVCC/HVCC, 4-byte big-endian sizes) NAL units to Annex-B start
/// codes. Data that does not parse cleanly as length-prefixed is returned unchanged.
pub(crate) fn length_prefixed_to_annex_b(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut pos = 0usize;
    while pos < data.len() {
        let Some(len_bytes) = data.get(pos..pos + 4) else {
            return data.to_vec();
        };
        let len = u32::from_be_bytes(len_bytes.try_into().unwrap()) as usize;
        let Some(nal) = data.get(pos + 4..pos + 4 + len) else {
            return data.to_vec();
        };
        if len == 0 {
            return data.to_vec();
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
        pos += 4 + len;
    }
    out
}

/// Collect the parameter-set NAL units (H.264 SPS/PPS, HEVC VPS/SPS/PPS) from an Annex-B
/// keyframe so the output file gets a proper sequence header.
fn extract_parameter_sets(annex_b: &[u8], codec: VideoCodec) -> Vec<u8> {
    let mut out = Vec::new();
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 < annex_b.len() {
        if annex_b[i..i + 4] == [0, 0, 0, 1] {
            starts.push(i + 4);
            i += 4;
        } else {
            i += 1;
        }
    }
    for (n, &s) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map(|e| e - 4).unwrap_or(annex_b.len());
        let Some(&first) = annex_b.get(s) else {
            continue;
        };
        let is_param_set = match codec {
            VideoCodec::H264 => matches!(first & 0x1f, 7 | 8),
            VideoCodec::Hevc => matches!((first >> 1) & 0x3f, 32..=34),
        };
        if is_param_set {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&annex_b[s..end]);
        }
    }
    out
}

enum StreamKind {
    Video,
    Audio(usize),
    Ignored,
}

/// Lossless, keyframe-aligned cut of `[start_secs, end_secs]` from `input` into `output`.
///
/// The cut starts on the last keyframe at or before `start_secs` (so it may begin slightly
/// early) and no frame is re-encoded. Returns the real duration of the written clip.
pub fn trim_clip(
    input: &Path,
    output: &Path,
    start_secs: f64,
    end_secs: f64,
    container: VideoContainer,
) -> Result<f64> {
    if !(end_secs > start_secs) || start_secs < 0.0 {
        return Err(KloppingError::Config(
            "Trim end must be after trim start.".into(),
        ));
    }
    let start_hns = (start_secs * HNS_PER_SEC as f64) as i64;
    let end_hns = (end_secs * HNS_PER_SEC as f64) as i64;

    let reader = open_reader(input)?;
    let mut kinds: Vec<StreamKind> = Vec::new();
    let mut header: Option<StreamHeaderInfo> = None;
    let mut audio_infos: Vec<AudioTrackInfo> = Vec::new();
    // MP4/MOV sources hand out `avc1`/`hvc1` samples (4-byte NAL lengths), while our muxers
    // and encoder speak Annex-B (start codes); convert while copying.
    let mut length_prefixed_video = false;

    unsafe {
        for idx in 0u32.. {
            let Ok(mut mt) = reader.GetNativeMediaType(idx, 0) else {
                break;
            };
            let major = mt.GetGUID(&MF_MT_MAJOR_TYPE).unwrap_or_default();
            let mut subtype = mt.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default();
            if major == MFMediaType_Video {
                // MP4 sources list the length-prefixed `avc1`/`hvc1` form first; prefer the
                // Annex-B H.264/HEVC form our muxers (and encoder) use.
                for j in 0u32.. {
                    let Ok(alt) = reader.GetNativeMediaType(idx, j) else {
                        break;
                    };
                    let alt_sub = alt.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default();
                    if alt_sub == MFVideoFormat_H264 || alt_sub == MFVideoFormat_HEVC {
                        mt = alt;
                        subtype = alt_sub;
                        break;
                    }
                }
            }
            let kind = if major == MFMediaType_Video && header.is_none() {
                let tag = subtype.data1;
                let codec = if subtype == MFVideoFormat_H264 {
                    VideoCodec::H264
                } else if subtype == MFVideoFormat_HEVC {
                    VideoCodec::Hevc
                } else if is_fourcc(tag, b"avc1") || is_fourcc(tag, b"avc3") {
                    length_prefixed_video = true;
                    VideoCodec::H264
                } else if is_fourcc(tag, b"hvc1") || is_fourcc(tag, b"hev1") {
                    length_prefixed_video = true;
                    VideoCodec::Hevc
                } else {
                    return Err(KloppingError::Encoder(format!(
                        "Unsupported video codec in clip (expected H.264 or HEVC, got {subtype:?})."
                    )));
                };
                let size = mt.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
                let rate = mt.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
                let (num, den) = ((rate >> 32) as u32, (rate & 0xffff_ffff) as u32);
                header = Some(StreamHeaderInfo {
                    width: (size >> 32) as u32,
                    height: (size & 0xffff_ffff) as u32,
                    fps: if den > 0 { (num / den).max(1) } else { 60 },
                    bitrate_bps: mt.GetUINT32(&MF_MT_AVG_BITRATE).unwrap_or(20_000_000),
                    codec,
                    video_seq_header: blob(&mt, &MF_MT_MPEG_SEQUENCE_HEADER),
                    audio_tracks: Vec::new(),
                });
                StreamKind::Video
            } else if major == MFMediaType_Audio {
                let n = audio_infos.len();
                audio_infos.push(AudioTrackInfo {
                    id: format!("track-{n}"),
                    name: format!("Audio {}", n + 1),
                    user_data: blob(&mt, &MF_MT_USER_DATA),
                    sample_rate: mt.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(48_000),
                    channels: mt.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2),
                    avg_bytes_per_sec: mt
                        .GetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND)
                        .unwrap_or(24_000),
                });
                StreamKind::Audio(n)
            } else {
                StreamKind::Ignored
            };
            let selected = !matches!(kind, StreamKind::Ignored);
            reader
                .SetStreamSelection(idx, selected)
                .map_err(map("Select clip stream"))?;
            if selected {
                // Keep the compressed native format: stream copy, no decoding.
                reader
                    .SetCurrentMediaType(idx, None, &mt)
                    .map_err(map("Keep native stream format"))?;
            }
            kinds.push(kind);
        }
    }

    let mut header =
        header.ok_or_else(|| KloppingError::Encoder("Clip has no video stream.".into()))?;

    // Jump close to the cut instead of reading the whole file for late trims. MF seeks to a
    // keyframe at or before the requested position; the GOP logic below handles the rest.
    if start_hns > 15 * HNS_PER_SEC {
        let pos = PROPVARIANT::from(start_hns - 10 * HNS_PER_SEC);
        let _ = unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &pos) };
    }

    let mut video: Vec<EncodedVideoPacket> = Vec::new();
    let mut audio: Vec<Vec<EncodedAudioPacket>> = vec![Vec::new(); audio_infos.len()];
    let video_data = |sample: &IMFSample| -> Result<Bytes> {
        let raw = sample_bytes(sample)?;
        Ok(if length_prefixed_video {
            Bytes::from(length_prefixed_to_annex_b(&raw))
        } else {
            raw
        })
    };
    let mut audio_ended = vec![false; audio_infos.len()];
    let mut video_done = false;
    let mut seen_keyframe = false;

    loop {
        let mut actual = 0u32;
        let mut flags = 0u32;
        let mut ts = 0i64;
        let mut sample: Option<IMFSample> = None;
        unsafe {
            reader
                .ReadSample(
                    MF_SOURCE_READER_ALL_STREAMS.0 as u32,
                    0,
                    Some(&mut actual),
                    Some(&mut flags),
                    Some(&mut ts),
                    Some(&mut sample),
                )
                .map_err(map("Read clip sample"))?;
        }
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return Err(KloppingError::Encoder("Clip stream read error.".into()));
        }
        let stream_ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;

        if let Some(sample) = sample {
            let pts = unsafe { sample.GetSampleTime() }.unwrap_or(ts);
            let dur = unsafe { sample.GetSampleDuration() }.unwrap_or(0);
            match kinds.get(actual as usize) {
                Some(StreamKind::Video) if !video_done => {
                    let is_key =
                        unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint) }.unwrap_or(0) != 0;
                    if pts > end_hns {
                        video_done = true;
                    } else if is_key && pts <= start_hns {
                        // A later keyframe still before the cut point: restart the GOP here.
                        video.clear();
                        seen_keyframe = true;
                        video.push(EncodedVideoPacket {
                            pts_100ns: pts,
                            duration_100ns: dur,
                            is_keyframe: true,
                            data: video_data(&sample)?,
                        });
                    } else if seen_keyframe || is_key {
                        seen_keyframe = true;
                        video.push(EncodedVideoPacket {
                            pts_100ns: pts,
                            duration_100ns: dur,
                            is_keyframe: is_key,
                            data: video_data(&sample)?,
                        });
                    }
                }
                Some(StreamKind::Audio(track)) if pts <= end_hns => {
                    audio[*track].push(EncodedAudioPacket {
                        track_index: *track,
                        pts_100ns: pts,
                        duration_100ns: dur,
                        data: sample_bytes(&sample)?,
                    });
                }
                _ => {}
            }
        }

        if stream_ended {
            // This stream is finished; keep draining the others until all have ended.
            if let Some(kind) = kinds.get_mut(actual as usize) {
                if let StreamKind::Audio(track) = kind {
                    audio_ended[*track] = true;
                }
                if matches!(kind, StreamKind::Video) {
                    video_done = true;
                }
                *kind = StreamKind::Ignored;
            }
        }
        let audio_done = audio
            .iter()
            .zip(&audio_ended)
            .all(|(t, ended)| *ended || t.last().is_some_and(|p| p.pts_100ns >= end_hns));
        let nothing_left = kinds.iter().all(|k| matches!(k, StreamKind::Ignored));
        if nothing_left || (video_done && audio_done) {
            break;
        }
    }

    let first = video
        .first()
        .ok_or_else(|| KloppingError::Encoder("Trim range contains no video.".into()))?;
    if header.video_seq_header.is_empty() {
        header.video_seq_header = extract_parameter_sets(&first.data, header.codec);
    }
    let start_pts = first.pts_100ns;
    let last_pts = video.last().map(|p| p.pts_100ns + p.duration_100ns).unwrap_or(start_pts);

    let audio_tracks: Vec<ReplayAudioTrack> = audio_infos
        .iter()
        .cloned()
        .zip(audio)
        .map(|(info, packets)| ReplayAudioTrack {
            info,
            packets: packets
                .into_iter()
                .filter(|p| p.pts_100ns >= start_pts)
                .collect(),
        })
        .filter(|t| !t.packets.is_empty())
        .collect();
    header.audio_tracks = audio_tracks.iter().map(|t| t.info.clone()).collect();

    let duration_secs = (last_pts - start_pts).max(0) as f64 / HNS_PER_SEC as f64;
    let snapshot = ReplaySnapshot {
        header,
        start_pts_100ns: start_pts,
        duration_secs,
        video_packets: video,
        audio_tracks,
    };
    // Release the source file before writing (the output may live in the same folder).
    drop(reader);
    crate::write_replay_clip(&snapshot, output, container)?;
    Ok(duration_secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mf_encoder::AacAudioEncoder;
    use crate::replay_buffer::{EncodedAudioPacket, EncodedVideoPacket};

    /// 20s synthetic H.264 + AAC clip, 30fps with a keyframe every second.
    fn synthetic_snapshot() -> ReplaySnapshot {
        let mut aac = AacAudioEncoder::new().expect("AAC encoder should init on Windows");
        let silence = vec![0i16; 480 * 2];
        let mut aac_pkts = Vec::new();
        for i in 0..50i64 {
            aac_pkts.extend(aac.encode_pcm_i16(&silence, i * 100_000).unwrap());
        }
        let aac_payload = aac_pkts.last().unwrap().data.clone();
        let aac_dur = aac_pkts.last().unwrap().duration_100ns;

        let sps_pps: Vec<u8> = vec![
            0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x32, 0xD9, 0x00, 0xA0, 0x47, 0xFE, 0xB8,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80,
        ];
        let mut idr = sps_pps.clone();
        idr.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x00, 0x33]);
        idr.resize(4096, 0xAA);
        let idr = Bytes::from(idr);
        let mut p = vec![0x00, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x24, 0x6C];
        p.resize(1024, 0xBB);
        let p = Bytes::from(p);

        let frame_dur = HNS_PER_SEC / 30;
        let video: Vec<EncodedVideoPacket> = (0..20 * 30i64)
            .map(|f| EncodedVideoPacket {
                pts_100ns: f * frame_dur,
                duration_100ns: frame_dur,
                is_keyframe: f % 30 == 0,
                data: if f % 30 == 0 { idr.clone() } else { p.clone() },
            })
            .collect();
        let mut audio = Vec::new();
        let mut a_pts = 0;
        while a_pts < 20 * HNS_PER_SEC {
            audio.push(EncodedAudioPacket {
                track_index: 0,
                pts_100ns: a_pts,
                duration_100ns: aac_dur,
                data: aac_payload.clone(),
            });
            a_pts += aac_dur;
        }
        let info = AudioTrackInfo {
            id: "mix".into(),
            name: "Mix".into(),
            user_data: aac.user_data().to_vec(),
            sample_rate: 48_000,
            channels: 2,
            avg_bytes_per_sec: aac.avg_bytes_per_sec(),
        };
        ReplaySnapshot {
            header: StreamHeaderInfo {
                width: 1920,
                height: 1080,
                fps: 30,
                bitrate_bps: 8_000_000,
                codec: VideoCodec::H264,
                video_seq_header: sps_pps,
                audio_tracks: vec![info.clone()],
            },
            start_pts_100ns: 0,
            duration_secs: 20.0,
            video_packets: video,
            audio_tracks: vec![ReplayAudioTrack {
                info,
                packets: audio,
            }],
        }
    }

    #[test]
    fn converts_length_prefixed_nals_to_annex_b() {
        let avcc = [0, 0, 0, 2, 0x67, 0xAA, 0, 0, 0, 1, 0x68];
        assert_eq!(
            length_prefixed_to_annex_b(&avcc),
            vec![0, 0, 0, 1, 0x67, 0xAA, 0, 0, 0, 1, 0x68]
        );
        // Already Annex-B / malformed input passes through untouched.
        let annex_b = [0, 0, 0, 1, 0x65, 0x88];
        assert_eq!(length_prefixed_to_annex_b(&annex_b), annex_b.to_vec());
    }

    #[test]
    fn extracts_h264_parameter_sets_only() {
        let frame = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9];
        assert_eq!(
            extract_parameter_sets(&frame, VideoCodec::H264),
            vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]
        );
    }

    #[test]
    fn probes_duration_and_trims_mkv_and_mov() {
        for (ext, container) in [("mkv", VideoContainer::Mkv), ("mov", VideoContainer::Mov)] {
            let dir = std::env::temp_dir()
                .join(format!("klopping-trim-{ext}-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let src = dir.join(format!("source.{ext}"));
            crate::write_replay_clip(&synthetic_snapshot(), &src, container).unwrap();
            let full = probe_duration_secs(&src).expect("probe source");
            assert!((19.5..=20.5).contains(&full), "{ext} source duration {full}");
            let out = dir.join(format!("trimmed.{ext}"));
            let written = trim_clip(&src, &out, 2.0, 9.0, container).expect("trim");
            assert!((6.5..=7.5).contains(&written), "{ext} trimmed duration {written}");
            std::fs::remove_dir_all(dir).ok();
        }
    }

    #[test]
    fn probes_duration_and_trims_losslessly_on_keyframes() {
        let dir = std::env::temp_dir().join(format!("klopping-trim-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source.mp4");
        crate::write_replay_clip(&synthetic_snapshot(), &src, VideoContainer::Mp4).unwrap();

        let full = probe_duration_secs(&src).expect("probe source");
        assert!((19.5..=20.5).contains(&full), "source duration {full}");

        let out = dir.join("trimmed.mp4");
        // 5.5s is mid-GOP: the cut must start on the 5.0s keyframe.
        let written = trim_clip(&src, &out, 5.5, 12.0, VideoContainer::Mp4).expect("trim");
        assert!((6.5..=7.5).contains(&written), "trimmed duration {written}");
        let probed = probe_duration_secs(&out).expect("probe trimmed");
        assert!((6.4..=7.6).contains(&probed), "probed trimmed duration {probed}");

        assert!(trim_clip(&src, &dir.join("bad.mp4"), 8.0, 3.0, VideoContainer::Mp4).is_err());
        std::fs::remove_dir_all(dir).ok();
    }
}
