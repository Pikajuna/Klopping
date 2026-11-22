use crate::HNS_PER_SEC;
use bytes::Bytes;
use klopping_core::config::VideoCodec;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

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
    pub video_packets: usize,
    pub audio_packets: usize,
}

struct InnerBuffer {
    header: Option<StreamHeaderInfo>,
    target_secs: u32,
    video: VecDeque<EncodedVideoPacket>,
    audio: VecDeque<EncodedAudioPacket>,
    memory_bytes: usize,
}

pub struct ReplayBuffer {
    inner: RwLock<InnerBuffer>,
}

impl ReplayBuffer {
    pub fn new(target_secs: u32) -> Self {
        Self {
            inner: RwLock::new(InnerBuffer {
                header: None,
                target_secs: target_secs.clamp(5, 1800),
                video: VecDeque::with_capacity(4096),
                audio: VecDeque::with_capacity(4096),
                memory_bytes: 0,
            }),
        }
    }

    pub fn configure(&self, header: StreamHeaderInfo, target_secs: u32) {
        let mut g = self.inner.write();
        g.header = Some(header);
        g.target_secs = target_secs.clamp(5, 1800);
        g.video.clear();
        g.audio.clear();
        g.memory_bytes = 0;
    }

    pub fn update_target_secs(&self, target_secs: u32) {
        let mut g = self.inner.write();
        g.target_secs = target_secs.clamp(5, 1800);
        Self::evict_locked(&mut g);
    }

    pub fn update_video_seq_header(&self, seq_header: &[u8]) {
        if seq_header.is_empty() {
            return;
        }
        let mut g = self.inner.write();
        if let Some(h) = g.header.as_mut() {
            if h.video_seq_header.is_empty() {
                h.video_seq_header = seq_header.to_vec();
            }
        }
    }

    /// Ensure an audio track descriptor is registered in the header and return its track index.
    pub fn ensure_audio_track(&self, info: AudioTrackInfo) -> usize {
        let mut g = self.inner.write();
        let Some(h) = g.header.as_mut() else {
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
        let mut g = self.inner.write();
        g.memory_bytes += pkt.data.len();
        g.video.push_back(pkt);
        Self::evict_locked(&mut g);
    }

    pub fn push_audio(&self, pkt: EncodedAudioPacket) {
        let mut g = self.inner.write();
        g.memory_bytes += pkt.data.len();
        g.audio.push_back(pkt);
        Self::evict_locked(&mut g);
    }

    fn evict_locked(g: &mut InnerBuffer) {
        let Some(latest_v) = g.video.back().map(|p| p.pts_100ns) else {
            return;
        };
        // Keep a +2.5s margin so snapshot always finds an IDR keyframe covering the full duration
        let keep_window = ((g.target_secs as i64) * HNS_PER_SEC) + (25_000_000);
        let cutoff = latest_v - keep_window;

        // Find the last keyframe at or before cutoff so we always drop complete GOPs
        let mut drop_before_idx = None;
        for (i, pkt) in g.video.iter().enumerate() {
            if pkt.pts_100ns <= cutoff && pkt.is_keyframe {
                drop_before_idx = Some(i);
            } else if pkt.pts_100ns > cutoff {
                break;
            }
        }

        if let Some(idx) = drop_before_idx {
            for _ in 0..idx {
                if let Some(old) = g.video.pop_front() {
                    g.memory_bytes = g.memory_bytes.saturating_sub(old.data.len());
                }
            }
        }

        if let Some(oldest_v_pts) = g.video.front().map(|p| p.pts_100ns) {
            while let Some(front_a) = g.audio.front() {
                if front_a.pts_100ns < oldest_v_pts - 2_000_000 {
                    if let Some(old) = g.audio.pop_front() {
                        g.memory_bytes = g.memory_bytes.saturating_sub(old.data.len());
                    }
                } else {
                    break;
                }
            }
        }
    }

    pub fn snapshot(&self, requested_secs: Option<u32>) -> Option<ReplaySnapshot> {
        let g = self.inner.read();
        Self::build_snapshot_locked(&g, requested_secs)
    }

    /// Take a GOP-aligned snapshot and immediately reset the buffer so subsequent clips
    /// start fresh from this moment with zero overlapping footage.
    pub fn snapshot_and_reset(&self, requested_secs: Option<u32>) -> Option<ReplaySnapshot> {
        let mut g = self.inner.write();
        let snap = Self::build_snapshot_locked(&g, requested_secs)?;
        g.video.clear();
        g.audio.clear();
        g.memory_bytes = 0;
        Some(snap)
    }

    fn build_snapshot_locked(
        g: &InnerBuffer,
        requested_secs: Option<u32>,
    ) -> Option<ReplaySnapshot> {
        let header = g.header.clone()?;
        let latest_pts = g.video.back()?.pts_100ns;
        let secs = requested_secs.unwrap_or(g.target_secs).clamp(5, 1800) as i64;
        let target_start = latest_pts - secs * HNS_PER_SEC;

        // Pick the closest keyframe at or before target_start, or else the first keyframe in buffer
        let mut start_idx = None;
        for (i, pkt) in g.video.iter().enumerate() {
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
        let start_pts = g.video[start_idx].pts_100ns;

        let video_packets: Vec<EncodedVideoPacket> =
            g.video.iter().skip(start_idx).cloned().collect();

        let track_count = header.audio_tracks.len();
        let mut buckets: Vec<Vec<EncodedAudioPacket>> = vec![Vec::new(); track_count];
        for pkt in g
            .audio
            .iter()
            .filter(|a| a.pts_100ns >= start_pts && a.pts_100ns <= latest_pts + 2_000_000)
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
        let g = self.inner.read();
        let buffered_secs = match (g.video.front(), g.video.back()) {
            (Some(first), Some(last)) if last.pts_100ns >= first.pts_100ns => {
                ((last.pts_100ns - first.pts_100ns) as f64) / (HNS_PER_SEC as f64)
            }
            _ => 0.0,
        };
        BufferTelemetry {
            buffered_secs: buffered_secs.min(g.target_secs as f64),
            target_secs: g.target_secs,
            memory_bytes: g.memory_bytes,
            video_packets: g.video.len(),
            audio_packets: g.audio.len(),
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
}
