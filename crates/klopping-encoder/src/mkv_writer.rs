use crate::replay_buffer::ReplaySnapshot;
use crate::HNS_PER_SEC;
use klopping_core::config::VideoCodec;
use klopping_core::{KloppingError, Result};
use std::fs::File;
use std::io::Write;
use std::path::Path;

/// Pure-Rust Matroska (.mkv) muxer for already-encoded H.264/HEVC + AAC packets.
/// Produces a spec-compliant Matroska v4 file with BT.709 colorimetry, AVCC/HVCC CodecPrivate,
/// AAC AudioSpecificConfig, keyframe-aligned Clusters, and a Cues seek index.
pub fn write_replay_mkv(snapshot: &ReplaySnapshot, output_path: &Path) -> Result<()> {
    if snapshot.video_packets.is_empty() {
        return Err(KloppingError::Encoder("No video packets to write to MKV".into()));
    }
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let tmp_path = output_path.with_extension("mkv.tmp");
    let res = write_mkv_file(snapshot, &tmp_path);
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

fn write_mkv_file(snapshot: &ReplaySnapshot, path: &Path) -> Result<()> {
    let h = &snapshot.header;

    // 1. Build video CodecPrivate (AVCC for H.264, HVCC for HEVC)
    let codec_private = match h.codec {
        VideoCodec::H264 => build_avcc_from_snapshot(snapshot)?,
        VideoCodec::Hevc => build_hvcc_from_snapshot(snapshot)?,
    };

    // 2. Build per-track AAC AudioSpecificConfig (2+ bytes). MF_MT_USER_DATA is HEAACWAVEINFO (12-byte header + ASC).
    let audio_ascs: Vec<Vec<u8>> = snapshot
        .audio_tracks
        .iter()
        .map(|track| {
            let ud = &track.info.user_data;
            if ud.len() >= 14 {
                ud[12..].to_vec()
            } else if ud.len() == 2 {
                ud.clone()
            } else {
                // 48 kHz Stereo AAC-LC default AudioSpecificConfig
                vec![0x11, 0x90]
            }
        })
        .collect();

    let base_pts = snapshot.start_pts_100ns;
    let last_v_pts = snapshot
        .video_packets
        .last()
        .map(|p| (p.pts_100ns - base_pts + p.duration_100ns).max(1))
        .unwrap_or(HNS_PER_SEC);
    let duration_ms = (last_v_pts as f64) / 10_000.0;

    // 3. Build EBML header
    let ebml_header = ebml_master(0x1A45DFA3, |b| {
        ebml_uint(b, 0x4286, 1); // EBMLVersion
        ebml_uint(b, 0x42F7, 1); // EBMLReadVersion
        ebml_uint(b, 0x42F2, 4); // EBMLMaxIDLength
        ebml_uint(b, 0x42F3, 8); // EBMLMaxSizeLength
        ebml_str(b, 0x4282, "matroska"); // DocType
        ebml_uint(b, 0x4287, 4); // DocTypeVersion
        ebml_uint(b, 0x4285, 2); // DocTypeReadVersion
    });

    // 4. Build Info element
    let info_elem = ebml_master(0x1549A966, |b| {
        ebml_uint(b, 0x2AD7B1, 1_000_000); // TimestampScale = 1ms
        ebml_f64(b, 0x4489, duration_ms); // Duration (in TimestampScale units = ms)
        ebml_str(b, 0x4D80, "Klopping"); // MuxingApp
        ebml_str(b, 0x5741, "Klopping"); // WritingApp
    });

    // 5. Build Tracks element
    let default_v_dur_ns = 1_000_000_000u64 / (h.fps.max(1) as u64);
    let video_codec_id = match h.codec {
        VideoCodec::H264 => "V_MPEG4/ISO/AVC",
        VideoCodec::Hevc => "V_MPEGH/ISO/HEVC",
    };

    let tracks_elem = ebml_master(0x1654AE6B, |b| {
        // Track 1: Video
        let v_entry = ebml_master(0xAE, |t| {
            ebml_uint(t, 0xD7, 1); // TrackNumber
            ebml_uint(t, 0x73C5, 1); // TrackUID
            ebml_uint(t, 0x83, 1); // TrackType = Video
            ebml_uint(t, 0x9C, 0); // FlagLacing = 0
            ebml_uint(t, 0x23E383, default_v_dur_ns); // DefaultDuration
            ebml_str(t, 0x86, video_codec_id); // CodecID
            if !codec_private.is_empty() {
                ebml_bin(t, 0x63A2, &codec_private);
            }
            let video_meta = ebml_master(0xE0, |v| {
                ebml_uint(v, 0xB0, h.width as u64); // PixelWidth
                ebml_uint(v, 0xBA, h.height as u64); // PixelHeight
                ebml_uint(v, 0x54B0, h.width as u64); // DisplayWidth
                ebml_uint(v, 0x54BA, h.height as u64); // DisplayHeight
                let colour = ebml_master(0x55B0, |c| {
                    ebml_uint(c, 0x55B1, 1); // MatrixCoefficients = BT.709
                    ebml_uint(c, 0x55B9, 1); // Range = Broadcast 16..235
                    ebml_uint(c, 0x55BA, 1); // TransferCharacteristics = BT.709
                    ebml_uint(c, 0x55BB, 1); // Primaries = BT.709
                });
                v.extend_from_slice(&colour);
            });
            t.extend_from_slice(&video_meta);
        });
        b.extend_from_slice(&v_entry);

        // Tracks 2..N+1: One independent named AAC track per enabled audio source
        for (i, (track, asc)) in snapshot.audio_tracks.iter().zip(audio_ascs.iter()).enumerate() {
            let track_num = (i + 2) as u64;
            let a_entry = ebml_master(0xAE, |t| {
                ebml_uint(t, 0xD7, track_num); // TrackNumber
                ebml_uint(t, 0x73C5, track_num); // TrackUID
                ebml_uint(t, 0x83, 2); // TrackType = Audio
                ebml_uint(t, 0x88, if i == 0 { 1 } else { 0 }); // FlagDefault
                ebml_uint(t, 0x9C, 0); // FlagLacing = 0
                if !track.info.name.is_empty() {
                    ebml_str(t, 0x536E, &track.info.name); // Name
                }
                ebml_str(t, 0x86, "A_AAC"); // CodecID
                ebml_bin(t, 0x63A2, asc);
                let audio_meta = ebml_master(0xE1, |a| {
                    ebml_f64(a, 0xB5, track.info.sample_rate as f64); // SamplingFrequency
                    ebml_uint(a, 0x9F, track.info.channels as u64); // Channels
                    ebml_uint(a, 0x6264, 16); // BitDepth
                });
                t.extend_from_slice(&audio_meta);
            });
            b.extend_from_slice(&a_entry);
        }
    });

    // 6. Build interleaved Clusters + record Cue points
    let mut clusters: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut cur_cluster_ts: Option<u64> = None;
    let mut cur_cluster_body: Vec<u8> = Vec::new();

    let flush_cluster = |ts_opt: &mut Option<u64>,
                         body: &mut Vec<u8>,
                         out: &mut Vec<(u64, Vec<u8>)>| {
        if let Some(ts) = ts_opt.take() {
            if !body.is_empty() {
                let mut full_body = Vec::with_capacity(body.len() + 16);
                ebml_uint(&mut full_body, 0xE7, ts); // Cluster Timestamp
                full_body.extend_from_slice(body);
                let elem = wrap_element(0x1F43B675, &full_body);
                out.push((ts, elem));
                body.clear();
            }
        }
    };

    let mut v_idx = 0usize;
    let mut a_indices = vec![0usize; snapshot.audio_tracks.len()];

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
                if pkt.data.is_empty() {
                    continue;
                }
                let ts_ms = ((pkt.pts_100ns - base_pts).max(0) / 10_000) as u64;
                let avcc_payload = annexb_to_length_prefixed(&pkt.data, h.codec);
                if avcc_payload.is_empty() {
                    continue;
                }

                let need_new_cluster = match cur_cluster_ts {
                    None => true,
                    Some(base) => {
                        (pkt.is_keyframe && !cur_cluster_body.is_empty())
                            || ts_ms < base
                            || (ts_ms - base) > 30_000
                    }
                };
                if need_new_cluster {
                    flush_cluster(&mut cur_cluster_ts, &mut cur_cluster_body, &mut clusters);
                    cur_cluster_ts = Some(ts_ms);
                }
                let cluster_base = cur_cluster_ts.unwrap();
                let rel_ts = (ts_ms as i64 - cluster_base as i64)
                    .clamp(i16::MIN as i64, i16::MAX as i64) as i16;
                write_simple_block(&mut cur_cluster_body, 1, rel_ts, pkt.is_keyframe, &avcc_payload);
            }
            Some(NextStream::Audio(t, _)) => {
                let pkt = &snapshot.audio_tracks[t].packets[a_indices[t]];
                a_indices[t] += 1;
                if pkt.data.is_empty() {
                    continue;
                }
                let ts_ms = ((pkt.pts_100ns - base_pts).max(0) / 10_000) as u64;
                if cur_cluster_ts.is_none() {
                    cur_cluster_ts = Some(ts_ms);
                } else if let Some(base) = cur_cluster_ts {
                    if ts_ms < base || (ts_ms - base) > 30_000 {
                        flush_cluster(&mut cur_cluster_ts, &mut cur_cluster_body, &mut clusters);
                        cur_cluster_ts = Some(ts_ms);
                    }
                }
                let cluster_base = cur_cluster_ts.unwrap();
                let rel_ts = (ts_ms as i64 - cluster_base as i64)
                    .clamp(i16::MIN as i64, i16::MAX as i64) as i16;
                let mkv_track_num = (t + 2).min(126) as u8;
                write_simple_block(&mut cur_cluster_body, mkv_track_num, rel_ts, true, &pkt.data);
            }
        }
    }
    flush_cluster(&mut cur_cluster_ts, &mut cur_cluster_body, &mut clusters);

    // 7. Compute Segment payload offsets (Info -> Tracks -> Clusters -> Cues)
    // Reserve fixed-size Void/SeekHead? Even simpler: iterate SeekHead layout twice so byte
    // offsets converge exactly (2 iterations always stabilize because SeekHead size is tiny).
    let mut seek_head_len = 0usize;
    let (seek_head_elem, cues_elem) = loop {
        let info_pos = seek_head_len as u64;
        let tracks_pos = info_pos + info_elem.len() as u64;
        let mut cursor = tracks_pos + tracks_elem.len() as u64;

        let mut cue_positions = Vec::with_capacity(clusters.len());
        for (ts_ms, cluster_bytes) in &clusters {
            cue_positions.push((*ts_ms, cursor));
            cursor += cluster_bytes.len() as u64;
        }
        let cues_pos = cursor;

        let sh = ebml_master(0x114D9B74, |b| {
            write_seek_entry(b, &[0x15, 0x49, 0xA9, 0x66], info_pos); // Info
            write_seek_entry(b, &[0x16, 0x54, 0xAE, 0x6B], tracks_pos); // Tracks
            write_seek_entry(b, &[0x1C, 0x53, 0xBB, 0x6B], cues_pos); // Cues
        });

        if sh.len() == seek_head_len {
            let cues = ebml_master(0x1C53BB6B, |b| {
                for (ts_ms, cluster_pos) in cue_positions {
                    let pt = ebml_master(0xBB, |p| {
                        ebml_uint(p, 0xB3, ts_ms); // CueTime
                        let pos_elem = ebml_master(0xB7, |tp| {
                            ebml_uint(tp, 0xF7, 1); // CueTrack = Video
                            ebml_uint(tp, 0xF1, cluster_pos); // CueClusterPosition
                        });
                        p.extend_from_slice(&pos_elem);
                    });
                    b.extend_from_slice(&pt);
                }
            });
            break (sh, cues);
        }
        seek_head_len = sh.len();
    };

    let segment_payload_len = (seek_head_elem.len()
        + info_elem.len()
        + tracks_elem.len()
        + clusters.iter().map(|(_, c)| c.len()).sum::<usize>()
        + cues_elem.len()) as u64;

    // 8. Stream out complete EBML + Segment to disk
    let mut f = File::create(path)?;
    f.write_all(&ebml_header)?;

    // Segment ID + 8-byte VINT size
    write_ebml_id(&mut f, 0x18538067)?;
    let seg_size_vint = encode_vint_size(segment_payload_len);
    f.write_all(&seg_size_vint)?;

    f.write_all(&seek_head_elem)?;
    f.write_all(&info_elem)?;
    f.write_all(&tracks_elem)?;
    for (_, c) in &clusters {
        f.write_all(c)?;
    }
    f.write_all(&cues_elem)?;
    f.flush()?;

    Ok(())
}

fn write_seek_entry(dst: &mut Vec<u8>, target_id: &[u8], position: u64) {
    let entry = ebml_master(0x4DBB, |s| {
        ebml_bin(s, 0x53AB, target_id);
        ebml_uint(s, 0x53AC, position);
    });
    dst.extend_from_slice(&entry);
}

fn write_simple_block(dst: &mut Vec<u8>, track_num: u8, rel_ts: i16, keyframe: bool, data: &[u8]) {
    let payload_len = 1 + 2 + 1 + data.len();
    push_ebml_id(dst, 0xA3);
    dst.extend_from_slice(&encode_vint_size(payload_len as u64));
    dst.push(0x80 | track_num); // 1-byte VINT track number (1 or 2)
    dst.extend_from_slice(&rel_ts.to_be_bytes());
    dst.push(if keyframe { 0x80 } else { 0x00 });
    dst.extend_from_slice(data);
}

fn split_annexb_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0usize;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if i + 3 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, 4usize));
                i += 4;
                continue;
            } else if data[i + 2] == 1 {
                starts.push((i, 3usize));
                i += 3;
                continue;
            }
        }
        i += 1;
    }

    if starts.is_empty() {
        return if data.is_empty() { Vec::new() } else { vec![data] };
    }

    let mut nals = Vec::with_capacity(starts.len());
    for idx in 0..starts.len() {
        let (pos, sc_len) = starts[idx];
        let start = pos + sc_len;
        let end = if idx + 1 < starts.len() {
            starts[idx + 1].0
        } else {
            data.len()
        };
        if start < end {
            nals.push(&data[start..end]);
        }
    }
    nals
}

fn annexb_to_length_prefixed(data: &[u8], codec: VideoCodec) -> Vec<u8> {
    let nals = split_annexb_nals(data);
    let mut out = Vec::with_capacity(data.len() + 16);
    for nal in nals {
        if nal.is_empty() {
            continue;
        }
        // Strip parameter sets that live in CodecPrivate
        let skip = match codec {
            VideoCodec::H264 => {
                let t = nal[0] & 0x1F;
                t == 7 || t == 8
            }
            VideoCodec::Hevc => {
                let t = (nal[0] >> 1) & 0x3F;
                t == 32 || t == 33 || t == 34
            }
        };
        if skip {
            continue;
        }
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

fn collect_h264_ps(buf: &[u8], sps_list: &mut Vec<Vec<u8>>, pps_list: &mut Vec<Vec<u8>>) {
    for nal in split_annexb_nals(buf) {
        if nal.is_empty() {
            continue;
        }
        match nal[0] & 0x1F {
            7 => {
                if !sps_list.iter().any(|x| x.as_slice() == nal) {
                    sps_list.push(nal.to_vec());
                }
            }
            8 => {
                if !pps_list.iter().any(|x| x.as_slice() == nal) {
                    pps_list.push(nal.to_vec());
                }
            }
            _ => {}
        }
    }
}

fn build_avcc_from_snapshot(snapshot: &ReplaySnapshot) -> Result<Vec<u8>> {
    let mut sps_list: Vec<Vec<u8>> = Vec::new();
    let mut pps_list: Vec<Vec<u8>> = Vec::new();

    collect_h264_ps(&snapshot.header.video_seq_header, &mut sps_list, &mut pps_list);
    if sps_list.is_empty() || pps_list.is_empty() {
        for pkt in snapshot.video_packets.iter().take(5) {
            collect_h264_ps(&pkt.data, &mut sps_list, &mut pps_list);
            if !sps_list.is_empty() && !pps_list.is_empty() {
                break;
            }
        }
    }

    let Some(sps) = sps_list.first() else {
        return Err(KloppingError::Encoder(
            "Cannot build MKV AVCC header: missing H.264 SPS".into(),
        ));
    };
    if sps.len() < 4 {
        return Err(KloppingError::Encoder("Invalid H.264 SPS length".into()));
    }

    let mut avcc = Vec::with_capacity(64);
    avcc.push(1); // configurationVersion
    avcc.push(sps[1]); // AVCProfileIndication
    avcc.push(sps[2]); // profile_compatibility
    avcc.push(sps[3]); // AVCLevelIndication
    avcc.push(0xFF); // 4-byte lengthSizeMinusOne = 3
    avcc.push(0xE0 | (sps_list.len().min(31) as u8));
    for s in sps_list.iter().take(31) {
        avcc.extend_from_slice(&(s.len() as u16).to_be_bytes());
        avcc.extend_from_slice(s);
    }
    avcc.push(pps_list.len().min(255) as u8);
    for p in pps_list.iter().take(255) {
        avcc.extend_from_slice(&(p.len() as u16).to_be_bytes());
        avcc.extend_from_slice(p);
    }
    Ok(avcc)
}

fn collect_hevc_ps(
    buf: &[u8],
    vps_list: &mut Vec<Vec<u8>>,
    sps_list: &mut Vec<Vec<u8>>,
    pps_list: &mut Vec<Vec<u8>>,
) {
    for nal in split_annexb_nals(buf) {
        if nal.is_empty() {
            continue;
        }
        match (nal[0] >> 1) & 0x3F {
            32 => {
                if !vps_list.iter().any(|x| x.as_slice() == nal) {
                    vps_list.push(nal.to_vec());
                }
            }
            33 => {
                if !sps_list.iter().any(|x| x.as_slice() == nal) {
                    sps_list.push(nal.to_vec());
                }
            }
            34 => {
                if !pps_list.iter().any(|x| x.as_slice() == nal) {
                    pps_list.push(nal.to_vec());
                }
            }
            _ => {}
        }
    }
}

fn build_hvcc_from_snapshot(snapshot: &ReplaySnapshot) -> Result<Vec<u8>> {
    let mut vps_list: Vec<Vec<u8>> = Vec::new();
    let mut sps_list: Vec<Vec<u8>> = Vec::new();
    let mut pps_list: Vec<Vec<u8>> = Vec::new();

    collect_hevc_ps(
        &snapshot.header.video_seq_header,
        &mut vps_list,
        &mut sps_list,
        &mut pps_list,
    );
    if vps_list.is_empty() || sps_list.is_empty() || pps_list.is_empty() {
        for pkt in snapshot.video_packets.iter().take(5) {
            collect_hevc_ps(&pkt.data, &mut vps_list, &mut sps_list, &mut pps_list);
            if !vps_list.is_empty() && !sps_list.is_empty() && !pps_list.is_empty() {
                break;
            }
        }
    }

    // Minimal valid HEVCDecoderConfigurationRecord (ISO/IEC 14496-15)
    let mut hvcc = Vec::with_capacity(96);
    hvcc.push(1); // configurationVersion
    hvcc.push(0x01); // general_profile_space=0, tier=0, profile_idc=1 (Main)
    hvcc.extend_from_slice(&0x60000000u32.to_be_bytes()); // general_profile_compatibility_flags
    hvcc.extend_from_slice(&[0x90, 0x00, 0x00, 0x00, 0x00, 0x00]); // constraint_indicator_flags
    hvcc.push(153); // general_level_idc (Level 5.1)
    hvcc.extend_from_slice(&0xF000u16.to_be_bytes()); // min_spatial_segmentation_idc
    hvcc.push(0xFC); // parallelismType
    hvcc.push(0xFD); // chromaFormat = 1 (4:2:0)
    hvcc.push(0xF8); // bitDepthLumaMinus8 = 0
    hvcc.push(0xF8); // bitDepthChromaMinus8 = 0
    hvcc.extend_from_slice(&0u16.to_be_bytes()); // avgFrameRate
    hvcc.push(0x0F); // constantFrameRate=0, numTemporalLayers=1, temporalIdNested=1, lengthSizeMinusOne=3

    let arrays: &[(u8, &[Vec<u8>])] = &[
        (32, &vps_list),
        (33, &sps_list),
        (34, &pps_list),
    ];
    let num_arrays = arrays.iter().filter(|(_, list)| !list.is_empty()).count() as u8;
    hvcc.push(num_arrays);
    for (nal_type, list) in arrays {
        if list.is_empty() {
            continue;
        }
        hvcc.push(0x80 | nal_type); // array_completeness = 1
        hvcc.extend_from_slice(&(list.len() as u16).to_be_bytes());
        for nal in *list {
            hvcc.extend_from_slice(&(nal.len() as u16).to_be_bytes());
            hvcc.extend_from_slice(nal);
        }
    }
    Ok(hvcc)
}

fn push_ebml_id(dst: &mut Vec<u8>, id: u32) {
    if id <= 0xFF {
        dst.push(id as u8);
    } else if id <= 0xFFFF {
        dst.extend_from_slice(&(id as u16).to_be_bytes());
    } else if id <= 0xFF_FFFF {
        dst.push((id >> 16) as u8);
        dst.push((id >> 8) as u8);
        dst.push(id as u8);
    } else {
        dst.extend_from_slice(&id.to_be_bytes());
    }
}

fn write_ebml_id<W: Write>(w: &mut W, id: u32) -> Result<()> {
    let mut tmp = Vec::with_capacity(4);
    push_ebml_id(&mut tmp, id);
    w.write_all(&tmp)?;
    Ok(())
}

fn encode_vint_size(val: u64) -> Vec<u8> {
    // Choose shortest VINT width where val < (1 << (7*width)) - 1 (all-1s is reserved for unknown)
    for width in 1..=8usize {
        let max_val = (1u64 << (7 * width)) - 2;
        if val <= max_val {
            let encoded = val | (1u64 << (7 * width));
            let bytes = encoded.to_be_bytes();
            return bytes[8 - width..].to_vec();
        }
    }
    let encoded = val | (1u64 << 56);
    encoded.to_be_bytes().to_vec()
}

fn wrap_element(id: u32, payload: &[u8]) -> Vec<u8> {
    let size_bytes = encode_vint_size(payload.len() as u64);
    let mut out = Vec::with_capacity(4 + size_bytes.len() + payload.len());
    push_ebml_id(&mut out, id);
    out.extend_from_slice(&size_bytes);
    out.extend_from_slice(payload);
    out
}

fn ebml_master<F: FnOnce(&mut Vec<u8>)>(id: u32, build: F) -> Vec<u8> {
    let mut body = Vec::new();
    build(&mut body);
    wrap_element(id, &body)
}

fn ebml_uint(dst: &mut Vec<u8>, id: u32, val: u64) {
    let bytes = val.to_be_bytes();
    let first_nz = bytes.iter().position(|&b| b != 0).unwrap_or(7);
    let payload = &bytes[first_nz..];
    push_ebml_id(dst, id);
    dst.extend_from_slice(&encode_vint_size(payload.len() as u64));
    dst.extend_from_slice(payload);
}

fn ebml_f64(dst: &mut Vec<u8>, id: u32, val: f64) {
    let payload = val.to_be_bytes();
    push_ebml_id(dst, id);
    dst.extend_from_slice(&encode_vint_size(8));
    dst.extend_from_slice(&payload);
}

fn ebml_str(dst: &mut Vec<u8>, id: u32, val: &str) {
    ebml_bin(dst, id, val.as_bytes());
}

fn ebml_bin(dst: &mut Vec<u8>, id: u32, data: &[u8]) {
    push_ebml_id(dst, id);
    dst.extend_from_slice(&encode_vint_size(data.len() as u64));
    dst.extend_from_slice(data);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mf_encoder::AacAudioEncoder;
    use crate::replay_buffer::{
        AudioTrackInfo, EncodedVideoPacket, ReplayAudioTrack, StreamHeaderInfo,
    };
    use bytes::Bytes;

    #[test]
    fn writes_valid_2k_matroska_mkv_with_tracks_clusters_and_cues() {
        let mut aac = AacAudioEncoder::new().expect("AAC encoder should init");
        let silence = vec![0i16; 480 * 2];
        let mut audio_packets = Vec::new();
        for i in 0..20i64 {
            audio_packets.extend(aac.encode_pcm_i16(&silence, i * 100_000).unwrap());
        }

        let sps_pps: Vec<u8> = vec![
            0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x34, 0xD9, 0x00, 0xA0, 0x47, 0xFE, 0xB8,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80,
        ];
        let idr = Bytes::from_static(&[
            0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x34, 0xD9, 0x00, 0xA0, 0x47, 0xFE, 0xB8,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88,
            0x84, 0x00, 0x33, 0xFF,
        ]);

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

        let snapshot = ReplaySnapshot {
            header: StreamHeaderInfo {
                width: 2560,
                height: 1440,
                fps: 60,
                bitrate_bps: 36_000_000,
                codec: VideoCodec::H264,
                video_seq_header: sps_pps,
                audio_tracks: vec![t1.clone(), t2.clone()],
            },
            start_pts_100ns: 0,
            duration_secs: 0.2,
            video_packets: vec![
                EncodedVideoPacket {
                    pts_100ns: 0,
                    duration_100ns: 166_667,
                    is_keyframe: true,
                    data: idr.clone(),
                },
                EncodedVideoPacket {
                    pts_100ns: 166_667,
                    duration_100ns: 166_667,
                    is_keyframe: false,
                    data: idr,
                },
            ],
            audio_tracks: vec![
                ReplayAudioTrack {
                    info: t1,
                    packets: audio_packets.clone(),
                },
                ReplayAudioTrack {
                    info: t2,
                    packets: audio_packets,
                },
            ],
        };

        let out_path = std::env::temp_dir().join("klopping_2k_test.mkv");
        let _ = std::fs::remove_file(&out_path);
        write_replay_mkv(&snapshot, &out_path).expect("MKV write should succeed");

        let bytes = std::fs::read(&out_path).unwrap();
        let _ = std::fs::remove_file(&out_path);

        assert_eq!(&bytes[0..4], &[0x1A, 0x45, 0xDF, 0xA3], "missing EBML magic");
        assert!(bytes.windows(8).any(|w| w == b"matroska"), "missing matroska DocType");
        assert!(
            bytes.windows(15).any(|w| w == b"V_MPEG4/ISO/AVC"),
            "missing H.264 CodecID"
        );
        assert!(bytes.windows(5).any(|w| w == b"A_AAC"), "missing AAC CodecID");
        assert!(
            bytes.windows(13).any(|w| w == b"Desktop Audio"),
            "missing Track 1 name"
        );
        assert!(
            bytes.windows(10).any(|w| w == b"Microphone"),
            "missing Track 2 name"
        );
        assert!(
            bytes.windows(4).any(|w| w == [0x1F, 0x43, 0xB6, 0x75]),
            "missing Cluster"
        );
        assert!(
            bytes.windows(4).any(|w| w == [0x1C, 0x53, 0xBB, 0x6B]),
            "missing Cues seek index"
        );
    }
}
