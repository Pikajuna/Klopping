use crate::mf_encoder::init_media_foundation;
use crate::replay_buffer::ReplaySnapshot;
use klopping_core::config::{VideoCodec, VideoContainer};
use klopping_core::{KloppingError, Result};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFByteStream, IMFMediaType, IMFSinkWriter, MFAudioFormat_AAC,
    MFCreateAttributes, MFCreateFile, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL, MFMediaType_Audio, MFMediaType_Video, MFNominalRange_16_235,
    MFSampleExtension_CleanPoint, MFTranscodeContainerType_MPEG4, MFVideoFormat_H264,
    MFVideoFormat_HEVC, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
    MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, MF_ACCESSMODE_READWRITE, MF_FILEFLAGS_NONE,
    MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, MF_MT_AAC_PAYLOAD_TYPE,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_USER_DATA, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_OPENMODE_DELETE_IF_EXIST,
    MF_SINK_WRITER_DISABLE_THROTTLING, MF_TRANSCODE_CONTAINERTYPE,
};

fn pack_u64(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

/// Fast-start MP4 remuxer that writes already-encoded H.264/HEVC + AAC packets from a
/// `ReplaySnapshot` directly to disk via `IMFSinkWriter` with zero re-encoding.
///
/// NOTE: We intentionally do NOT set `MF_MPEG4SINK_MOOV_BEFORE_MDAT` on `IMFSinkWriter`
/// because Windows 11's Media Foundation MPEG-4 sink has a bug on files > 1 MiB where it
/// shifts `mdat` forward by an extra 1 MiB block without updating `stco` offsets, producing
/// a corrupt MP4. Instead, MF writes a clean standard `ftyp + mdat + moov` file and we
/// relocate `moov` ahead of `mdat` in pure Rust (updating `stco`/`co64` offsets cleanly)
/// before atomically renaming to `output_path`.
pub fn write_replay_mp4(snapshot: &ReplaySnapshot, output_path: &Path) -> Result<()> {
    write_replay_isobmff(snapshot, output_path, VideoContainer::Mp4)
}

/// Fast-start QuickTime `.mov` remuxer using the same zero-reencode pipeline with QuickTime `qt  ` brand.
pub fn write_replay_mov(snapshot: &ReplaySnapshot, output_path: &Path) -> Result<()> {
    write_replay_isobmff(snapshot, output_path, VideoContainer::Mov)
}

fn write_replay_isobmff(
    snapshot: &ReplaySnapshot,
    output_path: &Path,
    container: VideoContainer,
) -> Result<()> {
    init_media_foundation()?;

    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let raw_tmp = output_path.with_extension("raw.tmp");
    let fast_tmp = output_path.with_extension("fast.tmp");

    let write_res = write_to_path_rw(snapshot, &raw_tmp);
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&raw_tmp);
        return Err(err);
    }

    let fast_res = relocate_moov_before_mdat(&raw_tmp, &fast_tmp, container == VideoContainer::Mov);
    let _ = std::fs::remove_file(&raw_tmp);
    if let Err(err) = fast_res {
        let _ = std::fs::remove_file(&fast_tmp);
        return Err(err);
    }

    if output_path.exists() {
        let _ = std::fs::remove_file(output_path);
    }
    std::fs::rename(&fast_tmp, output_path)?;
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
        // Never block WriteSample on MF's real-time pacing/throttling when remuxing a full replay buffer.
        let _ = attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1);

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
        let _ = v_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
        let _ = v_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
        let _ = v_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
        let _ = v_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
        if !h.video_seq_header.is_empty() {
            let _ = v_type.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &h.video_seq_header);
        }

        let video_stream_idx = writer
            .AddStream(&v_type)
            .map_err(|e| map_step("AddStream(video)", e))?;
        writer
            .SetInputMediaType(video_stream_idx, &v_type, None)
            .map_err(|e| map_step("SetInputMediaType(video)", e))?;

        // Audio streams (one independent compressed AAC track per enabled audio source)
        let mut audio_stream_indices: Vec<u32> = Vec::with_capacity(snapshot.audio_tracks.len());
        for (track_num, track) in snapshot.audio_tracks.iter().enumerate() {
            let info = &track.info;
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
                .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, info.sample_rate)
                .map_err(|e| map_step("AudioType.SampleRate", e))?;
            a_type
                .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, info.channels)
                .map_err(|e| map_step("AudioType.Channels", e))?;
            a_type
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, info.avg_bytes_per_sec)
                .map_err(|e| map_step("AudioType.AvgBytes", e))?;
            a_type
                .SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)
                .map_err(|e| map_step("AudioType.PayloadType", e))?;
            a_type
                .SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)
                .map_err(|e| map_step("AudioType.Profile", e))?;
            if !info.user_data.is_empty() {
                let _ = a_type.SetBlob(&MF_MT_USER_DATA, &info.user_data);
            }

            let idx = writer
                .AddStream(&a_type)
                .map_err(|e| map_step(&format!("AddStream(audio #{track_num})"), e))?;
            writer
                .SetInputMediaType(idx, &a_type, None)
                .map_err(|e| map_step(&format!("SetInputMediaType(audio #{track_num})"), e))?;
            audio_stream_indices.push(idx);
        }

        writer
            .BeginWriting()
            .map_err(|e| map_step("BeginWriting", e))?;

        let base_pts = snapshot.start_pts_100ns;
        let mut v_idx = 0usize;
        let mut a_indices = vec![0usize; snapshot.audio_tracks.len()];
        let mut last_v_pts: i64 = -1;
        let mut last_a_pts = vec![-1i64; snapshot.audio_tracks.len()];
        let mut v_eos_sent = false;
        let mut a_eos_sent = vec![false; snapshot.audio_tracks.len()];

        // Interleave video and all audio tracks in timestamp order for optimal MP4 chunk layout
        loop {
            enum NextStream {
                Video(i64),
                Audio(usize, i64),
            }

            let mut next: Option<NextStream> = snapshot
                .video_packets
                .get(v_idx)
                .map(|v| NextStream::Video(v.pts_100ns));

            for (t, track) in snapshot.audio_tracks.iter().enumerate() {
                if let Some(a) = track.packets.get(a_indices[t]) {
                    let take = match next {
                        None => true,
                        Some(NextStream::Video(pts)) | Some(NextStream::Audio(_, pts)) => {
                            a.pts_100ns < pts
                        }
                    };
                    if take {
                        next = Some(NextStream::Audio(t, a.pts_100ns));
                    }
                }
            }

            match next {
                None => break,
                Some(NextStream::Video(_)) => {
                    let pkt = &snapshot.video_packets[v_idx];
                    v_idx += 1;
                    if !pkt.data.is_empty() {
                        let mut pts = (pkt.pts_100ns - base_pts).max(0);
                        if pts <= last_v_pts {
                            pts = last_v_pts + 1;
                        }
                        last_v_pts = pts;
                        let sample = build_sample(
                            &pkt.data,
                            pts,
                            pkt.duration_100ns.max(1),
                            pkt.is_keyframe,
                        )?;
                        writer
                            .WriteSample(video_stream_idx, &sample)
                            .map_err(|e| map_step("WriteSample(video)", e))?;
                    }
                    if v_idx == snapshot.video_packets.len() && !v_eos_sent {
                        let _ = writer.NotifyEndOfSegment(video_stream_idx);
                        v_eos_sent = true;
                    }
                }
                Some(NextStream::Audio(t, _)) => {
                    let pkt = &snapshot.audio_tracks[t].packets[a_indices[t]];
                    a_indices[t] += 1;
                    if !pkt.data.is_empty() {
                        let mut pts = (pkt.pts_100ns - base_pts).max(0);
                        if pts <= last_a_pts[t] {
                            pts = last_a_pts[t] + 1;
                        }
                        last_a_pts[t] = pts;
                        // Every AAC frame is a clean sync point
                        let sample = build_sample(&pkt.data, pts, pkt.duration_100ns.max(1), true)?;
                        writer
                            .WriteSample(audio_stream_indices[t], &sample)
                            .map_err(|e| map_step(&format!("WriteSample(audio #{t})"), e))?;
                    }
                    if a_indices[t] == snapshot.audio_tracks[t].packets.len() && !a_eos_sent[t] {
                        let _ = writer.NotifyEndOfSegment(audio_stream_indices[t]);
                        a_eos_sent[t] = true;
                    }
                }
            }
        }

        if !v_eos_sent {
            let _ = writer.NotifyEndOfSegment(video_stream_idx);
        }
        for (t, &idx) in audio_stream_indices.iter().enumerate() {
            if !a_eos_sent[t] {
                let _ = writer.NotifyEndOfSegment(idx);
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

#[derive(Debug, Clone, Copy)]
struct Mp4Box {
    offset: u64,
    size: u64,
    kind: [u8; 4],
}

fn read_top_level_boxes(file: &mut File, file_len: u64) -> Result<Vec<Mp4Box>> {
    file.seek(SeekFrom::Start(0))?;
    let mut boxes = Vec::new();
    let mut pos = 0u64;
    let mut hdr = [0u8; 8];

    while pos + 8 <= file_len {
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut hdr)?;
        let raw_size = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let kind = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let size = if raw_size == 1 {
            if pos + 16 > file_len {
                return Err(KloppingError::Encoder("Truncated 64-bit MP4 box header".into()));
            }
            let mut ext = [0u8; 8];
            file.read_exact(&mut ext)?;
            u64::from_be_bytes(ext)
        } else if raw_size == 0 {
            file_len - pos
        } else {
            raw_size
        };

        if size < 8 || pos.saturating_add(size) > file_len {
            return Err(KloppingError::Encoder(format!(
                "Invalid MP4 box {:?} at offset {} (size {}, file_len {})",
                String::from_utf8_lossy(&kind),
                pos,
                size,
                file_len
            )));
        }

        boxes.push(Mp4Box {
            offset: pos,
            size,
            kind,
        });
        pos += size;
    }

    if pos != file_len {
        return Err(KloppingError::Encoder(format!(
            "MP4 trailing bytes after box list ({pos} != {file_len})"
        )));
    }

    Ok(boxes)
}

/// Recursively shift all `stco` (32-bit) and `co64` (64-bit) chunk offsets inside a `moov` box
/// by `delta` bytes (positive when moving `moov` before `mdat`).
fn patch_moov_chunk_offsets(buf: &mut [u8], start: usize, end: usize, delta: i64) -> Result<()> {
    let mut pos = start;
    while pos + 8 <= end {
        let raw_size = u32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]) as usize;
        let kind = [buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]];
        let (hdr_len, size) = if raw_size == 1 {
            if pos + 16 > end {
                break;
            }
            let ext = u64::from_be_bytes(buf[pos + 8..pos + 16].try_into().unwrap()) as usize;
            (16usize, ext)
        } else if raw_size == 0 {
            (8usize, end - pos)
        } else {
            (8usize, raw_size)
        };

        if size < hdr_len || pos + size > end {
            break;
        }

        let payload_start = pos + hdr_len;
        let box_end = pos + size;

        match &kind {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                patch_moov_chunk_offsets(buf, payload_start, box_end, delta)?;
            }
            b"stco" => {
                // FullBox: 4 bytes version/flags + 4 bytes entry_count + entry_count * u32
                if payload_start + 8 <= box_end {
                    let count = u32::from_be_bytes(
                        buf[payload_start + 4..payload_start + 8].try_into().unwrap(),
                    ) as usize;
                    let table_start = payload_start + 8;
                    if table_start + count * 4 <= box_end {
                        for i in 0..count {
                            let off = table_start + i * 4;
                            let val = u32::from_be_bytes(buf[off..off + 4].try_into().unwrap()) as i64;
                            let updated = val + delta;
                            if updated < 0 || updated > u32::MAX as i64 {
                                return Err(KloppingError::Encoder(
                                    "MP4 stco chunk offset overflow while relocating moov".into(),
                                ));
                            }
                            buf[off..off + 4].copy_from_slice(&(updated as u32).to_be_bytes());
                        }
                    }
                }
            }
            b"co64" => {
                // FullBox: 4 bytes version/flags + 4 bytes entry_count + entry_count * u64
                if payload_start + 8 <= box_end {
                    let count = u32::from_be_bytes(
                        buf[payload_start + 4..payload_start + 8].try_into().unwrap(),
                    ) as usize;
                    let table_start = payload_start + 8;
                    if table_start + count * 8 <= box_end {
                        for i in 0..count {
                            let off = table_start + i * 8;
                            let val = u64::from_be_bytes(buf[off..off + 8].try_into().unwrap());
                            let updated = if delta >= 0 {
                                val.checked_add(delta as u64)
                            } else {
                                val.checked_sub((-delta) as u64)
                            }
                            .ok_or_else(|| {
                                KloppingError::Encoder(
                                    "MP4 co64 chunk offset overflow while relocating moov".into(),
                                )
                            })?;
                            buf[off..off + 8].copy_from_slice(&updated.to_be_bytes());
                        }
                    }
                }
            }
            _ => {}
        }

        pos = box_end;
    }
    Ok(())
}

fn copy_range(src: &mut File, dst: &mut File, offset: u64, mut remaining: u64) -> Result<()> {
    src.seek(SeekFrom::Start(offset))?;
    let mut chunk = vec![0u8; 256 * 1024];
    while remaining > 0 {
        let to_read = (remaining as usize).min(chunk.len());
        src.read_exact(&mut chunk[..to_read])?;
        dst.write_all(&chunk[..to_read])?;
        remaining -= to_read as u64;
    }
    Ok(())
}

/// Pure-Rust `qt-faststart`: moves `moov` ahead of `mdat` while shifting `stco`/`co64` offsets,
/// producing an immediately streamable & seekable MP4/MOV without Media Foundation's 1 MiB shift bug.
fn relocate_moov_before_mdat(src_path: &Path, dst_path: &Path, quicktime_brand: bool) -> Result<()> {
    let mut src = File::open(src_path)?;
    let file_len = src.metadata()?.len();
    let boxes = read_top_level_boxes(&mut src, file_len)?;

    let moov_idx = boxes
        .iter()
        .position(|b| &b.kind == b"moov")
        .ok_or_else(|| KloppingError::Encoder("Generated MP4 is missing moov atom".into()))?;
    let mdat_idx = boxes
        .iter()
        .position(|b| &b.kind == b"mdat")
        .ok_or_else(|| KloppingError::Encoder("Generated MP4 is missing mdat atom".into()))?;

    // QuickTime `.mov` standard ftyp box (20 bytes: size=20, 'ftyp', 'qt  ', version, 'qt  ')
    const QT_FTYP: [u8; 20] = [
        0x00, 0x00, 0x00, 0x14, b'f', b't', b'y', b'p', b'q', b't', b' ', b' ', 0x20, 0x05, 0x03,
        0x00, b'q', b't', b' ', b' ',
    ];

    let ftyp_delta: i64 = if quicktime_brand {
        let orig_ftyp_size = boxes
            .iter()
            .find(|b| &b.kind == b"ftyp")
            .map(|b| b.size as i64)
            .unwrap_or(0);
        (QT_FTYP.len() as i64) - orig_ftyp_size
    } else {
        0
    };

    if moov_idx < mdat_idx && !quicktime_brand {
        drop(src);
        std::fs::copy(src_path, dst_path)?;
        return Ok(());
    }

    let moov_box = boxes[moov_idx];
    let mut moov_bytes = vec![0u8; moov_box.size as usize];
    src.seek(SeekFrom::Start(moov_box.offset))?;
    src.read_exact(&mut moov_bytes)?;

    let moov_shift = if moov_idx > mdat_idx {
        moov_box.size as i64
    } else {
        0
    };
    let total_delta = moov_shift + ftyp_delta;
    if total_delta != 0 {
        let moov_len = moov_bytes.len();
        patch_moov_chunk_offsets(&mut moov_bytes, 0, moov_len, total_delta)?;
    }

    let mut dst = File::create(dst_path)?;

    // 1. Copy boxes before `mdat` (replacing `ftyp` when writing `.mov`)
    let mut wrote_qt_ftyp = false;
    for (idx, b) in boxes[..mdat_idx].iter().enumerate() {
        if idx == moov_idx {
            continue;
        }
        if quicktime_brand && &b.kind == b"ftyp" {
            dst.write_all(&QT_FTYP)?;
            wrote_qt_ftyp = true;
        } else {
            copy_range(&mut src, &mut dst, b.offset, b.size)?;
        }
    }
    if quicktime_brand && !wrote_qt_ftyp {
        dst.write_all(&QT_FTYP)?;
    }

    // 2. Write relocated `moov` right before `mdat`
    dst.write_all(&moov_bytes)?;

    // 3. Copy remaining boxes from `mdat` onward, skipping the old `moov`
    for (idx, b) in boxes.iter().enumerate().skip(mdat_idx) {
        if idx == moov_idx {
            continue;
        }
        copy_range(&mut src, &mut dst, b.offset, b.size)?;
    }

    dst.flush()?;
    drop(dst);

    // Sanity-verify the final file has contiguous, valid top-level boxes
    let mut verify = File::open(dst_path)?;
    let verify_len = verify.metadata()?.len();
    let verified = read_top_level_boxes(&mut verify, verify_len)?;
    let has_moov_first = verified.iter().position(|b| &b.kind == b"moov")
        < verified.iter().position(|b| &b.kind == b"mdat");
    if !has_moov_first {
        return Err(KloppingError::Encoder(
            "Fast-start verification failed: moov not before mdat".into(),
        ));
    }

    Ok(())
}

/// Detects and repairs clips previously corrupted by Windows Media Foundation's
/// `MF_MPEG4SINK_MOOV_BEFORE_MDAT` 1 MiB gap bug (`ftyp` + `moov` + 1 MiB unshifted gap + `mdat`).
/// Returns `Ok(true)` if the clip was repaired, `Ok(false)` if it was already valid or not
/// matching this specific signature.
pub fn repair_mf_gap_if_needed(path: &Path) -> Result<bool> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();

    // If the file already has valid contiguous top-level boxes, do nothing.
    if read_top_level_boxes(&mut file, file_len).is_ok() {
        return Ok(false);
    }

    // Walk valid leading boxes (`ftyp`, optional `uuid`/`free`, `moov`) until the first broken boundary
    file.seek(SeekFrom::Start(0))?;
    let mut pos = 0u64;
    let mut saw_ftyp = false;
    let mut moov_end: Option<u64> = None;
    let mut hdr = [0u8; 8];

    while pos + 8 <= file_len {
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut hdr)?;
        let raw_size = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let kind = [hdr[4], hdr[5], hdr[6], hdr[7]];
        if raw_size < 8 || pos.saturating_add(raw_size) > file_len {
            break;
        }
        if &kind == b"ftyp" {
            saw_ftyp = true;
        } else if &kind == b"moov" {
            moov_end = Some(pos + raw_size);
            break;
        }
        pos += raw_size;
    }

    let Some(moov_end_pos) = moov_end else {
        return Ok(false);
    };
    if !saw_ftyp {
        return Ok(false);
    }

    // Check for the exact 1 MiB (`0x100000`) Media Foundation shift bug
    const MF_GAP_BYTES: u64 = 1024 * 1024;
    let mdat_pos = moov_end_pos + MF_GAP_BYTES;
    if mdat_pos + 8 > file_len {
        return Ok(false);
    }

    file.seek(SeekFrom::Start(mdat_pos))?;
    file.read_exact(&mut hdr)?;
    let raw_mdat_size = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
    let mdat_kind = [hdr[4], hdr[5], hdr[6], hdr[7]];
    if &mdat_kind != b"mdat" {
        return Ok(false);
    }

    let mdat_size = if raw_mdat_size == 1 {
        if mdat_pos + 16 > file_len {
            return Ok(false);
        }
        let mut ext = [0u8; 8];
        file.read_exact(&mut ext)?;
        u64::from_be_bytes(ext)
    } else if raw_mdat_size == 0 {
        file_len - mdat_pos
    } else {
        raw_mdat_size
    };

    if mdat_pos + mdat_size != file_len {
        return Ok(false);
    }

    // Exact match confirmed! Strip the 1 MiB gap atomically into a temp file and verify.
    let tmp_path = path.with_extension("mp4.repair.tmp");
    let repair_res = (|| -> Result<()> {
        let mut dst = File::create(&tmp_path)?;
        copy_range(&mut file, &mut dst, 0, moov_end_pos)?;
        copy_range(&mut file, &mut dst, mdat_pos, mdat_size)?;
        dst.flush()?;
        drop(dst);

        let mut verify = File::open(&tmp_path)?;
        let verify_len = verify.metadata()?.len();
        read_top_level_boxes(&mut verify, verify_len)?;
        Ok(())
    })();

    drop(file);

    if let Err(err) = repair_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    // Replace original file atomically on Windows (remove + rename)
    let backup_path = path.with_extension("mp4.bak");
    let _ = std::fs::remove_file(&backup_path);
    std::fs::rename(path, &backup_path)?;
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::rename(&backup_path, path);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    let _ = std::fs::remove_file(&backup_path);
    Ok(true)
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
    use crate::replay_buffer::{
        AudioTrackInfo, EncodedVideoPacket, ReplayAudioTrack, StreamHeaderInfo,
    };
    use bytes::Bytes;

    fn count_trak_boxes(buf: &[u8], start: usize, end: usize) -> usize {
        let mut count = 0usize;
        let mut pos = start;
        while pos + 8 <= end {
            let size = u32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]) as usize;
            let kind = [buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]];
            if size < 8 || pos + size > end {
                break;
            }
            if &kind == b"moov" {
                count += count_trak_boxes(buf, pos + 8, pos + size);
            } else if &kind == b"trak" {
                count += 1;
            }
            pos += size;
        }
        count
    }

    fn extract_stco_offsets(buf: &[u8], start: usize, end: usize, out: &mut Vec<u32>) {
        let mut pos = start;
        while pos + 8 <= end {
            let size = u32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]) as usize;
            let kind = [buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]];
            if size < 8 || pos + size > end {
                break;
            }
            match &kind {
                b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                    extract_stco_offsets(buf, pos + 8, pos + size, out);
                }
                b"stco" => {
                    let count = u32::from_be_bytes(buf[pos + 12..pos + 16].try_into().unwrap()) as usize;
                    for i in 0..count {
                        let o = pos + 16 + i * 4;
                        out.push(u32::from_be_bytes(buf[o..o + 4].try_into().unwrap()));
                    }
                }
                _ => {}
            }
            pos += size;
        }
    }

    #[test]
    fn writes_playable_fast_start_mp4_larger_than_1mib_with_valid_atoms_and_offsets() {
        let mut aac = AacAudioEncoder::new().expect("AAC encoder should init on Windows");
        let silence = vec![0i16; 480 * 2];
        let mut audio_packets = Vec::new();
        for i in 0..100i64 {
            let pkts = aac.encode_pcm_i16(&silence, i * 100_000).unwrap();
            audio_packets.extend(pkts);
        }

        // Minimal Annex-B H.264 SPS + PPS + padded IDR payload so total MP4 > 1.5 MiB
        // (previously triggered Windows MF's 1 MiB MOOV_BEFORE_MDAT corruption bug).
        let sps_pps: Vec<u8> = vec![
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x1E, 0xD9, 0x00, 0xA0, 0x47, 0xFE, 0xB8,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80,
        ];
        let mut big_idr = Vec::with_capacity(48 * 1024);
        big_idr.extend_from_slice(&sps_pps);
        big_idr.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x00, 0x33]);
        big_idr.resize(48 * 1024, 0xAA);
        let idr_bytes = Bytes::from(big_idr);

        let mut video_packets = Vec::new();
        for i in 0..36i64 {
            video_packets.push(EncodedVideoPacket {
                pts_100ns: i * 333_333,
                duration_100ns: 333_333,
                is_keyframe: i % 12 == 0,
                data: idr_bytes.clone(),
            });
        }

        let track_info = AudioTrackInfo {
            id: "sys".into(),
            name: "Desktop Audio".into(),
            user_data: aac.user_data().to_vec(),
            sample_rate: 48_000,
            channels: 2,
            avg_bytes_per_sec: aac.avg_bytes_per_sec(),
        };
        let track_info_2 = AudioTrackInfo {
            id: "mic".into(),
            name: "Microphone".into(),
            user_data: aac.user_data().to_vec(),
            sample_rate: 48_000,
            channels: 2,
            avg_bytes_per_sec: aac.avg_bytes_per_sec(),
        };

        let snapshot = ReplaySnapshot {
            header: StreamHeaderInfo {
                width: 640,
                height: 360,
                fps: 30,
                bitrate_bps: 4_000_000,
                codec: VideoCodec::H264,
                video_seq_header: sps_pps,
                audio_tracks: vec![track_info.clone(), track_info_2.clone()],
            },
            start_pts_100ns: 0,
            duration_secs: 1.2,
            video_packets,
            audio_tracks: vec![
                ReplayAudioTrack {
                    info: track_info,
                    packets: audio_packets.clone(),
                },
                ReplayAudioTrack {
                    info: track_info_2,
                    packets: audio_packets,
                },
            ],
        };

        let out_path = std::env::temp_dir().join("klopping_faststart_large_test.mp4");
        let _ = std::fs::remove_file(&out_path);
        write_replay_mp4(&snapshot, &out_path).expect("write_replay_mp4 must succeed");

        let mut f = File::open(&out_path).expect("output mp4 must exist");
        let len = f.metadata().unwrap().len();
        assert!(len > 1_500_000, "test MP4 must exceed 1 MiB (got {len})");

        let boxes = read_top_level_boxes(&mut f, len).expect("all top-level MP4 boxes must be valid");
        let moov_idx = boxes.iter().position(|b| &b.kind == b"moov").expect("missing moov");
        let mdat_idx = boxes.iter().position(|b| &b.kind == b"mdat").expect("missing mdat");
        assert!(moov_idx < mdat_idx, "moov must precede mdat for fast-start playback");

        let mdat = boxes[mdat_idx];
        let moov = boxes[moov_idx];
        let mut moov_buf = vec![0u8; moov.size as usize];
        f.seek(SeekFrom::Start(moov.offset)).unwrap();
        f.read_exact(&mut moov_buf).unwrap();

        let mut offsets = Vec::new();
        extract_stco_offsets(&moov_buf, 0, moov_buf.len(), &mut offsets);
        assert_eq!(
            count_trak_boxes(&moov_buf, 0, moov_buf.len()),
            3,
            "moov must contain 1 video + 2 independent audio trak boxes"
        );
        assert!(!offsets.is_empty(), "moov must contain stco chunk offsets");
        for off in offsets {
            let o = off as u64;
            assert!(
                o >= mdat.offset + 8 && o < mdat.offset + mdat.size,
                "stco offset {o} lies outside mdat [{}..{}]",
                mdat.offset + 8,
                mdat.offset + mdat.size
            );
        }

        // Also verify repair_mf_gap_if_needed is a safe no-op on a valid file
        drop(f);
        assert!(!repair_mf_gap_if_needed(&out_path).unwrap());

        // Synthesize the exact 1 MiB MF gap corruption and confirm repair fixes it
        let valid_bytes = std::fs::read(&out_path).unwrap();
        let split_at = mdat.offset as usize;
        let mut broken = Vec::with_capacity(valid_bytes.len() + 1024 * 1024);
        broken.extend_from_slice(&valid_bytes[..split_at]);
        broken.resize(broken.len() + 1024 * 1024, 0x5A);
        broken.extend_from_slice(&valid_bytes[split_at..]);
        std::fs::write(&out_path, &broken).unwrap();

        assert!(repair_mf_gap_if_needed(&out_path).unwrap());
        let repaired_bytes = std::fs::read(&out_path).unwrap();
        assert_eq!(repaired_bytes, valid_bytes);

        let _ = std::fs::remove_file(&out_path);

        // Verify QuickTime .mov fast-start output and qt brand
        let mov_path = std::env::temp_dir().join("klopping_faststart_test.mov");
        let _ = std::fs::remove_file(&mov_path);
        write_replay_mov(&snapshot, &mov_path).expect("write_replay_mov must succeed");
        let mut mf = File::open(&mov_path).unwrap();
        let mlen = mf.metadata().unwrap().len();
        let mboxes = read_top_level_boxes(&mut mf, mlen).expect("valid mov boxes");
        assert_eq!(&mboxes[0].kind, b"ftyp");
        let mut ftyp_hdr = [0u8; 12];
        mf.seek(SeekFrom::Start(0)).unwrap();
        mf.read_exact(&mut ftyp_hdr).unwrap();
        assert_eq!(&ftyp_hdr[8..12], b"qt  ");
        drop(mf);
        let _ = std::fs::remove_file(&mov_path);
    }

    #[test]
    fn writes_full_50s_custom_buffer_with_unbalanced_audio_tracks_without_hanging() {
        use crate::replay_buffer::{EncodedAudioPacket, ReplayBuffer};
        use crate::HNS_PER_SEC;

        let mut aac = AacAudioEncoder::new().expect("AAC encoder should init on Windows");
        let silence = vec![0i16; 480 * 2];
        let mut sample_aac = Vec::new();
        for i in 0..100i64 {
            sample_aac.extend(aac.encode_pcm_i16(&silence, i * 100_000).unwrap());
        }
        let aac_payload = sample_aac.last().unwrap().data.clone();
        let aac_dur = sample_aac.last().unwrap().duration_100ns;

        let sps_pps: Vec<u8> = vec![
            0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x32, 0xD9, 0x00, 0xA0, 0x47, 0xFE, 0xB8,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80,
        ];
        let mut idr = Vec::with_capacity(4 * 1024);
        idr.extend_from_slice(&sps_pps);
        idr.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x00, 0x33]);
        idr.resize(4 * 1024, 0xAA);
        let idr_bytes = Bytes::from(idr);

        let mut p_frame = vec![0x00, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x24, 0x6C];
        p_frame.resize(2 * 1024, 0xBB);
        let p_bytes = Bytes::from(p_frame);

        let t1 = AudioTrackInfo {
            id: "sys".into(),
            name: "Desktop Audio".into(),
            user_data: aac.user_data().to_vec(),
            sample_rate: 48_000,
            channels: 2,
            avg_bytes_per_sec: aac.avg_bytes_per_sec(),
        };
        let t2 = AudioTrackInfo {
            id: "mic".into(),
            name: "Microphone".into(),
            user_data: aac.user_data().to_vec(),
            sample_rate: 48_000,
            channels: 2,
            avg_bytes_per_sec: aac.avg_bytes_per_sec(),
        };

        let rb = ReplayBuffer::new(50);
        rb.configure(
            StreamHeaderInfo {
                width: 1920,
                height: 1080,
                fps: 120,
                bitrate_bps: 29_000_000,
                codec: VideoCodec::H264,
                video_seq_header: sps_pps,
                audio_tracks: vec![t1, t2],
            },
            50,
        );

        // Fill 55 seconds @ 120fps so the 50s custom buffer fills and evicts; track 1 ends at 10s.
        let frame_dur = HNS_PER_SEC / 120;
        let mut a_pts = 0i64;
        for f in 0..(55 * 120i64) {
            let v_pts = f * frame_dur;
            let is_kf = f % 120 == 0;
            rb.push_video(EncodedVideoPacket {
                pts_100ns: v_pts,
                duration_100ns: frame_dur,
                is_keyframe: is_kf,
                data: if is_kf { idr_bytes.clone() } else { p_bytes.clone() },
            });
            while a_pts <= v_pts {
                rb.push_audio(EncodedAudioPacket {
                    track_index: 0,
                    pts_100ns: a_pts,
                    duration_100ns: aac_dur,
                    data: aac_payload.clone(),
                });
                if a_pts < 10 * HNS_PER_SEC {
                    rb.push_audio(EncodedAudioPacket {
                        track_index: 1,
                        pts_100ns: a_pts,
                        duration_100ns: aac_dur,
                        data: aac_payload.clone(),
                    });
                }
                a_pts += aac_dur;
            }
        }

        let snap = rb.snapshot_and_reset(Some(50)).expect("50s snapshot must exist");
        assert!(snap.duration_secs >= 49.5 && snap.duration_secs <= 52.5);
        assert_eq!(snap.audio_tracks.len(), 2);

        let out_path = std::env::temp_dir().join("klopping_full_50s_unbalanced_test.mp4");
        let _ = std::fs::remove_file(&out_path);
        write_replay_mp4(&snap, &out_path).expect("50s MP4 remux must complete without hanging");

        let mut f = File::open(&out_path).unwrap();
        let len = f.metadata().unwrap().len();
        let boxes = read_top_level_boxes(&mut f, len).expect("valid MP4 boxes");
        assert!(boxes.iter().position(|b| &b.kind == b"moov") < boxes.iter().position(|b| &b.kind == b"mdat"));
        drop(f);
        let _ = std::fs::remove_file(&out_path);
    }
}
