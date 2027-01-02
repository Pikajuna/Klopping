//! Read back saved clips with Media Foundation's source reader — without decoding — to
//! probe their real duration, inspect/analyze audio tracks, and cut lossless or audio-mixed trims.

use crate::mf_encoder::{init_media_foundation, AacAudioEncoder};
use crate::replay_buffer::{
    AudioTrackInfo, EncodedAudioPacket, EncodedVideoPacket, ReplayAudioTrack, ReplaySnapshot,
    StreamHeaderInfo,
};
use crate::HNS_PER_SEC;
use bytes::Bytes;
use klopping_core::config::{VideoCodec, VideoContainer};
use klopping_core::{KloppingError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFSourceReader, MFAudioFormat_AAC, MFAudioFormat_PCM,
    MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFMediaType_Video,
    MFSampleExtension_CleanPoint, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_MPEG4_SAMPLE_DESCRIPTION, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_SUBTYPE,
    MF_MT_USER_DATA, MF_PD_DURATION, MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_MEDIASOURCE,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrackMixSpec {
    pub track_index: usize,
    pub volume: f32,
    pub muted: bool,
    pub solo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipAudioTrackAnalysis {
    pub index: usize,
    pub name: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub is_master: bool,
    /// Normalized peak amplitudes [0.0..=1.0] across the clip duration.
    pub peaks: Vec<f32>,
    /// Cached audio-only `.m4a` path for synchronized multi-track preview playback.
    pub preview_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipAudioAnalysis {
    pub duration_secs: f64,
    pub tracks: Vec<ClipAudioTrackAnalysis>,
}

/// Read human-readable audio track names stored in the container headers (MP4/MOV `hdlr`,
/// MKV `Tracks/Name`), returning an empty vec for unknown formats.
pub fn read_container_audio_track_names(path: &Path) -> Vec<String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mp4" | "mov" | "m4a" => crate::mp4_writer::read_mp4_audio_track_names(path),
        "mkv" => crate::mkv_writer::read_mkv_audio_track_names(path),
        _ => Vec::new(),
    }
}

fn resolved_track_name(container_names: &[String], index: usize, total_tracks: usize) -> String {
    if let Some(name) = container_names.get(index) {
        let trimmed = name.trim();
        // Ignore generic handler placeholders like "SoundHandler"
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("SoundHandler") {
            return trimmed.to_string();
        }
    }
    if index == 0 && total_tracks > 1 {
        "Master".to_string()
    } else {
        format!("Audio {}", index + 1)
    }
}

pub(crate) fn map(step: &str) -> impl Fn(windows::core::Error) -> KloppingError + '_ {
    move |e| KloppingError::Encoder(format!("{step} failed: {e}"))
}

pub(crate) fn open_reader(path: &Path) -> Result<IMFSourceReader> {
    init_media_foundation()?;
    let wide: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
    unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), None) }
        .map_err(map("Open clip (MFCreateSourceReaderFromURL)"))
}

/// Extract the MPEG-4 Elementary Stream ID (`ES_ID`) from an `stsd` sample-description blob
/// (`MF_MT_MPEG4_SAMPLE_DESCRIPTION`), if present and non-zero.
fn extract_esds_es_id(stsd: &[u8]) -> Option<u16> {
    // Locate the `esds` FullBox inside `stsd` -> `mp4a` -> `esds`.
    let pos = stsd.windows(4).position(|w| w == b"esds")?;
    // Skip `esds` (4) + version/flags (4) = 8 bytes.
    let mut i = pos + 8;
    // Expect ES_DescrTag (0x03).
    if *stsd.get(i)? != 0x03 {
        return None;
    }
    i += 1;
    // Skip expandable size encoding (1..=4 bytes where MSB 0x80 means another byte follows).
    for _ in 0..4 {
        let b = *stsd.get(i)?;
        i += 1;
        if (b & 0x80) == 0 {
            break;
        }
    }
    let hi = *stsd.get(i)?;
    let lo = *stsd.get(i + 1)?;
    let es_id = u16::from_be_bytes([hi, lo]);
    (es_id != 0).then_some(es_id)
}

/// Map each `IMFSourceReader` audio stream index to its canonical 0-based container track index.
///
/// Windows Media Foundation's MP4/MOV media source (`MFMP4Source`) parses `moov`/`trak` boxes by
/// prepending each track to a linked list, so it exposes streams in the exact **reverse** of
/// container track order (e.g., `[Audio 2, Audio 1, Audio 0, Video]` instead of
/// `[Video, Audio 0, Audio 1, Audio 2]`). Without reordering, track names, waveforms, `.m4a`
/// previews, and solo/mute/mix specs get mapped to the wrong audio tracks.
///
/// For MP4/MOV streams (identified by `MF_MT_MPEG4_SAMPLE_DESCRIPTION`), we sort by `esds`
/// `ES_ID` when distinct non-zero IDs are present (which equals `tkhd.track_id` in Klopping and
/// QuickTime MP4s), and otherwise reverse the audio stream order to undo `MFMP4Source`'s reversal.
/// Non-MP4 containers (e.g., MKV) keep their native stream order.
pub(crate) fn canonical_audio_track_map(reader: &IMFSourceReader) -> HashMap<u32, usize> {
    let mut audio_streams: Vec<(u32, bool, Option<u16>)> = Vec::new();
    unsafe {
        for idx in 0u32.. {
            let Ok(mt) = reader.GetNativeMediaType(idx, 0) else {
                break;
            };
            if mt.GetGUID(&MF_MT_MAJOR_TYPE).unwrap_or_default() == MFMediaType_Audio {
                let stsd = blob(&mt, &MF_MT_MPEG4_SAMPLE_DESCRIPTION);
                let is_mp4 = !stsd.is_empty();
                let es_id = if is_mp4 {
                    extract_esds_es_id(&stsd)
                } else {
                    None
                };
                audio_streams.push((idx, is_mp4, es_id));
            }
        }
    }

    if audio_streams.len() > 1 && audio_streams.iter().all(|&(_, is_mp4, _)| is_mp4) {
        let mut es_ids: Vec<u16> = audio_streams.iter().filter_map(|&(_, _, id)| id).collect();
        let all_distinct_es_ids = es_ids.len() == audio_streams.len() && {
            es_ids.sort_unstable();
            es_ids.dedup();
            es_ids.len() == audio_streams.len()
        };
        if all_distinct_es_ids {
            audio_streams.sort_by_key(|&(_, _, id)| id.unwrap_or(u16::MAX));
        } else {
            // Standard MFMP4Source reversal when ES_IDs are 0 (e.g. ffmpeg-muxed MP4s).
            audio_streams.reverse();
        }
    }

    audio_streams
        .into_iter()
        .enumerate()
        .map(|(canonical_idx, (mf_idx, _, _))| (mf_idx, canonical_idx))
        .collect()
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

pub(crate) fn sample_bytes(sample: &IMFSample) -> Result<Bytes> {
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

/// Collect the parameter sets (H.264 SPS/PPS, HEVC VPS/SPS/PPS) or AV1 sequence header from
/// a keyframe so the output file gets a proper decoder configuration.
fn extract_parameter_sets(keyframe: &[u8], codec: VideoCodec) -> Vec<u8> {
    crate::bitstream::extract_sequence_header(keyframe, codec)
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
    trim_clip_with_mix(input, output, start_secs, end_secs, container, None)
}

/// Inspect every audio track in `path`: compute waveform peak bins for visualization and
/// extract fast-start single-track `.m4a` preview files into `preview_dir` for synchronized
/// multi-track solo/mute/volume playback.
pub fn analyze_clip_audio(
    path: &Path,
    preview_dir: &Path,
    cache_key: &str,
    num_bins: usize,
) -> Result<ClipAudioAnalysis> {
    let bins = num_bins.clamp(32, 1024);
    let duration_secs = probe_duration_secs(path).unwrap_or(0.0).max(0.01);
    let container_names = read_container_audio_track_names(path);
    std::fs::create_dir_all(preview_dir)?;

    // Pass 1: Demux compressed AAC packets (no decoding) to write tiny audio-only .m4a files.
    let mut track_meta: Vec<(AudioTrackInfo, bool)>; // (info, is_aac)
    let mut track_preview_paths: Vec<Option<String>> = Vec::new();
    let mut base_pts: i64 = 0;

    {
        let reader = open_reader(path)?;
        let audio_map = canonical_audio_track_map(&reader);
        let mut track_slots: Vec<Option<(AudioTrackInfo, bool)>> = vec![None; audio_map.len()];
        let mut kinds: Vec<StreamKind> = Vec::new();
        let mut has_video = false;
        unsafe {
            for idx in 0u32.. {
                let Ok(mt) = reader.GetNativeMediaType(idx, 0) else {
                    break;
                };
                let major = mt.GetGUID(&MF_MT_MAJOR_TYPE).unwrap_or_default();
                let subtype = mt.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default();
                let kind = if major == MFMediaType_Video && !has_video {
                    has_video = true;
                    StreamKind::Video
                } else if major == MFMediaType_Audio {
                    if let Some(&n) = audio_map.get(&idx) {
                        let is_aac =
                            subtype == MFAudioFormat_AAC || is_fourcc(subtype.data1, b"mp4a");
                        track_slots[n] = Some((
                            AudioTrackInfo {
                                id: format!("track-{n}"),
                                name: String::new(),
                                user_data: blob(&mt, &MF_MT_USER_DATA),
                                sample_rate: mt
                                    .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                                    .unwrap_or(48_000),
                                channels: mt.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2),
                                avg_bytes_per_sec: mt
                                    .GetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND)
                                    .unwrap_or(24_000),
                            },
                            is_aac,
                        ));
                        StreamKind::Audio(n)
                    } else {
                        StreamKind::Ignored
                    }
                } else {
                    StreamKind::Ignored
                };
                let selected = !matches!(kind, StreamKind::Ignored);
                reader
                    .SetStreamSelection(idx, selected)
                    .map_err(map("Select stream for audio inspect"))?;
                if selected {
                    let _ = reader.SetCurrentMediaType(idx, None, &mt);
                }
                kinds.push(kind);
            }
        }

        track_meta = track_slots.into_iter().flatten().collect();
        let total = track_meta.len();
        for (i, (info, _)) in track_meta.iter_mut().enumerate() {
            info.name = resolved_track_name(&container_names, i, total);
        }

        if total == 0 {
            return Ok(ClipAudioAnalysis {
                duration_secs,
                tracks: Vec::new(),
            });
        }

        let m4a_targets: Vec<std::path::PathBuf> = (0..total)
            .map(|i| preview_dir.join(format!("{cache_key}_t{i}.m4a")))
            .collect();
        let need_any_aac_remux = track_meta
            .iter()
            .enumerate()
            .any(|(i, (_, is_aac))| *is_aac && !m4a_targets[i].exists());

        if need_any_aac_remux {
            let mut aac_packets: Vec<Vec<EncodedAudioPacket>> = vec![Vec::new(); total];
            let mut seen_video_pts = false;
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
                        .map_err(map("Read audio stream packets"))?;
                }
                if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    break;
                }
                let ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
                if let Some(sample) = sample {
                    let pts = unsafe { sample.GetSampleTime() }.unwrap_or(ts);
                    let dur = unsafe { sample.GetSampleDuration() }.unwrap_or(0);
                    match kinds.get(actual as usize) {
                        Some(StreamKind::Video) => {
                            if !seen_video_pts {
                                base_pts = pts;
                                seen_video_pts = true;
                                // We only needed the first video PTS; deselect video stream to go fast.
                                let _ = unsafe { reader.SetStreamSelection(actual, false) };
                                if let Some(k) = kinds.get_mut(actual as usize) {
                                    *k = StreamKind::Ignored;
                                }
                            }
                        }
                        Some(StreamKind::Audio(t)) => {
                            if track_meta[*t].1 && !m4a_targets[*t].exists() {
                                if let Ok(data) = sample_bytes(&sample) {
                                    aac_packets[*t].push(EncodedAudioPacket {
                                        track_index: *t,
                                        pts_100ns: pts,
                                        duration_100ns: dur,
                                        data,
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if ended {
                    if let Some(k) = kinds.get_mut(actual as usize) {
                        *k = StreamKind::Ignored;
                    }
                }
                if kinds.iter().all(|k| matches!(k, StreamKind::Ignored)) {
                    break;
                }
            }

            for (i, ((info, is_aac), packets)) in
                track_meta.iter().zip(aac_packets.into_iter()).enumerate()
            {
                if *is_aac && !m4a_targets[i].exists() && !packets.is_empty() {
                    let track = ReplayAudioTrack {
                        info: info.clone(),
                        packets,
                    };
                    if let Err(e) =
                        crate::mp4_writer::write_audio_only_mp4(&track, base_pts, &m4a_targets[i])
                    {
                        tracing::warn!("Failed writing preview m4a for track {i}: {e}");
                    }
                }
            }
        }

        for target in &m4a_targets {
            track_preview_paths.push(if target.exists() {
                Some(target.to_string_lossy().to_string())
            } else {
                None
            });
        }
    }

    // Pass 2: Decode every audio track to 16-bit PCM to compute waveform peak buckets
    // (and synthesize an .m4a preview fallback for any non-AAC track).
    let total = track_meta.len();
    let mut peaks: Vec<Vec<f32>> = vec![vec![0.0f32; bins]; total];
    let mut fallback_encoders: Vec<Option<(AacAudioEncoder, Vec<EncodedAudioPacket>, u32, u32)>> =
        (0..total)
            .map(|i| {
                if track_preview_paths[i].is_none() {
                    AacAudioEncoder::new()
                        .ok()
                        .map(|enc| (enc, Vec::new(), 48_000, 2))
                } else {
                    None
                }
            })
            .collect();

    {
        let reader = open_reader(path)?;
        let audio_map = canonical_audio_track_map(&reader);
        let mut stream_to_track: Vec<Option<(usize, u32, u32)>> = Vec::new();
        unsafe {
            for idx in 0u32.. {
                let Ok(mt) = reader.GetNativeMediaType(idx, 0) else {
                    break;
                };
                let major = mt.GetGUID(&MF_MT_MAJOR_TYPE).unwrap_or_default();
                if major == MFMediaType_Audio {
                    if let Some(&track_i) = audio_map.get(&idx).filter(|&&ti| ti < total) {
                        let pcm_type = MFCreateMediaType().map_err(map("Create PCM type"))?;
                        pcm_type
                            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                            .map_err(map("Set PCM major"))?;
                        pcm_type
                            .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                            .map_err(map("Set PCM subtype"))?;
                        pcm_type
                            .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                            .map_err(map("Set PCM bits"))?;
                        if reader.SetStreamSelection(idx, true).is_ok()
                            && reader.SetCurrentMediaType(idx, None, &pcm_type).is_ok()
                        {
                            let actual_mt = reader.GetCurrentMediaType(idx).unwrap_or(pcm_type);
                            let sr = actual_mt
                                .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                                .unwrap_or(48_000)
                                .max(1);
                            let ch = actual_mt
                                .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
                                .unwrap_or(2)
                                .max(1);
                            if let Some((_, _, enc_sr, enc_ch)) = fallback_encoders[track_i].as_mut()
                            {
                                *enc_sr = sr;
                                *enc_ch = ch;
                            }
                            stream_to_track.push(Some((track_i, sr, ch)));
                        } else {
                            let _ = reader.SetStreamSelection(idx, false);
                            stream_to_track.push(None);
                        }
                    } else {
                        let _ = reader.SetStreamSelection(idx, false);
                        stream_to_track.push(None);
                    }
                } else {
                    let _ = reader.SetStreamSelection(idx, false);
                    stream_to_track.push(None);
                }
            }
        }

        let dur_hns = (duration_secs * HNS_PER_SEC as f64).max(1.0);
        let mut active_streams = stream_to_track.iter().filter(|x| x.is_some()).count();

        while active_streams > 0 {
            let mut actual = 0u32;
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            unsafe {
                if reader
                    .ReadSample(
                        MF_SOURCE_READER_ALL_STREAMS.0 as u32,
                        0,
                        Some(&mut actual),
                        Some(&mut flags),
                        Some(&mut ts),
                        Some(&mut sample),
                    )
                    .is_err()
                {
                    break;
                }
            }
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                break;
            }
            let ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            if let (Some(sample), Some(Some((track_i, sr, ch)))) =
                (sample, stream_to_track.get(actual as usize))
            {
                let pts = unsafe { sample.GetSampleTime() }.unwrap_or(ts);
                if let Ok(raw) = sample_bytes(&sample) {
                    let samples_i16 = raw.len() / 2;
                    let ch_u = *ch as usize;
                    let frames = samples_i16 / ch_u.max(1);
                    if frames > 0 {
                        let frame_hns = (HNS_PER_SEC as f64) / (*sr as f64);
                        let track_peaks = &mut peaks[*track_i];
                        // Compute per-bin peak across all channels in this decoded PCM buffer.
                        for f in 0..frames {
                            let sample_hns = (pts - base_pts) as f64 + (f as f64) * frame_hns;
                            if sample_hns < 0.0 {
                                continue;
                            }
                            let bin = ((sample_hns / dur_hns) * (bins as f64)) as usize;
                            if bin >= bins {
                                continue;
                            }
                            let mut peak = 0i32;
                            for c in 0..ch_u {
                                let off = (f * ch_u + c) * 2;
                                let s = i16::from_le_bytes([raw[off], raw[off + 1]]) as i32;
                                peak = peak.max(s.abs());
                            }
                            let norm = (peak as f32) / 32768.0;
                            if norm > track_peaks[bin] {
                                track_peaks[bin] = norm;
                            }
                        }

                        if let Some((enc, pkts, enc_sr, enc_ch)) =
                            fallback_encoders[*track_i].as_mut()
                        {
                            let stereo_48k = resample_pcm_to_48k_stereo(&raw, *enc_sr, *enc_ch);
                            if let Ok(out) = enc.encode_pcm_i16(&stereo_48k, pts) {
                                pkts.extend(out);
                            }
                        }
                    }
                }
            }
            if ended {
                if let Some(slot) = stream_to_track.get_mut(actual as usize) {
                    if slot.take().is_some() {
                        active_streams = active_streams.saturating_sub(1);
                    }
                }
            }
        }
    }

    for (i, slot) in fallback_encoders.into_iter().enumerate() {
        if let Some((mut enc, mut pkts, _, _)) = slot {
            if let Ok(tail) = enc.drain() {
                pkts.extend(tail);
            }
            if !pkts.is_empty() {
                let target = preview_dir.join(format!("{cache_key}_t{i}.m4a"));
                let track = ReplayAudioTrack {
                    info: AudioTrackInfo {
                        id: format!("track-{i}"),
                        name: track_meta[i].0.name.clone(),
                        user_data: enc.user_data().to_vec(),
                        sample_rate: 48_000,
                        channels: 2,
                        avg_bytes_per_sec: enc.avg_bytes_per_sec(),
                    },
                    packets: pkts,
                };
                if crate::mp4_writer::write_audio_only_mp4(&track, base_pts, &target).is_ok() {
                    track_preview_paths[i] = Some(target.to_string_lossy().to_string());
                }
            }
        }
    }

    let tracks = track_meta
        .into_iter()
        .enumerate()
        .map(|(i, (info, _))| {
            let is_master = i == 0
                && (total > 1
                    || info.name.eq_ignore_ascii_case("Master")
                    || info.name.eq_ignore_ascii_case("Mix"));
            ClipAudioTrackAnalysis {
                index: i,
                name: info.name,
                sample_rate: info.sample_rate,
                channels: info.channels,
                is_master,
                peaks: std::mem::take(&mut peaks[i]),
                preview_path: track_preview_paths[i].clone(),
            }
        })
        .collect();

    Ok(ClipAudioAnalysis {
        duration_secs,
        tracks,
    })
}

/// Convert interleaved 16-bit PCM at `(src_rate, src_channels)` to 48 kHz stereo `i16`.
pub(crate) fn resample_pcm_to_48k_stereo(raw: &[u8], src_rate: u32, src_channels: u32) -> Vec<i16> {
    let ch = src_channels.max(1) as usize;
    let src_frames = raw.len() / (2 * ch);
    if src_frames == 0 {
        return Vec::new();
    }
    let read_lr = |f: usize| -> (f32, f32) {
        let base = f * ch * 2;
        let l = i16::from_le_bytes([raw[base], raw[base + 1]]) as f32;
        let r = if ch >= 2 {
            i16::from_le_bytes([raw[base + 2], raw[base + 3]]) as f32
        } else {
            l
        };
        (l, r)
    };
    if src_rate == 48_000 {
        let mut out = Vec::with_capacity(src_frames * 2);
        for f in 0..src_frames {
            let (l, r) = read_lr(f);
            out.push(l.clamp(-32768.0, 32767.0) as i16);
            out.push(r.clamp(-32768.0, 32767.0) as i16);
        }
        return out;
    }
    let dst_frames = (((src_frames as u64) * 48_000) / (src_rate.max(1) as u64)).max(1) as usize;
    let mut out = Vec::with_capacity(dst_frames * 2);
    let ratio = (src_frames as f64) / (dst_frames as f64);
    for d in 0..dst_frames {
        let pos = (d as f64) * ratio;
        let i0 = (pos.floor() as usize).min(src_frames - 1);
        let i1 = (i0 + 1).min(src_frames - 1);
        let frac = (pos - (i0 as f64)) as f32;
        let (l0, r0) = read_lr(i0);
        let (l1, r1) = read_lr(i1);
        let l = l0 + (l1 - l0) * frac;
        let r = r0 + (r1 - r0) * frac;
        out.push(l.clamp(-32768.0, 32767.0) as i16);
        out.push(r.clamp(-32768.0, 32767.0) as i16);
    }
    out
}

/// Decode active audio tracks over `[start_pts, end_pts]` from `input`, apply each track's
/// effective gain (honoring Solo/Mute/Volume), mix to 48 kHz stereo PCM, and encode as AAC.
fn render_mixed_master_track(
    input: &Path,
    start_pts: i64,
    end_pts: i64,
    total_tracks: usize,
    specs: &[AudioTrackMixSpec],
    master_name: String,
) -> Result<ReplayAudioTrack> {
    let any_solo = specs.iter().any(|s| s.solo);
    let mut gains = vec![1.0f32; total_tracks];
    for t in 0..total_tracks {
        if let Some(spec) = specs.iter().find(|s| s.track_index == t) {
            let active = if any_solo { spec.solo } else { !spec.muted };
            gains[t] = if active {
                spec.volume.clamp(0.0, 2.0)
            } else {
                0.0
            };
        } else if any_solo {
            gains[t] = 0.0;
        }
    }

    let span_hns = (end_pts - start_pts).max(100_000);
    let total_frames = (((span_hns as f64) / (HNS_PER_SEC as f64)) * 48_000.0).ceil() as usize;
    let mut mix_buf = vec![0.0f32; total_frames * 2];

    if gains.iter().any(|&g| g > 0.0001) {
        let reader = open_reader(input)?;
        let audio_map = canonical_audio_track_map(&reader);
        let mut stream_to_track: Vec<Option<(usize, u32, u32)>> = Vec::new();
        unsafe {
            for idx in 0u32.. {
                let Ok(mt) = reader.GetNativeMediaType(idx, 0) else {
                    break;
                };
                let major = mt.GetGUID(&MF_MT_MAJOR_TYPE).unwrap_or_default();
                if major == MFMediaType_Audio {
                    if let Some(&track_i) = audio_map.get(&idx).filter(|&&ti| ti < total_tracks) {
                        let want = gains[track_i] > 0.0001;
                        if want {
                            let pcm_type =
                                MFCreateMediaType().map_err(map("Create mix PCM type"))?;
                            pcm_type
                                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                                .map_err(map("Set mix PCM major"))?;
                            pcm_type
                                .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                                .map_err(map("Set mix PCM subtype"))?;
                            pcm_type
                                .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                                .map_err(map("Set mix PCM bits"))?;
                            reader
                                .SetStreamSelection(idx, true)
                                .map_err(map("Select audio for mix"))?;
                            reader
                                .SetCurrentMediaType(idx, None, &pcm_type)
                                .map_err(map("Set audio PCM output for mix"))?;
                            let actual_mt = reader.GetCurrentMediaType(idx).unwrap_or(pcm_type);
                            let sr = actual_mt
                                .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                                .unwrap_or(48_000)
                                .max(1);
                            let ch = actual_mt
                                .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
                                .unwrap_or(2)
                                .max(1);
                            stream_to_track.push(Some((track_i, sr, ch)));
                        } else {
                            let _ = reader.SetStreamSelection(idx, false);
                            stream_to_track.push(None);
                        }
                    } else {
                        let _ = reader.SetStreamSelection(idx, false);
                        stream_to_track.push(None);
                    }
                } else {
                    let _ = reader.SetStreamSelection(idx, false);
                    stream_to_track.push(None);
                }
            }
        }

        if start_pts > 2 * HNS_PER_SEC {
            let seek_pos = PROPVARIANT::from((start_pts - HNS_PER_SEC).max(0));
            let _ = unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &seek_pos) };
        }

        let mut active_streams = stream_to_track.iter().filter(|x| x.is_some()).count();
        while active_streams > 0 {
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
                    .map_err(map("Read audio sample for mix"))?;
            }
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(KloppingError::Encoder("Audio stream read error while mixing.".into()));
            }
            let ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            let mut past_end = false;
            if let (Some(sample), Some(Some((track_i, sr, ch)))) =
                (sample, stream_to_track.get(actual as usize))
            {
                let pts = unsafe { sample.GetSampleTime() }.unwrap_or(ts);
                if pts > end_pts {
                    past_end = true;
                } else {
                    let raw = sample_bytes(&sample)?;
                    let stereo = resample_pcm_to_48k_stereo(&raw, *sr, *ch);
                    let frames = stereo.len() / 2;
                    let gain = gains[*track_i];
                    let start_frame_i64 =
                        (((pts - start_pts) as f64 / HNS_PER_SEC as f64) * 48_000.0).round() as i64;
                    for f in 0..frames {
                        let dst_f = start_frame_i64 + f as i64;
                        if dst_f < 0 {
                            continue;
                        }
                        let dst_u = dst_f as usize;
                        if dst_u >= total_frames {
                            break;
                        }
                        mix_buf[dst_u * 2] += (stereo[f * 2] as f32 / 32768.0) * gain;
                        mix_buf[dst_u * 2 + 1] += (stereo[f * 2 + 1] as f32 / 32768.0) * gain;
                    }
                }
            }
            if ended || past_end {
                if let Some(slot) = stream_to_track.get_mut(actual as usize) {
                    if slot.take().is_some() {
                        active_streams = active_streams.saturating_sub(1);
                    }
                }
            }
        }
    }

    let mut encoder = AacAudioEncoder::new()?;
    let chunk_frames = 480usize; // 10ms @ 48 kHz
    let mut pcm_chunk = Vec::with_capacity(chunk_frames * 2);
    let mut packets = Vec::new();
    let mut frame_cursor = 0usize;
    while frame_cursor < total_frames {
        let take = (total_frames - frame_cursor).min(chunk_frames);
        pcm_chunk.clear();
        for f in frame_cursor..frame_cursor + take {
            let l = (mix_buf[f * 2].clamp(-1.0, 1.0) * 32767.0).round() as i16;
            let r = (mix_buf[f * 2 + 1].clamp(-1.0, 1.0) * 32767.0).round() as i16;
            pcm_chunk.push(l);
            pcm_chunk.push(r);
        }
        let pts = start_pts + ((frame_cursor as i64) * HNS_PER_SEC) / 48_000;
        packets.extend(encoder.encode_pcm_i16(&pcm_chunk, pts)?);
        frame_cursor += take;
    }
    packets.extend(encoder.drain()?);
    for p in &mut packets {
        p.track_index = 0;
    }

    Ok(ReplayAudioTrack {
        info: AudioTrackInfo {
            id: "master".into(),
            name: master_name,
            user_data: encoder.user_data().to_vec(),
            sample_rate: 48_000,
            channels: 2,
            avg_bytes_per_sec: encoder.avg_bytes_per_sec(),
        },
        packets,
    })
}

/// Keyframe-aligned cut of `[start_secs, end_secs]` from `input` into `output`.
///
/// Video is always copied losslessly without re-encoding. When `mix` is `None`, all audio
/// tracks are copied losslessly too; when `mix` is `Some`, Track 0 (`Master`) is rebuilt
/// with the requested solo/mute/volume mix while separate source tracks (Tracks 1..N) are
/// preserved intact for future editing.
pub fn trim_clip_with_mix(
    input: &Path,
    output: &Path,
    start_secs: f64,
    end_secs: f64,
    container: VideoContainer,
    mix: Option<&[AudioTrackMixSpec]>,
) -> Result<f64> {
    if !(end_secs > start_secs) || start_secs < 0.0 {
        return Err(KloppingError::Config(
            "Trim end must be after trim start.".into(),
        ));
    }
    let start_hns = (start_secs * HNS_PER_SEC as f64) as i64;
    let end_hns = (end_secs * HNS_PER_SEC as f64) as i64;
    let container_names = read_container_audio_track_names(input);

    let reader = open_reader(input)?;
    let audio_map = canonical_audio_track_map(&reader);
    let mut kinds: Vec<StreamKind> = Vec::new();
    let mut header: Option<StreamHeaderInfo> = None;
    let mut audio_slots: Vec<Option<AudioTrackInfo>> = vec![None; audio_map.len()];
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
                    if alt_sub == MFVideoFormat_H264
                        || alt_sub == MFVideoFormat_HEVC
                        || alt_sub == MFVideoFormat_AV1
                    {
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
                } else if subtype == MFVideoFormat_AV1 || is_fourcc(tag, b"av01") {
                    // AV1 samples are OBUs in every container: no conversion needed.
                    VideoCodec::Av1
                } else if is_fourcc(tag, b"avc1") || is_fourcc(tag, b"avc3") {
                    length_prefixed_video = true;
                    VideoCodec::H264
                } else if is_fourcc(tag, b"hvc1") || is_fourcc(tag, b"hev1") {
                    length_prefixed_video = true;
                    VideoCodec::Hevc
                } else {
                    return Err(KloppingError::Encoder(format!(
                        "Unsupported video codec in clip (expected H.264, HEVC or AV1, got {subtype:?})."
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
                if let Some(&n) = audio_map.get(&idx) {
                    audio_slots[n] = Some(AudioTrackInfo {
                        id: format!("track-{n}"),
                        name: format!("Audio {}", n + 1),
                        user_data: blob(&mt, &MF_MT_USER_DATA),
                        sample_rate: mt
                            .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                            .unwrap_or(48_000),
                        channels: mt.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2),
                        avg_bytes_per_sec: mt
                            .GetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND)
                            .unwrap_or(24_000),
                    });
                    StreamKind::Audio(n)
                } else {
                    StreamKind::Ignored
                }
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

    let mut audio_infos: Vec<AudioTrackInfo> = audio_slots.into_iter().flatten().collect();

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

    let total_audio = audio_infos.len();
    for (i, info) in audio_infos.iter_mut().enumerate() {
        info.name = resolved_track_name(&container_names, i, total_audio);
    }

    let mut audio_tracks: Vec<ReplayAudioTrack> = audio_infos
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
        .collect();

    // Release the source reader before optional mix decode / writing output.
    drop(reader);

    if let Some(specs) = mix {
        if !audio_tracks.is_empty() {
            let master_name = if audio_tracks.len() > 1 {
                "Master".to_string()
            } else {
                audio_tracks[0].info.name.clone()
            };
            let mixed_master = render_mixed_master_track(
                input,
                start_pts,
                last_pts,
                audio_tracks.len(),
                specs,
                master_name,
            )?;
            let mut next_tracks = Vec::with_capacity(audio_tracks.len());
            next_tracks.push(mixed_master);
            // Keep original separate source tracks (Tracks 1..N) intact for future editing.
            for (new_idx, mut track) in audio_tracks.into_iter().skip(1).enumerate() {
                if !track.packets.is_empty() {
                    let ti = new_idx + 1;
                    for pkt in &mut track.packets {
                        pkt.track_index = ti;
                    }
                    next_tracks.push(track);
                }
            }
            audio_tracks = next_tracks;
        }
    } else {
        audio_tracks.retain(|t| !t.packets.is_empty());
    }
    header.audio_tracks = audio_tracks.iter().map(|t| t.info.clone()).collect();

    let duration_secs = (last_pts - start_pts).max(0) as f64 / HNS_PER_SEC as f64;
    let snapshot = ReplaySnapshot {
        header,
        start_pts_100ns: start_pts,
        duration_secs,
        video_packets: video,
        audio_tracks,
    };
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

    #[test]
    fn analyzes_multitrack_audio_and_trims_with_mix_preserving_source_tracks() {
        let mut aac = AacAudioEncoder::new().expect("AAC encoder should init");
        // Track 0 (Master): quiet tone, Track 1 (Desktop): loud 440Hz tone, Track 2 (Mic): silence
        let mut t1_pkts = Vec::new();
        let mut t2_pkts = Vec::new();
        let mut tone_440 = Vec::with_capacity(480 * 2);
        for s in 0..480 {
            let v = ((s as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 14000.0) as i16;
            tone_440.push(v);
            tone_440.push(v);
        }
        let silence = vec![0i16; 480 * 2];
        let mut aac_desk = AacAudioEncoder::new().expect("AAC encoder 2");
        let mut aac_mic = AacAudioEncoder::new().expect("AAC encoder 3");
        let mut t0_pkts = Vec::new();
        for i in 0..120i64 {
            let pts = i * 100_000;
            t0_pkts.extend(aac.encode_pcm_i16(&tone_440, pts).unwrap());
            t1_pkts.extend(aac_desk.encode_pcm_i16(&tone_440, pts).unwrap());
            t2_pkts.extend(aac_mic.encode_pcm_i16(&silence, pts).unwrap());
        }
        t0_pkts.extend(aac.drain().unwrap());
        t1_pkts.extend(aac_desk.drain().unwrap());
        t2_pkts.extend(aac_mic.drain().unwrap());
        for p in &mut t1_pkts {
            p.track_index = 1;
        }
        for p in &mut t2_pkts {
            p.track_index = 2;
        }

        let mut snap = synthetic_snapshot();
        snap.duration_secs = 1.2;
        snap.video_packets.truncate(36);
        let mk_info = |id: &str, name: &str| AudioTrackInfo {
            id: id.into(),
            name: name.into(),
            user_data: aac.user_data().to_vec(),
            sample_rate: 48_000,
            channels: 2,
            avg_bytes_per_sec: aac.avg_bytes_per_sec(),
        };
        let i0 = mk_info("master", "Master");
        let i1 = mk_info("desk", "Desktop Audio");
        let i2 = mk_info("mic", "Microphone");
        snap.header.audio_tracks = vec![i0.clone(), i1.clone(), i2.clone()];
        snap.audio_tracks = vec![
            ReplayAudioTrack { info: i0, packets: t0_pkts },
            ReplayAudioTrack { info: i1, packets: t1_pkts },
            ReplayAudioTrack { info: i2, packets: t2_pkts },
        ];

        let dir = std::env::temp_dir().join(format!("klopping-audio-mix-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        for (ext, container) in [
            ("mp4", VideoContainer::Mp4),
            ("mov", VideoContainer::Mov),
            ("mkv", VideoContainer::Mkv),
        ] {
            let src = dir.join(format!("multi.{ext}"));
            crate::write_replay_clip(&snap, &src, container).unwrap();

            // Track names round-trip from container headers.
            let names = read_container_audio_track_names(&src);
            assert_eq!(
                names,
                vec!["Master", "Desktop Audio", "Microphone"],
                "{ext} track names"
            );

            // Audio analysis extracts all 3 tracks in canonical container order:
            // Track 0 (Master): loud, Track 1 (Desktop Audio): loud, Track 2 (Microphone): silent.
            let preview_dir = dir.join(format!("previews_{ext}"));
            let analysis = analyze_clip_audio(&src, &preview_dir, "testkey", 64)
                .expect("analyze audio");
            assert_eq!(analysis.tracks.len(), 3, "{ext} track count");
            assert_eq!(analysis.tracks[0].name, "Master", "{ext} track 0 name");
            assert!(analysis.tracks[0].is_master);
            assert!(
                analysis.tracks[0].peaks.iter().any(|&p| p > 0.2),
                "{ext}: Master track should contain the loud tone"
            );
            assert_eq!(analysis.tracks[1].name, "Desktop Audio", "{ext} track 1 name");
            assert!(
                analysis.tracks[1].peaks.iter().any(|&p| p > 0.2),
                "{ext}: Desktop Audio track should contain the loud tone"
            );
            assert!(analysis.tracks[1].preview_path.as_ref().is_some_and(|p| Path::new(p).exists()));
            assert_eq!(analysis.tracks[2].name, "Microphone", "{ext} track 2 name");
            let mic_max = analysis.tracks[2]
                .peaks
                .iter()
                .copied()
                .fold(0.0f32, f32::max);
            assert!(
                mic_max < 0.01,
                "{ext}: Microphone track must stay silent (no desktop/master bleed), got peak {mic_max}"
            );

            // Verify the extracted .m4a preview for Track 2 (Microphone) is itself silent.
            let mic_preview = Path::new(analysis.tracks[2].preview_path.as_ref().unwrap());
            let mic_preview_analysis =
                analyze_clip_audio(mic_preview, &preview_dir, "micpreview", 32)
                    .expect("analyze mic preview");
            let mic_preview_max = mic_preview_analysis.tracks[0]
                .peaks
                .iter()
                .copied()
                .fold(0.0f32, f32::max);
            assert!(
                mic_preview_max < 0.01,
                "{ext}: Microphone .m4a preview must be silent, got peak {mic_preview_max}"
            );

            // Mixed trim soloing the silent Microphone track must produce a silent Master track
            // while keeping Desktop Audio loud and Microphone silent.
            let mixed_out = dir.join(format!("mixed.{ext}"));
            let specs = vec![
                AudioTrackMixSpec { track_index: 0, volume: 1.0, muted: true, solo: false },
                AudioTrackMixSpec { track_index: 1, volume: 1.0, muted: false, solo: false },
                AudioTrackMixSpec { track_index: 2, volume: 1.0, muted: false, solo: true },
            ];
            let written =
                trim_clip_with_mix(&src, &mixed_out, 0.0, 1.0, container, Some(&specs))
                    .expect("mixed trim");
            assert!(written > 0.5);
            let out_names = read_container_audio_track_names(&mixed_out);
            assert_eq!(out_names, vec!["Master", "Desktop Audio", "Microphone"]);

            let mixed_analysis =
                analyze_clip_audio(&mixed_out, &preview_dir, "mixedkey", 32)
                    .expect("analyze mixed");
            let mixed_master_max = mixed_analysis.tracks[0]
                .peaks
                .iter()
                .copied()
                .fold(0.0f32, f32::max);
            let mixed_desk_max = mixed_analysis.tracks[1]
                .peaks
                .iter()
                .copied()
                .fold(0.0f32, f32::max);
            let mixed_mic_max = mixed_analysis.tracks[2]
                .peaks
                .iter()
                .copied()
                .fold(0.0f32, f32::max);
            assert!(
                mixed_master_max < 0.01,
                "{ext}: Mixed Master (with silent Mic soloed) must be silent, got {mixed_master_max}"
            );
            assert!(
                mixed_desk_max > 0.2,
                "{ext}: Preserved Desktop Audio track must remain loud, got {mixed_desk_max}"
            );
            assert!(
                mixed_mic_max < 0.01,
                "{ext}: Preserved Microphone track must remain silent, got {mixed_mic_max}"
            );
        }

        std::fs::remove_dir_all(dir).ok();
    }
}
