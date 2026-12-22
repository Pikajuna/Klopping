use crate::bitstream::{build_codec_config, video_sample_len, write_video_sample};
use crate::replay_buffer::{ReplayAudioTrack, ReplaySnapshot};
use crate::HNS_PER_SEC;
use klopping_core::config::{VideoCodec, VideoContainer};
use klopping_core::{KloppingError, Result};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Fast-start MP4 muxer for already-encoded H.264/HEVC/AV1 + AAC packets, written in a
/// single pass with zero re-encoding.
///
/// Every packet's size and timestamp is already known from the replay snapshot, so the
/// complete `moov` index (with final chunk offsets) is built in memory first and the file is
/// written front to back: `ftyp`, `moov`, then `mdat` streamed straight from the snapshot.
/// That is one write of the clip, with no temporary copy and no `moov` relocation pass.
pub fn write_replay_mp4(snapshot: &ReplaySnapshot, output_path: &Path) -> Result<()> {
    write_replay_isobmff(snapshot, output_path, VideoContainer::Mp4)
}

/// Fast-start QuickTime `.mov` muxer: the same layout with the QuickTime `qt  ` brand.
pub fn write_replay_mov(snapshot: &ReplaySnapshot, output_path: &Path) -> Result<()> {
    write_replay_isobmff(snapshot, output_path, VideoContainer::Mov)
}

/// Fast-start audio-only MP4 (`.m4a`) muxer for a single AAC track, preserving its start
/// offset relative to `base_pts_100ns` so browser `<audio>` playback stays aligned with video.
pub fn write_audio_only_mp4(
    track: &ReplayAudioTrack,
    base_pts_100ns: i64,
    output_path: &Path,
) -> Result<()> {
    let rate = track.info.sample_rate.max(1);
    let packets: Vec<usize> = (0..track.packets.len())
        .filter(|&i| !track.packets[i].data.is_empty())
        .collect();
    if packets.is_empty() {
        return Err(KloppingError::Encoder("No audio packets to write".into()));
    }
    let first_rel = (track.packets[packets[0]].pts_100ns - base_pts_100ns).max(0);
    let mut plan = TrackPlan {
        timescale: rate,
        sizes: Vec::with_capacity(packets.len()),
        deltas: Vec::with_capacity(packets.len()),
        sync: None,
        chunks: Vec::new(),
        start_offset: to_timescale(first_rel, MOVIE_TIMESCALE) as u64,
        sources: Vec::with_capacity(packets.len()),
    };
    let mut times = Vec::with_capacity(packets.len());
    for &i in &packets {
        let pkt = &track.packets[i];
        let d = to_timescale(pkt.duration_100ns, rate);
        plan.sizes.push(pkt.data.len() as u32);
        plan.deltas.push(if d > 0 { d as u32 } else { 1024 });
        plan.sources.push(SampleRef::Audio(0, i));
        times.push(pkt.pts_100ns - base_pts_100ns);
    }

    let mut offset = 0u64;
    let mut first = 0usize;
    let mut window_end = CHUNK_SPAN_100NS;
    while first < times.len() {
        let mut end = first;
        while end < times.len() && times[end] < window_end {
            end += 1;
        }
        if end > first {
            plan.chunks.push((first, end - first, offset));
            offset += plan.sizes[first..end].iter().map(|&s| s as u64).sum::<u64>();
            first = end;
        }
        window_end += CHUNK_SPAN_100NS;
    }
    let payload_len = offset;

    let mut ftyp = Vec::new();
    bx(&mut ftyp, b"ftyp", |b| {
        b.extend_from_slice(b"M4A ");
        u32be(b, 0x200);
        for brand in [b"M4A ", b"isom", b"iso2", b"mp41"] {
            b.extend_from_slice(brand);
        }
    });

    let large = payload_len + 16 * 1024 * 1024 > u32::MAX as u64;
    let mdat_header_len: u64 = if large { 16 } else { 8 };
    let build_audio_moov = |mdat_payload_start: u64| {
        let duration = plan.movie_duration();
        let mut moov = Vec::with_capacity(16 * 1024);
        bx(&mut moov, b"moov", |m| {
            write_mvhd(m, duration, 2);
            write_trak(
                m,
                &TrakParams {
                    track_id: 1,
                    flags: 3,
                    alternate_group: 0,
                    is_audio: true,
                    width: 0,
                    height: 0,
                    handler_name: &track.info.name,
                },
                &plan,
                |sd| write_audio_entry(sd, 1, &track.info),
                mdat_payload_start,
                large,
            );
        });
        moov
    };

    let moov_len = build_audio_moov(0).len() as u64;
    let mdat_payload_start = ftyp.len() as u64 + moov_len + mdat_header_len;
    let moov = build_audio_moov(mdat_payload_start);
    debug_assert_eq!(moov.len() as u64, moov_len);

    write_atomically(output_path, |w| {
        w.write_all(&ftyp)?;
        w.write_all(&moov)?;
        if large {
            w.write_all(&1u32.to_be_bytes())?;
            w.write_all(b"mdat")?;
            w.write_all(&(payload_len + 16).to_be_bytes())?;
        } else {
            w.write_all(&((payload_len + 8) as u32).to_be_bytes())?;
            w.write_all(b"mdat")?;
        }
        let mut cw = CountingWriter { inner: w, written: 0 };
        for source in &plan.sources {
            if let SampleRef::Audio(_, i) = *source {
                cw.write_all(&track.packets[i].data)?;
            }
        }
        if cw.written != payload_len {
            return Err(KloppingError::Encoder(format!(
                "M4A layout mismatch: planned {payload_len} bytes, wrote {}",
                cw.written
            )));
        }
        Ok(())
    })
}

/// Extract audio track handler names in track order from an MP4/MOV file's `moov` box.
pub fn read_mp4_audio_track_names(path: &Path) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    let file_len = meta.len();
    let Ok(top) = read_top_level_boxes(&mut file, file_len) else {
        return Vec::new();
    };
    let Some(moov) = top.iter().find(|b| &b.kind == b"moov") else {
        return Vec::new();
    };
    // Cap moov read to 32 MiB to stay safe on malformed files.
    if moov.size < 8 || moov.size > 32 * 1024 * 1024 {
        return Vec::new();
    }
    let mut buf = vec![0u8; moov.size as usize];
    if file.seek(SeekFrom::Start(moov.offset)).is_err() || file.read_exact(&mut buf).is_err() {
        return Vec::new();
    }
    let Some(moov_body) = box_payload(&buf) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for (kind, trak_body) in iter_child_boxes(moov_body) {
        if &kind != b"trak" {
            continue;
        }
        for (mk, mdia_body) in iter_child_boxes(trak_body) {
            if &mk != b"mdia" {
                continue;
            }
            for (hk, hdlr_body) in iter_child_boxes(mdia_body) {
                if &hk != b"hdlr" || hdlr_body.len() < 24 {
                    continue;
                }
                // FullBox header (4) + pre_defined (4) + handler_type (4) + reserved (12) + name
                let handler_type = &hdlr_body[8..12];
                if handler_type == b"soun" {
                    let raw = &hdlr_body[24..];
                    let name = parse_hdlr_name(raw);
                    names.push(name);
                }
            }
        }
    }
    names
}

fn box_payload(raw_box: &[u8]) -> Option<&[u8]> {
    if raw_box.len() < 8 {
        return None;
    }
    let size = u32::from_be_bytes([raw_box[0], raw_box[1], raw_box[2], raw_box[3]]) as usize;
    let hdr_len = if size == 1 { 16 } else { 8 };
    raw_box.get(hdr_len..)
}

fn iter_child_boxes(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let raw_size = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as u64;
        let kind = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (size, hdr_len) = if raw_size == 1 {
            if pos + 16 > data.len() {
                break;
            }
            let ext = u64::from_be_bytes(data[pos + 8..pos + 16].try_into().unwrap());
            (ext as usize, 16)
        } else if raw_size == 0 {
            (data.len() - pos, 8)
        } else {
            (raw_size as usize, 8)
        };
        if size < hdr_len || pos + size > data.len() {
            break;
        }
        out.push((kind, &data[pos + hdr_len..pos + size]));
        pos += size;
    }
    out
}

fn parse_hdlr_name(raw: &[u8]) -> String {
    if raw.is_empty() {
        return String::new();
    }
    // QuickTime `.mov` sometimes prefixes handler name with a 1-byte Pascal length.
    if raw.len() >= 2 && (raw[0] as usize) == raw.len() - 1 && raw[0] > 0 && raw[0] < 0x20 {
        let s = String::from_utf8_lossy(&raw[1..]).trim_end_matches('\0').trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).trim().to_string()
}

/// `<file>.part` next to the output, renamed over it once complete.
pub(crate) fn part_path(output_path: &Path) -> PathBuf {
    let mut name = output_path.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// Write to `<output>.part`, then rename into place, so a crash or full disk never leaves a
/// truncated clip under the real name.
pub(crate) fn write_atomically(
    output_path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
) -> Result<()> {
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = part_path(output_path);
    let res = (|| -> Result<()> {
        let file = File::create(&tmp)?;
        let mut w = BufWriter::with_capacity(1024 * 1024, file);
        write(&mut w)?;
        w.flush()?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        Ok(())
    })();
    if let Err(err) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if output_path.exists() {
        let _ = std::fs::remove_file(output_path);
    }
    std::fs::rename(&tmp, output_path)?;
    Ok(())
}

/// AAC AudioSpecificConfig from Media Foundation's `MF_MT_USER_DATA` (a 12-byte
/// HEAACWAVEINFO tail followed by the ASC), or a 48 kHz stereo AAC-LC default.
pub(crate) fn aac_audio_specific_config(user_data: &[u8]) -> Vec<u8> {
    if user_data.len() >= 14 {
        user_data[12..].to_vec()
    } else if user_data.len() == 2 {
        user_data.to_vec()
    } else {
        vec![0x11, 0x90]
    }
}

const MOVIE_TIMESCALE: u32 = 1000;
const VIDEO_TIMESCALE: u32 = 90_000;
/// Samples are interleaved in chunks of this much media time.
const CHUNK_SPAN_100NS: i64 = HNS_PER_SEC / 2;

#[derive(Clone, Copy)]
enum SampleRef {
    Video(usize),
    Audio(usize, usize),
}

struct TrackPlan {
    timescale: u32,
    sizes: Vec<u32>,
    deltas: Vec<u32>,
    /// 1-based sample numbers of sync samples (video only).
    sync: Option<Vec<u32>>,
    /// (first sample index, sample count, offset relative to the mdat payload start)
    chunks: Vec<(usize, usize, u64)>,
    /// Silence before the first sample, in movie timescale (audio edit list).
    start_offset: u64,
    /// Indices into the snapshot's packet list for each sample.
    sources: Vec<SampleRef>,
}

impl TrackPlan {
    fn media_duration(&self) -> u64 {
        self.deltas.iter().map(|&d| d as u64).sum()
    }
    fn movie_duration(&self) -> u64 {
        self.start_offset + self.media_duration() * MOVIE_TIMESCALE as u64 / self.timescale as u64
    }
}

fn to_timescale(hns: i64, timescale: u32) -> i64 {
    ((hns as i128 * timescale as i128) / HNS_PER_SEC as i128) as i64
}

/// Lay out every track: sample sizes, durations, sync samples and the interleaved chunk
/// order. Offsets are relative to the start of the `mdat` payload.
fn plan_tracks(snapshot: &ReplaySnapshot) -> (Vec<TrackPlan>, Vec<(usize, usize, usize)>, u64) {
    let base = snapshot.start_pts_100ns;
    let codec = snapshot.header.codec;
    let fps = snapshot.header.fps.max(1) as i64;

    // Video: skip packets that are empty once converted (e.g. parameter sets only).
    let video: Vec<(usize, u32)> = snapshot
        .video_packets
        .iter()
        .enumerate()
        .map(|(i, p)| (i, video_sample_len(&p.data, codec) as u32))
        .filter(|(_, len)| *len > 0)
        .collect();
    let mut vplan = TrackPlan {
        timescale: VIDEO_TIMESCALE,
        sizes: Vec::with_capacity(video.len()),
        deltas: Vec::with_capacity(video.len()),
        sync: Some(Vec::new()),
        chunks: Vec::new(),
        start_offset: 0,
        sources: Vec::with_capacity(video.len()),
    };
    let video_ts: Vec<i64> = {
        let mut last = -1i64;
        video
            .iter()
            .map(|(i, _)| {
                let t = to_timescale(snapshot.video_packets[*i].pts_100ns - base, VIDEO_TIMESCALE)
                    .max(last + 1);
                last = t;
                t
            })
            .collect()
    };
    for (n, (i, len)) in video.iter().enumerate() {
        let pkt = &snapshot.video_packets[*i];
        let delta = match video_ts.get(n + 1) {
            Some(next) => next - video_ts[n],
            None => {
                let d = if pkt.duration_100ns > 0 {
                    pkt.duration_100ns
                } else {
                    HNS_PER_SEC / fps
                };
                to_timescale(d, VIDEO_TIMESCALE).max(1)
            }
        };
        vplan.sizes.push(*len);
        vplan.deltas.push(delta.clamp(1, u32::MAX as i64) as u32);
        if pkt.is_keyframe {
            vplan.sync.as_mut().unwrap().push(n as u32 + 1);
        }
        vplan.sources.push(SampleRef::Video(*i));
    }
    // Every sample is a sync sample: omit `stss` (that is what it means when absent).
    if vplan.sync.as_ref().is_some_and(|s| s.len() == vplan.sizes.len()) {
        vplan.sync = None;
    }

    let mut plans = vec![vplan];
    // Media timestamps (100 ns, relative) per sample for interleaving.
    let mut sample_times: Vec<Vec<i64>> = vec![video
        .iter()
        .map(|(i, _)| snapshot.video_packets[*i].pts_100ns - base)
        .collect()];

    for (t, track) in snapshot.audio_tracks.iter().enumerate() {
        let rate = track.info.sample_rate.max(1);
        let packets: Vec<usize> = (0..track.packets.len())
            .filter(|&i| !track.packets[i].data.is_empty())
            .collect();
        let first_rel = packets
            .first()
            .map(|&i| (track.packets[i].pts_100ns - base).max(0))
            .unwrap_or(0);
        let mut plan = TrackPlan {
            timescale: rate,
            sizes: Vec::with_capacity(packets.len()),
            deltas: Vec::with_capacity(packets.len()),
            sync: None,
            chunks: Vec::new(),
            start_offset: to_timescale(first_rel, MOVIE_TIMESCALE) as u64,
            sources: Vec::with_capacity(packets.len()),
        };
        for &i in &packets {
            let pkt = &track.packets[i];
            let d = to_timescale(pkt.duration_100ns, rate);
            plan.sizes.push(pkt.data.len() as u32);
            plan.deltas.push(if d > 0 { d as u32 } else { 1024 });
            plan.sources.push(SampleRef::Audio(t, i));
        }
        sample_times.push(
            packets
                .iter()
                .map(|&i| track.packets[i].pts_100ns - base)
                .collect(),
        );
        plans.push(plan);
    }

    // Interleave: for each half-second window, one chunk per track holding the samples
    // whose timestamps fall before the window end.
    let mut order: Vec<(usize, usize, usize)> = Vec::new(); // (track, first, count)
    let mut next = vec![0usize; plans.len()];
    let mut offset = 0u64;
    let mut window_end = CHUNK_SPAN_100NS;
    loop {
        let mut remaining = false;
        for (ti, plan) in plans.iter_mut().enumerate() {
            let times = &sample_times[ti];
            let first = next[ti];
            let mut end = first;
            while end < times.len() && times[end] < window_end {
                end += 1;
            }
            if end > first {
                plan.chunks.push((first, end - first, offset));
                offset += plan.sizes[first..end].iter().map(|&s| s as u64).sum::<u64>();
                order.push((ti, first, end - first));
                next[ti] = end;
            }
            if next[ti] < times.len() {
                remaining = true;
            }
        }
        if !remaining {
            break;
        }
        window_end += CHUNK_SPAN_100NS;
    }
    (plans, order, offset)
}

// ---------------------------------------------------------------------------------------
// Box writing
// ---------------------------------------------------------------------------------------

fn bx(dst: &mut Vec<u8>, kind: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let start = dst.len();
    dst.extend_from_slice(&[0, 0, 0, 0]);
    dst.extend_from_slice(kind);
    body(dst);
    let size = (dst.len() - start) as u32;
    dst[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

fn full_box(dst: &mut Vec<u8>, kind: &[u8; 4], version: u8, flags: u32, body: impl FnOnce(&mut Vec<u8>)) {
    bx(dst, kind, |b| {
        b.push(version);
        b.extend_from_slice(&flags.to_be_bytes()[1..]);
        body(b);
    });
}

fn u16be(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_be_bytes());
}
fn u32be(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_be_bytes());
}
fn u64be(b: &mut Vec<u8>, v: u64) {
    b.extend_from_slice(&v.to_be_bytes());
}

const UNITY_MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn matrix(b: &mut Vec<u8>) {
    for v in UNITY_MATRIX {
        u32be(b, v);
    }
}

fn write_ftyp(dst: &mut Vec<u8>, container: VideoContainer, codec: VideoCodec) {
    bx(dst, b"ftyp", |b| {
        if container == VideoContainer::Mov {
            b.extend_from_slice(b"qt  ");
            u32be(b, 0x2005_0300);
            b.extend_from_slice(b"qt  ");
        } else {
            b.extend_from_slice(b"isom");
            u32be(b, 0x200);
            for brand in [b"isom", b"iso2", b"mp41"] {
                b.extend_from_slice(brand);
            }
            match codec {
                VideoCodec::H264 => b.extend_from_slice(b"avc1"),
                VideoCodec::Av1 => b.extend_from_slice(b"av01"),
                VideoCodec::Hevc => {}
            }
        }
    });
}

/// Version-0 time fields when they fit in 32 bits, else version 1.
fn needs_v1(duration: u64) -> bool {
    duration > u32::MAX as u64
}

fn write_mvhd(dst: &mut Vec<u8>, duration: u64, next_track_id: u32) {
    let v1 = needs_v1(duration);
    full_box(dst, b"mvhd", v1 as u8, 0, |b| {
        if v1 {
            u64be(b, 0);
            u64be(b, 0);
            u32be(b, MOVIE_TIMESCALE);
            u64be(b, duration);
        } else {
            u32be(b, 0);
            u32be(b, 0);
            u32be(b, MOVIE_TIMESCALE);
            u32be(b, duration as u32);
        }
        u32be(b, 0x0001_0000); // rate 1.0
        u16be(b, 0x0100); // volume 1.0
        b.extend_from_slice(&[0; 10]);
        matrix(b);
        b.extend_from_slice(&[0; 24]);
        u32be(b, next_track_id);
    });
}

struct TrakParams<'a> {
    track_id: u32,
    flags: u32,
    alternate_group: u16,
    is_audio: bool,
    width: u32,
    height: u32,
    handler_name: &'a str,
}

fn write_tkhd(dst: &mut Vec<u8>, p: &TrakParams<'_>, duration: u64) {
    let v1 = needs_v1(duration);
    full_box(dst, b"tkhd", v1 as u8, p.flags, |b| {
        if v1 {
            u64be(b, 0);
            u64be(b, 0);
            u32be(b, p.track_id);
            u32be(b, 0);
            u64be(b, duration);
        } else {
            u32be(b, 0);
            u32be(b, 0);
            u32be(b, p.track_id);
            u32be(b, 0);
            u32be(b, duration as u32);
        }
        b.extend_from_slice(&[0; 8]);
        u16be(b, 0); // layer
        u16be(b, p.alternate_group);
        u16be(b, if p.is_audio { 0x0100 } else { 0 });
        u16be(b, 0);
        matrix(b);
        u32be(b, p.width << 16);
        u32be(b, p.height << 16);
    });
}

fn write_mdhd(dst: &mut Vec<u8>, timescale: u32, duration: u64) {
    let v1 = needs_v1(duration);
    full_box(dst, b"mdhd", v1 as u8, 0, |b| {
        if v1 {
            u64be(b, 0);
            u64be(b, 0);
            u32be(b, timescale);
            u64be(b, duration);
        } else {
            u32be(b, 0);
            u32be(b, 0);
            u32be(b, timescale);
            u32be(b, duration as u32);
        }
        u16be(b, 0x55C4); // language "und"
        u16be(b, 0);
    });
}

fn write_hdlr(dst: &mut Vec<u8>, handler: &[u8; 4], name: &str) {
    full_box(dst, b"hdlr", 0, 0, |b| {
        u32be(b, 0);
        b.extend_from_slice(handler);
        b.extend_from_slice(&[0; 12]);
        b.extend_from_slice(name.as_bytes());
        b.push(0);
    });
}

fn write_colr(dst: &mut Vec<u8>, container: VideoContainer) {
    // BT.709 primaries / transfer / matrix, limited range: what the encoder is told to emit.
    bx(dst, b"colr", |b| {
        if container == VideoContainer::Mov {
            b.extend_from_slice(b"nclc");
            u16be(b, 1);
            u16be(b, 1);
            u16be(b, 1);
        } else {
            b.extend_from_slice(b"nclx");
            u16be(b, 1);
            u16be(b, 1);
            u16be(b, 1);
            b.push(0); // full_range_flag = 0
        }
    });
}

fn write_video_entry(
    dst: &mut Vec<u8>,
    snapshot: &ReplaySnapshot,
    codec_config: &[u8],
    container: VideoContainer,
) {
    let h = &snapshot.header;
    let (entry, config_box): (&[u8; 4], &[u8; 4]) = match h.codec {
        VideoCodec::H264 => (b"avc1", b"avcC"),
        VideoCodec::Hevc => (b"hvc1", b"hvcC"),
        VideoCodec::Av1 => (b"av01", b"av1C"),
    };
    bx(dst, entry, |b| {
        b.extend_from_slice(&[0; 6]);
        u16be(b, 1); // data_reference_index
        b.extend_from_slice(&[0; 16]);
        u16be(b, h.width.min(u16::MAX as u32) as u16);
        u16be(b, h.height.min(u16::MAX as u32) as u16);
        u32be(b, 0x0048_0000); // 72 dpi
        u32be(b, 0x0048_0000);
        u32be(b, 0);
        u16be(b, 1); // frame_count
        let mut compressor = [0u8; 32];
        let name = b"Klopping";
        compressor[0] = name.len() as u8;
        compressor[1..1 + name.len()].copy_from_slice(name);
        b.extend_from_slice(&compressor);
        u16be(b, 0x0018); // depth
        u16be(b, 0xFFFF); // pre_defined = -1
        bx(b, config_box, |c| c.extend_from_slice(codec_config));
        write_colr(b, container);
        bx(b, b"pasp", |c| {
            u32be(c, 1);
            u32be(c, 1);
        });
    });
}

fn descriptor(dst: &mut Vec<u8>, tag: u8, body: impl FnOnce(&mut Vec<u8>)) {
    let mut inner = Vec::new();
    body(&mut inner);
    dst.push(tag);
    // Four-byte length form, as most muxers write it.
    let len = inner.len() as u32;
    dst.extend_from_slice(&[
        0x80 | ((len >> 21) & 0x7F) as u8,
        0x80 | ((len >> 14) & 0x7F) as u8,
        0x80 | ((len >> 7) & 0x7F) as u8,
        (len & 0x7F) as u8,
    ]);
    dst.extend_from_slice(&inner);
}

fn write_audio_entry(dst: &mut Vec<u8>, track_id: u32, info: &crate::replay_buffer::AudioTrackInfo) {
    let asc = aac_audio_specific_config(&info.user_data);
    let avg_bitrate = info.avg_bytes_per_sec.saturating_mul(8);
    bx(dst, b"mp4a", |b| {
        b.extend_from_slice(&[0; 6]);
        u16be(b, 1); // data_reference_index
        b.extend_from_slice(&[0; 8]);
        u16be(b, info.channels.min(u16::MAX as u32) as u16);
        u16be(b, 16); // sample size
        u32be(b, 0);
        u32be(b, info.sample_rate.min(u16::MAX as u32) << 16);
        full_box(b, b"esds", 0, 0, |e| {
            descriptor(e, 0x03, |es| {
                u16be(es, track_id as u16);
                es.push(0);
                descriptor(es, 0x04, |dc| {
                    dc.push(0x40); // MPEG-4 Audio
                    dc.push(0x15); // AudioStream, upstream=0, reserved=1
                    dc.extend_from_slice(&[0, 0x18, 0]); // bufferSizeDB 6144
                    u32be(dc, avg_bitrate);
                    u32be(dc, avg_bitrate);
                    descriptor(dc, 0x05, |dsi| dsi.extend_from_slice(&asc));
                });
                descriptor(es, 0x06, |sl| sl.push(0x02));
            });
        });
    });
}

fn write_sample_tables(dst: &mut Vec<u8>, plan: &TrackPlan, mdat_payload_start: u64, use_co64: bool) {
    // stts: run-length (count, delta)
    full_box(dst, b"stts", 0, 0, |b| {
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for &d in &plan.deltas {
            match runs.last_mut() {
                Some((n, last)) if *last == d => *n += 1,
                _ => runs.push((1, d)),
            }
        }
        u32be(b, runs.len() as u32);
        for (n, d) in runs {
            u32be(b, n);
            u32be(b, d);
        }
    });
    if let Some(sync) = &plan.sync {
        full_box(dst, b"stss", 0, 0, |b| {
            u32be(b, sync.len() as u32);
            for &s in sync {
                u32be(b, s);
            }
        });
    }
    full_box(dst, b"stsz", 0, 0, |b| {
        u32be(b, 0);
        u32be(b, plan.sizes.len() as u32);
        for &s in &plan.sizes {
            u32be(b, s);
        }
    });
    full_box(dst, b"stsc", 0, 0, |b| {
        let mut runs: Vec<(u32, u32)> = Vec::new(); // (first_chunk, samples_per_chunk)
        for (ci, (_, count, _)) in plan.chunks.iter().enumerate() {
            if runs.last().map(|r| r.1) != Some(*count as u32) {
                runs.push((ci as u32 + 1, *count as u32));
            }
        }
        u32be(b, runs.len() as u32);
        for (first, count) in runs {
            u32be(b, first);
            u32be(b, count);
            u32be(b, 1);
        }
    });
    if use_co64 {
        full_box(dst, b"co64", 0, 0, |b| {
            u32be(b, plan.chunks.len() as u32);
            for (_, _, off) in &plan.chunks {
                u64be(b, mdat_payload_start + off);
            }
        });
    } else {
        full_box(dst, b"stco", 0, 0, |b| {
            u32be(b, plan.chunks.len() as u32);
            for (_, _, off) in &plan.chunks {
                u32be(b, (mdat_payload_start + off) as u32);
            }
        });
    }
}

fn write_trak(
    dst: &mut Vec<u8>,
    p: &TrakParams<'_>,
    plan: &TrackPlan,
    stsd_entry: impl FnOnce(&mut Vec<u8>),
    mdat_payload_start: u64,
    use_co64: bool,
) {
    bx(dst, b"trak", |t| {
        write_tkhd(t, p, plan.movie_duration());
        if plan.start_offset > 0 {
            // Start the track after `start_offset` of nothing so it stays in sync with video.
            bx(t, b"edts", |e| {
                full_box(e, b"elst", 0, 0, |l| {
                    u32be(l, 2);
                    u32be(l, plan.start_offset.min(u32::MAX as u64) as u32);
                    u32be(l, u32::MAX); // media_time = -1: empty edit
                    u32be(l, 0x0001_0000);
                    let media_movie = plan.media_duration() * MOVIE_TIMESCALE as u64
                        / plan.timescale as u64;
                    u32be(l, media_movie.min(u32::MAX as u64) as u32);
                    u32be(l, 0);
                    u32be(l, 0x0001_0000);
                });
            });
        }
        bx(t, b"mdia", |m| {
            write_mdhd(m, plan.timescale, plan.media_duration());
            if p.is_audio {
                write_hdlr(m, b"soun", p.handler_name);
            } else {
                write_hdlr(m, b"vide", p.handler_name);
            }
            bx(m, b"minf", |mi| {
                if p.is_audio {
                    full_box(mi, b"smhd", 0, 0, |s| u32be(s, 0));
                } else {
                    full_box(mi, b"vmhd", 0, 1, |v| v.extend_from_slice(&[0; 8]));
                }
                bx(mi, b"dinf", |d| {
                    full_box(d, b"dref", 0, 0, |r| {
                        u32be(r, 1);
                        full_box(r, b"url ", 0, 1, |_| {});
                    });
                });
                bx(mi, b"stbl", |st| {
                    full_box(st, b"stsd", 0, 0, |sd| {
                        u32be(sd, 1);
                        stsd_entry(sd);
                    });
                    write_sample_tables(st, plan, mdat_payload_start, use_co64);
                });
            });
        });
    });
}

fn build_moov(
    snapshot: &ReplaySnapshot,
    plans: &[TrackPlan],
    codec_config: &[u8],
    container: VideoContainer,
    mdat_payload_start: u64,
    use_co64: bool,
) -> Vec<u8> {
    let h = &snapshot.header;
    let duration = plans.iter().map(|p| p.movie_duration()).max().unwrap_or(0);
    let mut moov = Vec::with_capacity(64 * 1024);
    bx(&mut moov, b"moov", |m| {
        write_mvhd(m, duration, plans.len() as u32 + 1);
        write_trak(
            m,
            &TrakParams {
                track_id: 1,
                flags: 3,
                alternate_group: 0,
                is_audio: false,
                width: h.width,
                height: h.height,
                handler_name: "Klopping Video",
            },
            &plans[0],
            |sd| write_video_entry(sd, snapshot, codec_config, container),
            mdat_payload_start,
            use_co64,
        );
        for (t, track) in snapshot.audio_tracks.iter().enumerate() {
            let track_id = t as u32 + 2;
            // All audio tracks share one alternate group and only the first (the master
            // mix) is enabled, so players play the mix instead of every track at once.
            // Editors still import each track.
            write_trak(
                m,
                &TrakParams {
                    track_id,
                    flags: if t == 0 { 3 } else { 2 },
                    alternate_group: 1,
                    is_audio: true,
                    width: 0,
                    height: 0,
                    handler_name: &track.info.name,
                },
                &plans[t + 1],
                |sd| write_audio_entry(sd, track_id, &track.info),
                mdat_payload_start,
                use_co64,
            );
        }
    });
    moov
}

fn write_replay_isobmff(
    snapshot: &ReplaySnapshot,
    output_path: &Path,
    container: VideoContainer,
) -> Result<()> {
    if snapshot.video_packets.is_empty() {
        return Err(KloppingError::Encoder("No video packets to write".into()));
    }
    let codec = snapshot.header.codec;
    let codec_config = build_codec_config(snapshot)?;
    let (plans, order, payload_len) = plan_tracks(snapshot);
    if plans[0].sizes.is_empty() {
        return Err(KloppingError::Encoder("No video frames to write".into()));
    }

    let mut ftyp = Vec::new();
    write_ftyp(&mut ftyp, container, codec);

    // 64-bit chunk offsets / mdat size only when the file can pass 4 GiB.
    let large = payload_len + 16 * 1024 * 1024 > u32::MAX as u64;
    let mdat_header_len: u64 = if large { 16 } else { 8 };
    // Box sizes do not depend on offset values, so measure moov once, then build it for real.
    let moov_len = build_moov(snapshot, &plans, &codec_config, container, 0, large).len() as u64;
    let mdat_payload_start = ftyp.len() as u64 + moov_len + mdat_header_len;
    let moov = build_moov(
        snapshot,
        &plans,
        &codec_config,
        container,
        mdat_payload_start,
        large,
    );
    debug_assert_eq!(moov.len() as u64, moov_len);

    write_atomically(output_path, |w| {
        w.write_all(&ftyp)?;
        w.write_all(&moov)?;
        if large {
            w.write_all(&1u32.to_be_bytes())?;
            w.write_all(b"mdat")?;
            w.write_all(&(payload_len + 16).to_be_bytes())?;
        } else {
            w.write_all(&((payload_len + 8) as u32).to_be_bytes())?;
            w.write_all(b"mdat")?;
        }
        let mut cw = CountingWriter { inner: w, written: 0 };
        for (track, first, count) in &order {
            let plan = &plans[*track];
            for source in &plan.sources[*first..first + count] {
                match *source {
                    SampleRef::Video(i) => {
                        write_video_sample(&mut cw, &snapshot.video_packets[i].data, codec)?;
                    }
                    SampleRef::Audio(t, i) => {
                        cw.write_all(&snapshot.audio_tracks[t].packets[i].data)?;
                    }
                }
            }
        }
        let written = cw.written;
        if written != payload_len {
            return Err(KloppingError::Encoder(format!(
                "MP4 layout mismatch: planned {payload_len} bytes, wrote {written}"
            )));
        }
        Ok(())
    })
}

/// Counts bytes passed through, to check the written payload against the planned layout.
pub(crate) struct CountingWriter<'a, W: Write> {
    pub inner: &'a mut W,
    pub written: u64,
}

impl<W: Write> Write for CountingWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// A top-level box. Fields are read by the tests; the app only validates the layout.
#[cfg_attr(not(test), allow(dead_code))]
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
