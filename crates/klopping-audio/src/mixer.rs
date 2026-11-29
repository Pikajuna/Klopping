use crate::device_capture::DeviceCaptureWorker;
use crate::process_loopback::ProcessLoopbackWorker;
use crate::MIX_CHUNK_FRAMES;
use klopping_core::config::{AudioSourceConfig, AudioSourceKind};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioMeterLevel {
    pub id: String,
    /// Smoothed peak level in 0.0..=1.0
    pub level: f32,
    pub clipping: bool,
}

#[allow(dead_code)]
enum WorkerHandle {
    Device(DeviceCaptureWorker),
    Process(ProcessLoopbackWorker),
}

#[derive(Debug, Clone)]
pub struct AudioTrackChunk {
    pub id: String,
    pub name: String,
    pub pcm_i16: Vec<i16>,
}

/// Track id/name used for the mixed-down "all sources" audio track.
pub const MASTER_TRACK_ID: &str = "__master__";
pub const MASTER_TRACK_NAME: &str = "Mix (All Sources)";

#[derive(Debug, Clone, Default)]
pub struct PulledAudio {
    /// All enabled, unmuted sources mixed together and soft-limited.
    pub master_i16: Vec<i16>,
    /// One chunk per enabled source.
    pub tracks: Vec<AudioTrackChunk>,
    /// Scratch buffers reused across pulls so the 100 Hz audio loop does not allocate.
    mix: Vec<f32>,
    pulled: Vec<f32>,
}

struct MixerChannel {
    id: String,
    name: String,
    enabled: AtomicBool,
    muted: AtomicBool,
    volume_bits: AtomicU32,
    peak_bits: AtomicU32,
    clipping: AtomicBool,
    ring: Arc<Mutex<VecDeque<f32>>>,
    _worker: WorkerHandle,
}

impl MixerChannel {
    fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    fn set_volume(&self, v: f32) {
        self.volume_bits
            .store(v.clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
    }

    fn peak(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }
}

pub struct AudioMixer {
    channels: Mutex<Vec<Arc<MixerChannel>>>,
}

impl Default for AudioMixer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioMixer {
    pub fn new() -> Self {
        Self {
            channels: Mutex::new(Vec::new()),
        }
    }

    /// Reconcile running WASAPI capture workers with the user's configured sources.
    pub fn sync_sources(&self, configs: &[AudioSourceConfig]) {
        let mut guard = self.channels.lock();

        // Update existing or keep active channels
        guard.retain(|ch| configs.iter().any(|c| c.id == ch.id));

        for cfg in configs {
            if let Some(existing) = guard.iter().find(|c| c.id == cfg.id) {
                existing.enabled.store(cfg.enabled, Ordering::Relaxed);
                existing.muted.store(cfg.muted, Ordering::Relaxed);
                existing.set_volume(cfg.clamped_volume());
            } else {
                let ring = Arc::new(Mutex::new(VecDeque::with_capacity(16_384)));
                let worker = match cfg.kind {
                    AudioSourceKind::DeviceRender | AudioSourceKind::DeviceCapture => {
                        let raw_id = cfg
                            .id
                            .split_once(':')
                            .map(|(_, r)| r.to_string())
                            .unwrap_or_else(|| cfg.id.clone());
                        WorkerHandle::Device(DeviceCaptureWorker::start(
                            raw_id,
                            cfg.kind,
                            ring.clone(),
                        ))
                    }
                    AudioSourceKind::ProcessLoopback => {
                        let pid = cfg.process_id.unwrap_or(0);
                        WorkerHandle::Process(ProcessLoopbackWorker::start(pid, ring.clone()))
                    }
                };
                guard.push(Arc::new(MixerChannel {
                    id: cfg.id.clone(),
                    name: cfg.name.clone(),
                    enabled: AtomicBool::new(cfg.enabled),
                    muted: AtomicBool::new(cfg.muted),
                    volume_bits: AtomicU32::new(cfg.clamped_volume().to_bits()),
                    peak_bits: AtomicU32::new(0.0f32.to_bits()),
                    clipping: AtomicBool::new(false),
                    ring,
                    _worker: worker,
                }));
            }
        }
    }

    pub fn set_gain(&self, id: &str, volume: f32) {
        let guard = self.channels.lock();
        if let Some(ch) = guard.iter().find(|c| c.id == id) {
            ch.set_volume(volume);
        }
    }

    pub fn set_muted(&self, id: &str, muted: bool) {
        let guard = self.channels.lock();
        if let Some(ch) = guard.iter().find(|c| c.id == id) {
            ch.muted.store(muted, Ordering::Relaxed);
        }
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) {
        let guard = self.channels.lock();
        if let Some(ch) = guard.iter().find(|c| c.id == id) {
            ch.enabled.store(enabled, Ordering::Relaxed);
        }
    }

    /// Discard any queued pre-arm audio in all channel rings so recording starts in lockstep with video.
    pub fn flush_rings(&self) {
        let channels: Vec<Arc<MixerChannel>> = self.channels.lock().clone();
        for ch in channels {
            ch.ring.lock().clear();
        }
    }

    /// Pull one 10ms chunk (`480` stereo frames = `960` i16 samples) from every channel.
    ///
    /// Returns one chunk per enabled source (so editors get each source on its own track)
    /// plus a `master` mix of all enabled, unmuted sources (so simple players, browsers and
    /// chat apps — which only play the first audio track — still hear everything).
    /// Live VU meters are updated for all configured sources.
    pub fn pull_chunks(&self) -> PulledAudio {
        let mut out = PulledAudio::default();
        self.pull_chunks_into(&mut out);
        out
    }

    /// [`Self::pull_chunks`] into an existing `PulledAudio`, reusing its buffers (and track
    /// id/name strings while the source list is unchanged).
    pub fn pull_chunks_into(&self, out: &mut PulledAudio) {
        let sample_count = MIX_CHUNK_FRAMES * 2;
        // Never allow more than ~150ms of stale buffered audio to accumulate in a channel ring.
        let max_lag_samples = sample_count * 15;
        out.mix.clear();
        out.mix.resize(sample_count, 0.0);
        let mut used_tracks = 0usize;

        let channels = self.channels.lock();
        for ch in channels.iter() {
            let enabled = ch.enabled.load(Ordering::Relaxed);
            let muted = ch.muted.load(Ordering::Relaxed);
            let gain = ch.volume();

            out.pulled.clear();
            out.pulled.resize(sample_count, 0.0);
            {
                let mut ring = ch.ring.lock();
                if ring.len() > max_lag_samples {
                    let drop_count = ring.len() - max_lag_samples;
                    ring.drain(..drop_count);
                }
                let avail = ring.len().min(sample_count);
                for (slot, v) in out.pulled.iter_mut().zip(ring.drain(..avail)) {
                    *slot = v;
                }
            }

            let track = if enabled {
                if used_tracks == out.tracks.len() {
                    out.tracks.push(AudioTrackChunk {
                        id: ch.id.clone(),
                        name: ch.name.clone(),
                        pcm_i16: Vec::with_capacity(sample_count),
                    });
                } else if out.tracks[used_tracks].id != ch.id || out.tracks[used_tracks].name != ch.name {
                    out.tracks[used_tracks].id = ch.id.clone();
                    out.tracks[used_tracks].name = ch.name.clone();
                }
                let t = &mut out.tracks[used_tracks];
                t.pcm_i16.clear();
                used_tracks += 1;
                Some(t)
            } else {
                None
            };

            let mut raw_peak = 0.0f32;
            match track {
                Some(t) => {
                    for (i, &sample) in out.pulled.iter().enumerate() {
                        let scaled = if muted { 0.0 } else { sample * gain };
                        raw_peak = raw_peak.max(scaled.abs());
                        out.mix[i] += scaled;
                        t.pcm_i16.push(soft_limit_to_i16(scaled));
                    }
                }
                None => {
                    for &sample in out.pulled.iter() {
                        let scaled = if muted { 0.0 } else { sample * gain };
                        raw_peak = raw_peak.max(scaled.abs());
                    }
                }
            }

            // Smooth meter ballistics (fast attack, silky exponential decay)
            let prev = ch.peak();
            let clamped = raw_peak.min(1.0);
            let smoothed = if clamped > prev {
                clamped
            } else {
                prev * 0.86 + clamped * 0.14
            };
            ch.peak_bits.store(smoothed.to_bits(), Ordering::Relaxed);
            ch.clipping.store(raw_peak > 0.99, Ordering::Relaxed);
        }
        drop(channels);

        out.tracks.truncate(used_tracks);
        out.master_i16.clear();
        out.master_i16
            .extend(out.mix.iter().map(|&s| soft_limit_to_i16(s)));
    }

    pub fn meter_snapshot(&self) -> Vec<AudioMeterLevel> {
        self.channels
            .lock()
            .iter()
            .map(|ch| AudioMeterLevel {
                id: ch.id.clone(),
                level: ch.peak(),
                clipping: ch.clipping.load(Ordering::Relaxed),
            })
            .collect()
    }
}

/// Gentle soft-knee limiter above -1 dBFS (`0.891`) so boosted multi-source mixes never harsh-clip.
#[inline]
pub fn soft_limit_to_i16(sample: f32) -> i16 {
    let limited = if sample.abs() <= 0.891 {
        sample
    } else {
        let sign = sample.signum();
        let excess = sample.abs() - 0.891;
        sign * (0.891 + 0.109 * (excess / 0.109).tanh())
    };
    (limited.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_limiter_preserves_unity_and_caps_overload() {
        assert_eq!(soft_limit_to_i16(0.0), 0);
        assert!((soft_limit_to_i16(0.5) - 16384).abs() <= 1);
        let hot = soft_limit_to_i16(3.0);
        assert!(hot > 29000);
        let neg_hot = soft_limit_to_i16(-3.0);
        assert!(neg_hot < -29000);
    }

    #[test]
    fn soft_limiter_is_monotonic() {
        let mut prev = i16::MIN;
        for i in -400..=400 {
            let v = soft_limit_to_i16(i as f32 / 100.0);
            assert!(v >= prev, "not monotonic at {i}");
            prev = v;
        }
    }

    #[test]
    fn empty_mixer_still_yields_silent_master_chunk() {
        let mixer = AudioMixer::new();
        let pulled = mixer.pull_chunks();
        assert!(pulled.tracks.is_empty());
        assert_eq!(pulled.master_i16.len(), MIX_CHUNK_FRAMES * 2);
        assert!(pulled.master_i16.iter().all(|&s| s == 0));
    }
}
