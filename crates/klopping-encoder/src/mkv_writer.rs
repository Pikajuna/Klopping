use crate::bitstream::{build_codec_config, video_sample_len, write_video_sample};
use crate::mp4_writer::{aac_audio_specific_config, write_atomically, CountingWriter};
use crate::replay_buffer::ReplaySnapshot;
use crate::HNS_PER_SEC;
use klopping_core::config::VideoCodec;
use klopping_core::{KloppingError, Result};
use std::io::Write;
use std::path::Path;

/// Pure-Rust Matroska (.mkv) muxer for already-encoded H.264/HEVC/AV1 + AAC packets.
/// Produces a Matroska v4 file with BT.709 colorimetry, AVCC/HVCC/AV1 CodecPrivate,
/// AAC AudioSpecificConfig, keyframe-aligned Clusters, and a Cues seek index.
///
/// The layout (every cluster and block size) is computed from packet sizes first, so the
/// file is streamed to disk in one pass without holding a second copy of the clip in RAM.
pub fn write_replay_mkv(snapshot: &ReplaySnapshot, output_path: &Path) -> Result<()> {
    if snapshot.video_packets.is_empty() {
        return Err(KloppingError::Encoder("No video packets to write to MKV".into()));
    }
    write_mkv_file(snapshot, output_path)
}

#[derive(Clone, Copy)]
enum BlockSource {
    Video(usize),
    Audio(usize, usize),
}

struct BlockPlan {
    source: BlockSource,
    track_num: u8,
    rel_ts: i16,
    keyframe: bool,
    data_len: usize,
}

struct ClusterPlan {
    ts_ms: u64,
    blocks: Vec<BlockPlan>,
    /// Bytes of the cluster body (timestamp element + blocks).
    body_len: u64,
}

impl ClusterPlan {
    fn element_len(&self) -> u64 {
        4 + encode_vint_size(self.body_len).len() as u64 + self.body_len
    }
}

fn simple_block_len(data_len: usize) -> u64 {
    let payload = 4 + data_len as u64;
    1 + encode_vint_size(payload).len() as u64 + payload
}

fn cluster_timestamp_elem(ts_ms: u64) -> Vec<u8> {
    let mut v = Vec::with_capacity(10);
    ebml_uint(&mut v, 0xE7, ts_ms);
    v
}

fn push_block(clusters: &mut Vec<ClusterPlan>, ts_ms: u64, force_new: bool, mut block: BlockPlan) {
    let need_new = match clusters.last() {
        None => true,
        Some(c) => force_new || ts_ms < c.ts_ms || ts_ms - c.ts_ms > 30_000,
    };
    if need_new {
        clusters.push(ClusterPlan {
            ts_ms,
            blocks: Vec::new(),
            body_len: cluster_timestamp_elem(ts_ms).len() as u64,
        });
    }
    let cluster = clusters.last_mut().expect("cluster exists");
    block.rel_ts =
        (ts_ms as i64 - cluster.ts_ms as i64).clamp(i16::MIN as i64, i16::MAX as i64) as i16;
    cluster.body_len += simple_block_len(block.data_len);
    cluster.blocks.push(block);
}

/// Interleave video and audio blocks in timestamp order and group them into clusters that
/// start on video keyframes (and never span more than 30 s).
fn plan_clusters(snapshot: &ReplaySnapshot) -> Vec<ClusterPlan> {
    let codec = snapshot.header.codec;
    let base_pts = snapshot.start_pts_100ns;
    let mut clusters: Vec<ClusterPlan> = Vec::new();
    let mut v_idx = 0usize;
    let mut a_indices = vec![0usize; snapshot.audio_tracks.len()];

    loop {
        enum Next {
            Video(i64),
            Audio(usize, i64),
        }
        let mut next: Option<Next> = snapshot
            .video_packets
            .get(v_idx)
            .map(|v| Next::Video(v.pts_100ns));
        for (t, track) in snapshot.audio_tracks.iter().enumerate() {
            if let Some(a) = track.packets.get(a_indices[t]) {
                let take = match next {
                    None => true,
                    Some(Next::Video(pts)) | Some(Next::Audio(_, pts)) => a.pts_100ns < pts,
                };
                if take {
                    next = Some(Next::Audio(t, a.pts_100ns));
                }
            }
        }

        match next {
            None => break,
            Some(Next::Video(_)) => {
                let i = v_idx;
                v_idx += 1;
                let pkt = &snapshot.video_packets[i];
                let data_len = video_sample_len(&pkt.data, codec);
                if data_len == 0 {
                    continue;
                }
                let ts_ms = ((pkt.pts_100ns - base_pts).max(0) / 10_000) as u64;
                let starts_gop =
                    pkt.is_keyframe && clusters.last().is_some_and(|c| !c.blocks.is_empty());
                push_block(
                    &mut clusters,
                    ts_ms,
                    starts_gop,
                    BlockPlan {
                        source: BlockSource::Video(i),
                        track_num: 1,
                        rel_ts: 0,
                        keyframe: pkt.is_keyframe,
                        data_len,
                    },
                );
            }
            Some(Next::Audio(t, _)) => {
                let i = a_indices[t];
                a_indices[t] += 1;
                let pkt = &snapshot.audio_tracks[t].packets[i];
                if pkt.data.is_empty() {
                    continue;
                }
                let ts_ms = ((pkt.pts_100ns - base_pts).max(0) / 10_000) as u64;
                push_block(
                    &mut clusters,
                    ts_ms,
                    false,
                    BlockPlan {
                        source: BlockSource::Audio(t, i),
                        track_num: (t + 2).min(126) as u8,
                        rel_ts: 0,
                        keyframe: true,
                        data_len: pkt.data.len(),
                    },
                );
            }
        }
    }
    clusters
}

fn write_mkv_file(snapshot: &ReplaySnapshot, path: &Path) -> Result<()> {
    let h = &snapshot.header;
    let codec_private = build_codec_config(snapshot)?;

    let audio_ascs: Vec<Vec<u8>> = snapshot
        .audio_tracks
        .iter()
        .map(|track| aac_audio_specific_config(&track.info.user_data))
        .collect();

    let base_pts = snapshot.start_pts_100ns;
    let last_v_pts = snapshot
        .video_packets
        .last()
        .map(|p| (p.pts_100ns - base_pts + p.duration_100ns).max(1))
        .unwrap_or(HNS_PER_SEC);
    let duration_ms = (last_v_pts as f64) / 10_000.0;

    let ebml_header = ebml_master(0x1A45DFA3, |b| {
        ebml_uint(b, 0x4286, 1); // EBMLVersion
        ebml_uint(b, 0x42F7, 1); // EBMLReadVersion
        ebml_uint(b, 0x42F2, 4); // EBMLMaxIDLength
        ebml_uint(b, 0x42F3, 8); // EBMLMaxSizeLength
        ebml_str(b, 0x4282, "matroska"); // DocType
        ebml_uint(b, 0x4287, 4); // DocTypeVersion
        ebml_uint(b, 0x4285, 2); // DocTypeReadVersion
    });

    let info_elem = ebml_master(0x1549A966, |b| {
        ebml_uint(b, 0x2AD7B1, 1_000_000); // TimestampScale = 1ms
        ebml_f64(b, 0x4489, duration_ms); // Duration (in TimestampScale units = ms)
        ebml_str(b, 0x4D80, "Klopping"); // MuxingApp
        ebml_str(b, 0x5741, "Klopping"); // WritingApp
    });

    let default_v_dur_ns = 1_000_000_000u64 / (h.fps.max(1) as u64);
    let video_codec_id = match h.codec {
        VideoCodec::H264 => "V_MPEG4/ISO/AVC",
        VideoCodec::Hevc => "V_MPEGH/ISO/HEVC",
        VideoCodec::Av1 => "V_AV1",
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

    let clusters = plan_clusters(snapshot);
    let clusters_len: u64 = clusters.iter().map(|c| c.element_len()).sum();

    // Segment payload offsets (SeekHead -> Info -> Tracks -> Clusters -> Cues). Iterate the
    // SeekHead layout until its own size stops changing so byte offsets converge exactly.
    let mut seek_head_len = 0usize;
    let (seek_head_elem, cues_elem) = loop {
        let info_pos = seek_head_len as u64;
        let tracks_pos = info_pos + info_elem.len() as u64;
        let mut cursor = tracks_pos + tracks_elem.len() as u64;

        let mut cue_positions = Vec::with_capacity(clusters.len());
        for c in &clusters {
            cue_positions.push((c.ts_ms, cursor));
            cursor += c.element_len();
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

    let segment_payload_len = seek_head_elem.len() as u64
        + info_elem.len() as u64
        + tracks_elem.len() as u64
        + clusters_len
        + cues_elem.len() as u64;

    write_atomically(path, |f| {
        f.write_all(&ebml_header)?;
        write_ebml_id(f, 0x18538067)?; // Segment
        f.write_all(&encode_vint_size(segment_payload_len))?;
        f.write_all(&seek_head_elem)?;
        f.write_all(&info_elem)?;
        f.write_all(&tracks_elem)?;

        let mut cw = CountingWriter { inner: &mut *f, written: 0 };
        for cluster in &clusters {
            write_ebml_id(&mut cw, 0x1F43B675)?;
            cw.write_all(&encode_vint_size(cluster.body_len))?;
            cw.write_all(&cluster_timestamp_elem(cluster.ts_ms))?;
            for block in &cluster.blocks {
                cw.write_all(&[0xA3])?;
                cw.write_all(&encode_vint_size(4 + block.data_len as u64))?;
                cw.write_all(&[0x80 | block.track_num])?;
                cw.write_all(&block.rel_ts.to_be_bytes())?;
                cw.write_all(&[if block.keyframe { 0x80 } else { 0x00 }])?;
                match block.source {
                    BlockSource::Video(i) => {
                        write_video_sample(&mut cw, &snapshot.video_packets[i].data, h.codec)?
                    }
                    BlockSource::Audio(t, i) => {
                        cw.write_all(&snapshot.audio_tracks[t].packets[i].data)?
                    }
                }
            }
        }
        let written = cw.written;
        if written != clusters_len {
            return Err(KloppingError::Encoder(format!(
                "MKV layout mismatch: planned {clusters_len} cluster bytes, wrote {written}"
            )));
        }
        f.write_all(&cues_elem)?;
        Ok(())
    })
}

fn write_seek_entry(dst: &mut Vec<u8>, target_id: &[u8], position: u64) {
    let entry = ebml_master(0x4DBB, |s| {
        ebml_bin(s, 0x53AB, target_id);
        ebml_uint(s, 0x53AC, position);
    });
    dst.extend_from_slice(&entry);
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

/// Extract audio track names in track order from a Matroska (`.mkv`) file's `Tracks` element.
pub fn read_mkv_audio_track_names(path: &Path) -> Vec<String> {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    // Tracks header lives near the front of Matroska files (and always at the front of Klopping MKVs).
    let mut buf = vec![0u8; 256 * 1024];
    let Ok(n) = file.read(&mut buf) else {
        return Vec::new();
    };
    buf.truncate(n);

    // Walk top-level EBML elements until Segment (0x18538067), then find Tracks (0x1654AE6B).
    let mut pos = 0usize;
    let mut tracks_slice: Option<&[u8]> = None;
    while pos < buf.len() {
        let Some((id, id_len)) = read_ebml_id(&buf[pos..]) else {
            break;
        };
        let Some((size, sz_len, unknown)) = read_ebml_vint_size(&buf[pos + id_len..]) else {
            break;
        };
        let body_start = pos + id_len + sz_len;
        if id == 0x18538067 {
            // Segment: descend into its children
            let seg_end = if unknown {
                buf.len()
            } else {
                body_start.saturating_add(size as usize).min(buf.len())
            };
            let mut cpos = body_start;
            while cpos < seg_end {
                let Some((cid, cid_len)) = read_ebml_id(&buf[cpos..seg_end]) else {
                    break;
                };
                let Some((csize, csz_len, cunk)) = read_ebml_vint_size(&buf[cpos + cid_len..seg_end]) else {
                    break;
                };
                let cbody = cpos + cid_len + csz_len;
                let cend = if cunk {
                    seg_end
                } else {
                    cbody.saturating_add(csize as usize).min(seg_end)
                };
                if cid == 0x1654AE6B {
                    tracks_slice = Some(&buf[cbody..cend]);
                    break;
                }
                if cid == 0x1F43B675 {
                    // Reached first Cluster without finding Tracks
                    break;
                }
                if cend <= cpos {
                    break;
                }
                cpos = cend;
            }
            break;
        }
        let next = if unknown {
            buf.len()
        } else {
            body_start.saturating_add(size as usize)
        };
        if next <= pos {
            break;
        }
        pos = next;
    }

    let Some(tracks_data) = tracks_slice else {
        return Vec::new();
    };

    let mut names = Vec::new();
    let mut tpos = 0usize;
    while tpos < tracks_data.len() {
        let Some((tid, tid_len)) = read_ebml_id(&tracks_data[tpos..]) else {
            break;
        };
        let Some((tsize, tsz_len, _)) = read_ebml_vint_size(&tracks_data[tpos + tid_len..]) else {
            break;
        };
        let tbody = tpos + tid_len + tsz_len;
        let tend = tbody.saturating_add(tsize as usize).min(tracks_data.len());
        if tid == 0xAE {
            let entry = &tracks_data[tbody..tend];
            let mut track_type: Option<u64> = None;
            let mut name = String::new();
            let mut epos = 0usize;
            while epos < entry.len() {
                let Some((eid, eid_len)) = read_ebml_id(&entry[epos..]) else {
                    break;
                };
                let Some((esize, esz_len, _)) = read_ebml_vint_size(&entry[epos + eid_len..]) else {
                    break;
                };
                let ebody = epos + eid_len + esz_len;
                let eend = ebody.saturating_add(esize as usize).min(entry.len());
                if eid == 0x83 {
                    let mut v = 0u64;
                    for &b in &entry[ebody..eend] {
                        v = (v << 8) | b as u64;
                    }
                    track_type = Some(v);
                } else if eid == 0x536E {
                    name = String::from_utf8_lossy(&entry[ebody..eend]).trim().to_string();
                }
                if eend <= epos {
                    break;
                }
                epos = eend;
            }
            if track_type == Some(2) {
                names.push(name);
            }
        }
        if tend <= tpos {
            break;
        }
        tpos = tend;
    }
    names
}

fn read_ebml_id(data: &[u8]) -> Option<(u32, usize)> {
    let first = *data.first()?;
    if first == 0 {
        return None;
    }
    let width = (first.leading_zeros() as usize) + 1;
    if width > 4 || width > data.len() {
        return None;
    }
    let mut id = 0u32;
    for &b in &data[..width] {
        id = (id << 8) | b as u32;
    }
    Some((id, width))
}

fn read_ebml_vint_size(data: &[u8]) -> Option<(u64, usize, bool)> {
    let first = *data.first()?;
    if first == 0 {
        return None;
    }
    let width = (first.leading_zeros() as usize) + 1;
    if width > 8 || width > data.len() {
        return None;
    }
    let mask = if width == 8 { 0u8 } else { (1u8 << (8 - width)) - 1 };
    let mut val = (first & mask) as u64;
    for &b in &data[1..width] {
        val = (val << 8) | b as u64;
    }
    let all_ones = (1u64 << (7 * width)) - 1;
    Some((val, width, val == all_ones))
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
