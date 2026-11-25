use crate::HNS_PER_SEC;
use bytes::Bytes;
use klopping_core::config::VideoCodec;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicUsize, Ordering};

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
    /// Estimated RAM the buffer will hold once it is full (target duration + keyframe margin).
    pub estimated_full_bytes: u64,
    pub video_packets: usize,
    pub audio_packets: usize,
}

/// Extra footage kept beyond the target so a snapshot can always start on a keyframe.
const KEYFRAME_MARGIN_100NS: i64 = 25_000_000;
/// Audio kept before the oldest video packet.
const AUDIO_LEAD_100NS: i64 = 2_000_000;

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

/// In-memory ring of encoded packets covering the last `target_secs` of gameplay.
///
/// Video and audio live behind separate locks so the video encoder thread and the audio
/// encoder thread never contend with each other on the hot push path.
/// Lock order whenever both are held: `video` then `audio`.
pub struct ReplayBuffer {
    header: RwLock<Option<StreamHeaderInfo>>,
    target_secs: AtomicU32,
    video: Mutex<VecDeque<EncodedVideoPacket>>,
    audio: Mutex<VecDeque<EncodedAudioPacket>>,
    video_bytes: AtomicUsize,
    audio_bytes: AtomicUsize,
    /// PTS of the oldest buffered video packet, or `i64::MIN` when empty.
    oldest_video_pts: AtomicI64,
}

impl ReplayBuffer {
    pub fn new(target_secs: u32) -> Self {
        Self {
            header: RwLock::new(None),
            target_secs: AtomicU32::new(target_secs.clamp(5, 1800)),
            video: Mutex::new(VecDeque::with_capacity(4096)),
            audio: Mutex::new(VecDeque::with_capacity(4096)),
            video_bytes: AtomicUsize::new(0),
            audio_bytes: AtomicUsize::new(0),
            oldest_video_pts: AtomicI64::new(i64::MIN),
        }
    }

    pub fn configure(&self, header: StreamHeaderInfo, target_secs: u32) {
        *self.header.write() = Some(header);
        self.target_secs
            .store(target_secs.clamp(5, 1800), Ordering::Relaxed);
        let mut v = self.video.lock();
        let mut a = self.audio.lock();
        self.clear_locked(&mut v, &mut a);
    }

    fn clear_locked(
        &self,
        v: &mut VecDeque<EncodedVideoPacket>,
        a: &mut VecDeque<EncodedAudioPacket>,
    ) {
        v.clear();
        a.clear();
        self.video_bytes.store(0, Ordering::Relaxed);
        self.audio_bytes.store(0, Ordering::Relaxed);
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

    pub fn push_video(&self, pkt: EncodedVideoPacket) {
        let evicted = {
            let mut v = self.video.lock();
            self.video_bytes.fetch_add(pkt.data.len(), Ordering::Relaxed);
            v.push_back(pkt);
            self.evict_video_locked(&mut v)
        };
        if evicted {
            let mut a = self.audio.lock();
            self.evict_audio_locked(&mut a);
        }
    }

    pub fn push_audio(&self, pkt: EncodedAudioPacket) {
        let mut a = self.audio.lock();
        self.audio_bytes.fetch_add(pkt.data.len(), Ordering::Relaxed);
        a.push_back(pkt);
        self.evict_audio_locked(&mut a);
    }

    /// Drop whole GOPs older than the keep window. Returns true when anything was evicted.
    fn evict_video_locked(&self, v: &mut VecDeque<EncodedVideoPacket>) -> bool {
        let Some(latest_v) = v.back().map(|p| p.pts_100ns) else {
            self.oldest_video_pts.store(i64::MIN, Ordering::Relaxed);
            return false;
        };
        let target = self.target_secs.load(Ordering::Relaxed) as i64;
        let cutoff = latest_v - (target * HNS_PER_SEC + KEYFRAME_MARGIN_100NS);

        // Find the last keyframe at or before cutoff so we always drop complete GOPs
        let mut drop_before_idx = 0usize;
        for (i, pkt) in v.iter().enumerate() {
            if pkt.pts_100ns > cutoff {
                break;
            }
            if pkt.is_keyframe {
                drop_before_idx = i;
            }
        }

        if drop_before_idx > 0 {
            let freed: usize = v.drain(..drop_before_idx).map(|p| p.data.len()).sum();
            self.video_bytes.fetch_sub(freed, Ordering::Relaxed);
        }
        let oldest = v.front().map(|p| p.pts_100ns).unwrap_or(i64::MIN);
        self.oldest_video_pts.store(oldest, Ordering::Relaxed);
        drop_before_idx > 0
    }

    fn evict_audio_locked(&self, a: &mut VecDeque<EncodedAudioPacket>) {
        let oldest_v_pts = self.oldest_video_pts.load(Ordering::Relaxed);
        if oldest_v_pts == i64::MIN {
            return;
        }
        let mut freed = 0usize;
        while a
            .front()
            .is_some_and(|p| p.pts_100ns < oldest_v_pts - AUDIO_LEAD_100NS)
        {
            if let Some(old) = a.pop_front() {
                freed += old.data.len();
            }
        }
        if freed > 0 {
            self.audio_bytes.fetch_sub(freed, Ordering::Relaxed);
        }
    }

    /// Take a GOP-aligned snapshot, leaving the buffer intact (clips may overlap).
    pub fn snapshot(&self, requested_secs: Option<u32>) -> Option<ReplaySnapshot> {
        let header = self.header.read().clone()?;
        let v = self.video.lock();
        let a = self.audio.lock();
        self.build_snapshot(header, &v, &a, requested_secs)
    }

    /// Take a GOP-aligned snapshot and immediately reset the buffer so subsequent clips
    /// start fresh from this moment with zero overlapping footage.
    pub fn snapshot_and_reset(&self, requested_secs: Option<u32>) -> Option<ReplaySnapshot> {
        let header = self.header.read().clone()?;
        let mut v = self.video.lock();
        let mut a = self.audio.lock();
        let snap = self.build_snapshot(header, &v, &a, requested_secs)?;
        self.clear_locked(&mut v, &mut a);
        Some(snap)
    }

    fn build_snapshot(
        &self,
        header: StreamHeaderInfo,
        video: &VecDeque<EncodedVideoPacket>,
        audio: &VecDeque<EncodedAudioPacket>,
        requested_secs: Option<u32>,
    ) -> Option<ReplaySnapshot> {
        let latest_pts = video.back()?.pts_100ns;
        let secs = requested_secs
            .unwrap_or_else(|| self.target_secs.load(Ordering::Relaxed))
            .clamp(5, 1800) as i64;
        let target_start = latest_pts - secs * HNS_PER_SEC;

        // Pick the closest keyframe at or before target_start, or else the first keyframe in buffer
        let mut start_idx = None;
        for (i, pkt) in video.iter().enumerate() {
            if pkt.is_keyframe {
                if pkt.pts_100ns <= target_start {
                    start_idx = Some(i);
                } else {
                    if start_idx.is_none() {
                        start_idx = Some(i);
                    }
                    break;
                }
            }
        }

        let start_idx = start_idx?;
        let start_pts = video[start_idx].pts_100ns;

        let video_packets: Vec<EncodedVideoPacket> =
            video.iter().skip(start_idx).cloned().collect();

        let track_count = header.audio_tracks.len();
        let mut buckets: Vec<Vec<EncodedAudioPacket>> = vec![Vec::new(); track_count];
        for pkt in audio
            .iter()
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
        let (raw_secs, video_packets) = {
            let v = self.video.lock();
            let secs = match (v.front(), v.back()) {
                (Some(first), Some(last)) if last.pts_100ns >= first.pts_100ns => {
                    ((last.pts_100ns - first.pts_100ns) as f64) / (HNS_PER_SEC as f64)
                }
                _ => 0.0,
            };
            (secs, v.len())
        };
        let audio_packets = self.audio.lock().len();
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
}
