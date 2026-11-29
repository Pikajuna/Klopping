use crate::spill::SpillWriter;
use crate::HNS_PER_SEC;
use bytes::Bytes;
use klopping_core::config::VideoCodec;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct EncodedVideoPacket {
    pub pts_100ns: i64,
    pub duration_100ns: i64,
    pub is_keyframe: bool,
    pub data: Bytes,
}

#[derive(Debug, Clone)]
pub struct EncodedAudioPacket {
    pub track_index: usize,
    pub pts_100ns: i64,
    pub duration_100ns: i64,
    pub data: Bytes,
}

#[derive(Debug, Clone)]
pub struct AudioTrackInfo {
    pub id: String,
    pub name: String,
    pub user_data: Vec<u8>,
    pub sample_rate: u32,
    pub channels: u32,
    pub avg_bytes_per_sec: u32,
}

#[derive(Debug, Clone)]
pub struct StreamHeaderInfo {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_bps: u32,
    pub codec: VideoCodec,
    pub video_seq_header: Vec<u8>,
    pub audio_tracks: Vec<AudioTrackInfo>,
}

#[derive(Debug, Clone)]
pub struct ReplayAudioTrack {
    pub info: AudioTrackInfo,
    pub packets: Vec<EncodedAudioPacket>,
}

#[derive(Debug, Clone)]
pub struct ReplaySnapshot {
    pub header: StreamHeaderInfo,
    pub start_pts_100ns: i64,
    pub duration_secs: f64,
    pub video_packets: Vec<EncodedVideoPacket>,
    pub audio_tracks: Vec<ReplayAudioTrack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferTelemetry {
    pub buffered_secs: f64,
    pub target_secs: u32,
    pub memory_bytes: usize,
    /// Estimated size the buffer will reach once it is full (target duration + keyframe margin).
    pub estimated_full_bytes: u64,
    pub video_packets: usize,
    pub audio_packets: usize,
    /// True when video payloads are kept in temporary files on disk instead of RAM.
    pub on_disk: bool,
}

/// Extra footage kept beyond the target so a snapshot can always start on a keyframe.
const KEYFRAME_MARGIN_100NS: i64 = 25_000_000;
/// Audio kept before the oldest video packet.
const AUDIO_LEAD_100NS: i64 = 2_000_000;
/// Audio packets are grouped into chunks of this span so snapshots copy a handful of
/// pointers instead of every packet while holding the lock.
const AUDIO_CHUNK_100NS: i64 = HNS_PER_SEC;

/// Estimate how many bytes of encoded media a full replay buffer of `target_secs` holds.
pub fn estimate_buffer_bytes(
    video_bitrate_bps: u32,
    audio_bytes_per_sec: u64,
    target_secs: u32,
) -> u64 {
    let secs = target_secs as f64 + (KEYFRAME_MARGIN_100NS as f64 / HNS_PER_SEC as f64);
    let per_sec = video_bitrate_bps as f64 / 8.0 + audio_bytes_per_sec as f64;
    (per_sec * secs).round() as u64
}

/// A closed group of pictures: a keyframe and every packet up to the next keyframe.
#[derive(Debug)]
struct Gop {
    packets: Vec<EncodedVideoPacket>,
    bytes: usize,
}

impl Gop {
    fn start_pts(&self) -> i64 {
        self.packets.first().map(|p| p.pts_100ns).unwrap_or(i64::MIN)
    }
    fn starts_with_keyframe(&self) -> bool {
        self.packets.first().is_some_and(|p| p.is_keyframe)
    }
}

#[derive(Default)]
struct VideoState {
    closed: VecDeque<Arc<Gop>>,
    open: Vec<EncodedVideoPacket>,
    open_bytes: usize,
    spill: Option<SpillWriter>,
}

impl VideoState {
    fn latest_pts(&self) -> Option<i64> {
        self.open
            .last()
            .or_else(|| self.closed.back().and_then(|g| g.packets.last()))
            .map(|p| p.pts_100ns)
    }
    fn oldest_pts(&self) -> Option<i64> {
        self.closed
            .front()
            .and_then(|g| g.packets.first())
            .or_else(|| self.open.first())
            .map(|p| p.pts_100ns)
    }
    /// Start of the GOP after `closed[idx]` (the next closed one, or the open one).
    fn next_gop_start(&self, idx: usize) -> Option<i64> {
        match self.closed.get(idx + 1) {
            Some(g) => Some(g.start_pts()),
            None => self.open.first().map(|p| p.pts_100ns),
        }
    }
}

struct AudioChunk {
    packets: Vec<EncodedAudioPacket>,
    bytes: usize,
    last_pts: i64,
}

#[derive(Default)]
struct AudioState {
    closed: VecDeque<Arc<AudioChunk>>,
    open: Vec<EncodedAudioPacket>,
    open_bytes: usize,
}

/// In-memory (or disk-spilled) ring of encoded packets covering the last `target_secs` of
/// gameplay.
///
/// Video is stored as whole GOPs and audio as one-second chunks behind `Arc`s, so eviction
/// pops whole groups and a snapshot only clones a few hundred pointers under the lock; the
/// per-packet copy happens after the lock is released, so saving a long clip never blocks the
/// encoder threads.
///
/// Video and audio live behind separate locks so the video and audio encoder threads never
/// contend with each other on the hot push path. Lock order whenever both are held:
/// `video` then `audio`.
pub struct ReplayBuffer {
    header: RwLock<Option<StreamHeaderInfo>>,
    target_secs: AtomicU32,
    video: Mutex<VideoState>,
    audio: Mutex<AudioState>,
    spill_dir: Mutex<Option<PathBuf>>,
    video_bytes: AtomicUsize,
    audio_bytes: AtomicUsize,
    video_packets: AtomicUsize,
    audio_packets: AtomicUsize,
    on_disk: AtomicBool,
    /// PTS of the oldest buffered video packet, or `i64::MIN` when empty.
    oldest_video_pts: AtomicI64,
}

/// Packets cloned out of the buffer under the lock; flattened into a snapshot afterwards.
struct RawSnapshot {
    gops: Vec<Arc<Gop>>,
    open_video: Vec<EncodedVideoPacket>,
    audio_chunks: Vec<Arc<AudioChunk>>,
    open_audio: Vec<EncodedAudioPacket>,
}

impl ReplayBuffer {
    pub fn new(target_secs: u32) -> Self {
        Self {
            header: RwLock::new(None),
            target_secs: AtomicU32::new(target_secs.clamp(5, 1800)),
            video: Mutex::new(VideoState::default()),
            audio: Mutex::new(AudioState::default()),
            spill_dir: Mutex::new(None),
            video_bytes: AtomicUsize::new(0),
            audio_bytes: AtomicUsize::new(0),
            video_packets: AtomicUsize::new(0),
            audio_packets: AtomicUsize::new(0),
            on_disk: AtomicBool::new(false),
            oldest_video_pts: AtomicI64::new(i64::MIN),
        }
    }

    /// Keep video payloads in temporary files under `dir` (or in RAM with `None`).
    /// Takes effect at the next `configure` / `restart_video_stream`.
    pub fn set_spill_dir(&self, dir: Option<PathBuf>) {
        *self.spill_dir.lock() = dir;
    }

    pub fn configure(&self, header: StreamHeaderInfo, target_secs: u32) {
        *self.header.write() = Some(header);
        self.target_secs
            .store(target_secs.clamp(5, 1800), Ordering::Relaxed);
        let mut v = self.video.lock();
        let mut a = self.audio.lock();
        self.clear_locked(&mut v, &mut a);
    }

    fn clear_locked(&self, v: &mut VideoState, a: &mut AudioState) {
        // Dropping the old state releases its packets (and deletes spilled segment files)
        // once no snapshot references them any more.
        *v = VideoState::default();
        *a = AudioState::default();
        let spill_dir = self.spill_dir.lock().clone();
        self.on_disk.store(spill_dir.is_some(), Ordering::Relaxed);
        v.spill = spill_dir.map(SpillWriter::new);
        self.video_bytes.store(0, Ordering::Relaxed);
        self.audio_bytes.store(0, Ordering::Relaxed);
        self.video_packets.store(0, Ordering::Relaxed);
        self.audio_packets.store(0, Ordering::Relaxed);
        self.oldest_video_pts.store(i64::MIN, Ordering::Relaxed);
    }

    /// Restart after the video encoder had to be rebuilt: drop buffered packets (they belong
    /// to the old encoder's bitstream) and install the new sequence header, keeping the
    /// registered audio tracks so the audio thread's track indices stay valid.
    pub fn restart_video_stream(&self, video_seq_header: Vec<u8>) {
        if let Some(h) = self.header.write().as_mut() {
            h.video_seq_header = video_seq_header;
        }
        let mut v = self.video.lock();
        let mut a = self.audio.lock();
        self.clear_locked(&mut v, &mut a);
    }

    pub fn update_target_secs(&self, target_secs: u32) {
        self.target_secs
            .store(target_secs.clamp(5, 1800), Ordering::Relaxed);
        {
            let mut v = self.video.lock();
            self.evict_video_locked(&mut v);
        }
        let mut a = self.audio.lock();
        self.evict_audio_locked(&mut a);
    }

    pub fn update_video_seq_header(&self, seq_header: &[u8]) {
        if seq_header.is_empty() {
            return;
        }
        let needs_update = self
            .header
            .read()
            .as_ref()
            .is_some_and(|h| h.video_seq_header.is_empty());
        if !needs_update {
            return;
        }
        if let Some(h) = self.header.write().as_mut() {
            if h.video_seq_header.is_empty() {
                h.video_seq_header = seq_header.to_vec();
            }
        }
    }

    /// Ensure an audio track descriptor is registered in the header and return its track index.
    pub fn ensure_audio_track(&self, info: AudioTrackInfo) -> usize {
        let mut g = self.header.write();
        let Some(h) = g.as_mut() else {
            return 0;
        };
        if let Some(idx) = h.audio_tracks.iter().position(|t| t.id == info.id) {
            return idx;
        }
        let idx = h.audio_tracks.len();
        h.audio_tracks.push(info);
        idx
    }

    pub fn push_video(&self, mut pkt: EncodedVideoPacket) {
        let evicted = {
            let mut v = self.video.lock();
            if let Some(spill) = v.spill.as_mut() {
                match spill.store(&pkt.data) {
                    Ok(stored) => pkt.data = stored,
                    Err(e) => {
                        // Keep the packet in RAM rather than dropping footage.
                        tracing::warn!("Replay buffer disk spill failed, keeping frame in RAM: {e}");
                    }
                }
            }
            let len = pkt.data.len();
            if pkt.is_keyframe && !v.open.is_empty() {
                let packets = std::mem::take(&mut v.open);
                let bytes = std::mem::take(&mut v.open_bytes);
                v.closed.push_back(Arc::new(Gop { packets, bytes }));
            }
            v.open.push(pkt);
            v.open_bytes += len;
            self.video_bytes.fetch_add(len, Ordering::Relaxed);
            self.video_packets.fetch_add(1, Ordering::Relaxed);
            self.evict_video_locked(&mut v)
        };
        if evicted {
            let mut a = self.audio.lock();
            self.evict_audio_locked(&mut a);
        }
    }

    pub fn push_audio(&self, pkt: EncodedAudioPacket) {
        let mut a = self.audio.lock();
        let len = pkt.data.len();
        let starts_new_chunk = a
            .open
            .first()
            .is_some_and(|first| pkt.pts_100ns - first.pts_100ns >= AUDIO_CHUNK_100NS);
        if starts_new_chunk {
            let packets = std::mem::take(&mut a.open);
            let bytes = std::mem::take(&mut a.open_bytes);
            let last_pts = packets.iter().map(|p| p.pts_100ns).max().unwrap_or(i64::MIN);
            a.closed.push_back(Arc::new(AudioChunk {
                packets,
                bytes,
                last_pts,
            }));
        }
        a.open.push(pkt);
        a.open_bytes += len;
        self.audio_bytes.fetch_add(len, Ordering::Relaxed);
        self.audio_packets.fetch_add(1, Ordering::Relaxed);
        self.evict_audio_locked(&mut a);
    }

    /// Drop whole GOPs older than the keep window. Returns true when anything was evicted.
    fn evict_video_locked(&self, v: &mut VideoState) -> bool {
        let Some(latest_v) = v.latest_pts() else {
            self.oldest_video_pts.store(i64::MIN, Ordering::Relaxed);
            return false;
        };
        let target = self.target_secs.load(Ordering::Relaxed) as i64;
        let cutoff = latest_v - (target * HNS_PER_SEC + KEYFRAME_MARGIN_100NS);

        // A GOP may go once the GOP after it already starts at or before the cutoff, so the
        // kept footage always begins on a keyframe no later than the cutoff.
        let mut evicted = false;
        while !v.closed.is_empty() && v.next_gop_start(0).is_some_and(|s| s <= cutoff) {
            if let Some(gop) = v.closed.pop_front() {
                self.video_bytes.fetch_sub(gop.bytes, Ordering::Relaxed);
                self.video_packets
                    .fetch_sub(gop.packets.len(), Ordering::Relaxed);
                evicted = true;
            }
        }
        let oldest = v.oldest_pts().unwrap_or(i64::MIN);
        self.oldest_video_pts.store(oldest, Ordering::Relaxed);
        evicted
    }

    fn evict_audio_locked(&self, a: &mut AudioState) {
        let oldest_v_pts = self.oldest_video_pts.load(Ordering::Relaxed);
        if oldest_v_pts == i64::MIN {
            return;
        }
        let keep_from = oldest_v_pts - AUDIO_LEAD_100NS;
        while a.closed.front().is_some_and(|c| c.last_pts < keep_from) {
            if let Some(chunk) = a.closed.pop_front() {
                self.audio_bytes.fetch_sub(chunk.bytes, Ordering::Relaxed);
                self.audio_packets
                    .fetch_sub(chunk.packets.len(), Ordering::Relaxed);
            }
        }
    }

    fn raw_locked(v: &VideoState, a: &AudioState) -> RawSnapshot {
        RawSnapshot {
            gops: v.closed.iter().cloned().collect(),
            open_video: v.open.clone(),
            audio_chunks: a.closed.iter().cloned().collect(),
            open_audio: a.open.clone(),
        }
    }

    /// Take a GOP-aligned snapshot, leaving the buffer intact (clips may overlap).
    pub fn snapshot(&self, requested_secs: Option<u32>) -> Option<ReplaySnapshot> {
        let header = self.header.read().clone()?;
        let raw = {
            let v = self.video.lock();
            let a = self.audio.lock();
            Self::raw_locked(&v, &a)
        };
        self.build_snapshot(header, raw, requested_secs)
    }

    /// Take a GOP-aligned snapshot and immediately reset the buffer so subsequent clips
    /// start fresh from this moment with zero overlapping footage.
    pub fn snapshot_and_reset(&self, requested_secs: Option<u32>) -> Option<ReplaySnapshot> {
        let header = self.header.read().clone()?;
        let raw = {
            let mut v = self.video.lock();
            let mut a = self.audio.lock();
            let has_keyframe = v.closed.iter().any(|g| g.starts_with_keyframe())
                || v.open.first().is_some_and(|p| p.is_keyframe);
            if !has_keyframe {
                return None;
            }
            let raw = RawSnapshot {
                gops: v.closed.drain(..).collect(),
                open_video: std::mem::take(&mut v.open),
                audio_chunks: a.closed.drain(..).collect(),
                open_audio: std::mem::take(&mut a.open),
            };
            self.clear_locked(&mut v, &mut a);
            raw
        };
        self.build_snapshot(header, raw, requested_secs)
    }

    fn build_snapshot(
        &self,
        header: StreamHeaderInfo,
        raw: RawSnapshot,
        requested_secs: Option<u32>,
    ) -> Option<ReplaySnapshot> {
        let latest_pts = raw
            .open_video
            .last()
            .or_else(|| raw.gops.last().and_then(|g| g.packets.last()))?
            .pts_100ns;
        let secs = requested_secs
            .unwrap_or_else(|| self.target_secs.load(Ordering::Relaxed))
            .clamp(5, 1800) as i64;
        let target_start = latest_pts - secs * HNS_PER_SEC;

        // Every GOP (closed ones, then the open one) as a slice of packets.
        let mut groups: Vec<&[EncodedVideoPacket]> =
            raw.gops.iter().map(|g| g.packets.as_slice()).collect();
        if !raw.open_video.is_empty() {
            groups.push(&raw.open_video);
        }

        // The last keyframe GOP starting at or before target_start, else the first keyframe GOP.
        let mut start_group = None;
        for (i, g) in groups.iter().enumerate() {
            let Some(first) = g.first() else { continue };
            if !first.is_keyframe {
                continue;
            }
            if first.pts_100ns <= target_start {
                start_group = Some(i);
            } else {
                if start_group.is_none() {
                    start_group = Some(i);
                }
                break;
            }
        }
        let start_group = start_group?;
        let start_pts = groups[start_group][0].pts_100ns;

        let video_packets: Vec<EncodedVideoPacket> = groups[start_group..]
            .iter()
            .flat_map(|g| g.iter().cloned())
            .collect();

        let track_count = header.audio_tracks.len();
        let mut buckets: Vec<Vec<EncodedAudioPacket>> = vec![Vec::new(); track_count];
        let audio_iter = raw
            .audio_chunks
            .iter()
            .filter(|c| c.last_pts >= start_pts)
            .flat_map(|c| c.packets.iter())
            .chain(raw.open_audio.iter());
        for pkt in audio_iter
            .filter(|a| a.pts_100ns >= start_pts && a.pts_100ns <= latest_pts + AUDIO_LEAD_100NS)
        {
            if let Some(bucket) = buckets.get_mut(pkt.track_index) {
                bucket.push(pkt.clone());
            }
        }

        let audio_tracks: Vec<ReplayAudioTrack> = header
            .audio_tracks
            .iter()
            .cloned()
            .zip(buckets)
            .filter(|(_, packets)| !packets.is_empty())
            .map(|(info, packets)| ReplayAudioTrack { info, packets })
            .collect();

        let duration_secs = ((latest_pts - start_pts).max(0) as f64) / (HNS_PER_SEC as f64);

        Some(ReplaySnapshot {
            header,
            start_pts_100ns: start_pts,
            duration_secs,
            video_packets,
            audio_tracks,
        })
    }

    pub fn telemetry(&self) -> BufferTelemetry {
        let target_secs = self.target_secs.load(Ordering::Relaxed);
        let raw_secs = {
            let v = self.video.lock();
            match (v.oldest_pts(), v.latest_pts()) {
                (Some(first), Some(last)) if last >= first => {
                    ((last - first) as f64) / (HNS_PER_SEC as f64)
                }
                _ => 0.0,
            }
        };
        let video_packets = self.video_packets.load(Ordering::Relaxed);
        let audio_packets = self.audio_packets.load(Ordering::Relaxed);
        let memory_bytes =
            self.video_bytes.load(Ordering::Relaxed) + self.audio_bytes.load(Ordering::Relaxed);

        let full_window =
            target_secs as f64 + KEYFRAME_MARGIN_100NS as f64 / HNS_PER_SEC as f64;
        let estimated_full_bytes = if raw_secs >= 5.0 {
            // Use the real observed data rate once there is enough footage to measure.
            ((memory_bytes as f64 / raw_secs) * full_window).round() as u64
        } else if let Some(h) = self.header.read().as_ref() {
            let audio_rate: u64 = h
                .audio_tracks
                .iter()
                .map(|t| t.avg_bytes_per_sec as u64)
                .sum();
            estimate_buffer_bytes(h.bitrate_bps, audio_rate, target_secs)
        } else {
            0
        };

        BufferTelemetry {
            buffered_secs: raw_secs.min(target_secs as f64),
            target_secs,
            memory_bytes,
            estimated_full_bytes: estimated_full_bytes.max(memory_bytes as u64),
            video_packets,
            audio_packets,
            on_disk: self.on_disk.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: &str, name: &str) -> AudioTrackInfo {
        AudioTrackInfo {
            id: id.into(),
            name: name.into(),
            user_data: vec![0x11, 0x90],
            sample_rate: 48_000,
            channels: 2,
            avg_bytes_per_sec: 24_000,
        }
    }

    fn sample_header() -> StreamHeaderInfo {
        StreamHeaderInfo {
            width: 2560,
            height: 1440,
            fps: 60,
            bitrate_bps: 28_000_000,
            codec: VideoCodec::H264,
            video_seq_header: vec![0, 0, 0, 1, 0x67],
            audio_tracks: vec![sample_track("sys", "Desktop Audio")],
        }
    }

    #[test]
    fn replay_buffer_evicts_old_gops_and_starts_snapshot_on_keyframe() {
        let rb = ReplayBuffer::new(10);
        rb.configure(sample_header(), 10);

        // Push 20 seconds of 10fps synthetic packets (keyframe every 10 packets = 1s)
        for i in 0..200i64 {
            rb.push_video(EncodedVideoPacket {
                pts_100ns: i * 1_000_000,
                duration_100ns: 1_000_000,
                is_keyframe: i % 10 == 0,
                data: Bytes::from_static(&[1, 2, 3, 4]),
            });
            rb.push_audio(EncodedAudioPacket {
                track_index: 0,
                pts_100ns: i * 1_000_000,
                duration_100ns: 1_000_000,
                data: Bytes::from_static(&[5, 6]),
            });
        }

        let snap = rb.snapshot(Some(10)).expect("snapshot should exist");
        assert!(snap.video_packets[0].is_keyframe);
        assert!(snap.duration_secs >= 9.8 && snap.duration_secs <= 11.2);
        assert_eq!(snap.audio_tracks.len(), 1);
        assert!(!snap.audio_tracks[0].packets.is_empty());
        assert!(snap.audio_tracks[0].packets[0].pts_100ns >= snap.start_pts_100ns);
    }

    #[test]
    fn snapshot_preserves_multiple_independent_audio_tracks() {
        let rb = ReplayBuffer::new(10);
        let mut header = sample_header();
        header.audio_tracks.push(sample_track("mic", "Microphone"));
        header.audio_tracks.push(sample_track("app", "Discord"));
        rb.configure(header, 10);

        for i in 0..30i64 {
            rb.push_video(EncodedVideoPacket {
                pts_100ns: i * 1_000_000,
                duration_100ns: 1_000_000,
                is_keyframe: i % 10 == 0,
                data: Bytes::from_static(&[1, 2, 3, 4]),
            });
            for track_index in 0..3usize {
                rb.push_audio(EncodedAudioPacket {
                    track_index,
                    pts_100ns: i * 1_000_000,
                    duration_100ns: 1_000_000,
                    data: Bytes::from(vec![track_index as u8, 0xAA]),
                });
            }
        }

        let snap = rb.snapshot(Some(10)).expect("snapshot should exist");
        assert_eq!(snap.audio_tracks.len(), 3);
        assert_eq!(snap.audio_tracks[0].info.name, "Desktop Audio");
        assert_eq!(snap.audio_tracks[1].info.name, "Microphone");
        assert_eq!(snap.audio_tracks[2].info.name, "Discord");
        assert_eq!(snap.audio_tracks[0].packets[0].data[0], 0);
        assert_eq!(snap.audio_tracks[1].packets[0].data[0], 1);
        assert_eq!(snap.audio_tracks[2].packets[0].data[0], 2);
    }

    #[test]
    fn snapshot_and_reset_prevents_overlapping_clips() {
        let rb = ReplayBuffer::new(600);
        rb.configure(sample_header(), 600);

        // First 180 seconds (3 minutes) at 1fps with keyframe every second
        for sec in 0..180i64 {
            rb.push_video(EncodedVideoPacket {
                pts_100ns: sec * HNS_PER_SEC,
                duration_100ns: HNS_PER_SEC,
                is_keyframe: true,
                data: Bytes::from_static(&[1, 2, 3, 4]),
            });
            rb.push_audio(EncodedAudioPacket {
                track_index: 0,
                pts_100ns: sec * HNS_PER_SEC,
                duration_100ns: HNS_PER_SEC,
                data: Bytes::from_static(&[5, 6]),
            });
        }

        let clip1 = rb
            .snapshot_and_reset(Some(600))
            .expect("clip1 should exist");
        let clip1_end = clip1.video_packets.last().unwrap().pts_100ns;
        assert_eq!(rb.telemetry().buffered_secs, 0.0);

        // Next 120 seconds (2 minutes)
        for sec in 180..300i64 {
            rb.push_video(EncodedVideoPacket {
                pts_100ns: sec * HNS_PER_SEC,
                duration_100ns: HNS_PER_SEC,
                is_keyframe: true,
                data: Bytes::from_static(&[7, 8, 9, 10]),
            });
            rb.push_audio(EncodedAudioPacket {
                track_index: 0,
                pts_100ns: sec * HNS_PER_SEC,
                duration_100ns: HNS_PER_SEC,
                data: Bytes::from_static(&[11, 12]),
            });
        }

        let clip2 = rb
            .snapshot_and_reset(Some(600))
            .expect("clip2 should exist");
        assert!(clip2.start_pts_100ns > clip1_end);
        assert!(clip2.duration_secs >= 118.0 && clip2.duration_secs <= 121.0);
    }

    #[test]
    fn plain_snapshot_keeps_buffer_for_overlapping_clips() {
        let rb = ReplayBuffer::new(30);
        rb.configure(sample_header(), 30);
        for sec in 0..20i64 {
            rb.push_video(EncodedVideoPacket {
                pts_100ns: sec * HNS_PER_SEC,
                duration_100ns: HNS_PER_SEC,
                is_keyframe: true,
                data: Bytes::from_static(&[1, 2]),
            });
        }
        let a = rb.snapshot(Some(30)).unwrap();
        let b = rb.snapshot(Some(30)).unwrap();
        assert_eq!(a.start_pts_100ns, b.start_pts_100ns);
        assert!(rb.telemetry().buffered_secs > 18.0);
    }

    #[test]
    fn memory_accounting_tracks_evictions_and_resets_to_zero() {
        let rb = ReplayBuffer::new(5);
        rb.configure(sample_header(), 5);
        for i in 0..200i64 {
            rb.push_video(EncodedVideoPacket {
                pts_100ns: i * 1_000_000,
                duration_100ns: 1_000_000,
                is_keyframe: i % 10 == 0,
                data: Bytes::from(vec![0u8; 100]),
            });
            rb.push_audio(EncodedAudioPacket {
                track_index: 0,
                pts_100ns: i * 1_000_000,
                duration_100ns: 1_000_000,
                data: Bytes::from(vec![0u8; 10]),
            });
        }
        let t = rb.telemetry();
        assert_eq!(t.memory_bytes, t.video_packets * 100 + t.audio_packets * 10);
        // 5s target + 2.5s margin at 10fps, rounded up to whole GOPs
        assert!(t.video_packets <= 90, "old GOPs evicted: {}", t.video_packets);
        assert!(t.estimated_full_bytes >= t.memory_bytes as u64);
        rb.snapshot_and_reset(None).unwrap();
        assert_eq!(rb.telemetry().memory_bytes, 0);
    }

    #[test]
    fn estimate_scales_with_bitrate_and_duration() {
        // 8 Mbps video = 1 MB/s for 30s + 2.5s keyframe margin
        let est = estimate_buffer_bytes(8_000_000, 0, 30);
        assert_eq!(est, 32_500_000);
        assert!(estimate_buffer_bytes(8_000_000, 24_000, 60) > est);
    }

    #[test]
    fn disk_spilled_buffer_snapshots_identical_payloads() {
        let dir = std::env::temp_dir().join(format!("klopping-rb-spill-{}", std::process::id()));
        let rb = ReplayBuffer::new(10);
        rb.set_spill_dir(Some(dir.clone()));
        rb.configure(sample_header(), 10);
        for i in 0..120i64 {
            rb.push_video(EncodedVideoPacket {
                pts_100ns: i * 1_000_000,
                duration_100ns: 1_000_000,
                is_keyframe: i % 10 == 0,
                data: Bytes::from(vec![(i % 251) as u8; 1000]),
            });
        }
        let t = rb.telemetry();
        assert!(t.on_disk);
        let snap = rb.snapshot(Some(10)).unwrap();
        assert!(snap.video_packets[0].is_keyframe);
        for p in &snap.video_packets {
            let expected = ((p.pts_100ns / 1_000_000) % 251) as u8;
            assert_eq!(p.data.len(), 1000);
            assert!(p.data.iter().all(|&b| b == expected));
        }
        drop(snap);
        rb.set_spill_dir(None);
        rb.configure(sample_header(), 10);
        assert!(!rb.telemetry().on_disk);
        assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 0);
        std::fs::remove_dir_all(dir).ok();
    }
}
