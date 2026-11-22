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

    /// Pull one 10ms chunk (`480` stereo frames = `960` i16 samples) per enabled audio source
    /// so each enabled source can be encoded as its own independent audio track, while updating
    /// live VU meters for all configured sources.
    pub fn pull_track_chunks_i16(&self) -> Vec<AudioTrackChunk> {
        let sample_count = MIX_CHUNK_FRAMES * 2;
        // Never allow more than ~150ms of stale buffered audio to accumulate in a channel ring.
        let max_lag_samples = sample_count * 15;
        let channels: Vec<Arc<MixerChannel>> = self.channels.lock().clone();
        let mut tracks = Vec::with_capacity(channels.len());

        for ch in channels {
            let enabled = ch.enabled.load(Ordering::Relaxed);
            let muted = ch.muted.load(Ordering::Relaxed);
            let gain = ch.volume();

            let mut pulled = vec![0.0f32; sample_count];
            {
                let mut ring = ch.ring.lock();
                if ring.len() > max_lag_samples {
                    let drop_count = ring.len() - max_lag_samples;
                    ring.drain(..drop_count);
                }
                let avail = ring.len().min(sample_count);
                for slot in pulled.iter_mut().take(avail) {
                    if let Some(v) = ring.pop_front() {
                        *slot = v;
                    }
                }
            }

            let mut raw_peak = 0.0f32;
            let mut pcm_i16 = if enabled {
                Vec::with_capacity(sample_count)
            } else {
                Vec::new()
            };

            for &sample in &pulled {
                let scaled = if muted { 0.0 } else { sample * gain };
                let abs = scaled.abs();
                if abs > raw_peak {
                    raw_peak = abs;
                }
                if enabled {
                    pcm_i16.push(soft_limit_to_i16(scaled));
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

            if enabled {
                tracks.push(AudioTrackChunk {
                    id: ch.id.clone(),
                    name: ch.name.clone(),
                    pcm_i16,
                });
            }
        }

        tracks
    }

    /// Mix one 10ms chunk (`480` stereo frames = `960` i16 samples) across all enabled channels.
    pub fn mix_chunk_i16(&self) -> Vec<i16> {
        let sample_count = MIX_CHUNK_FRAMES * 2;
        // Never allow more than ~150ms of stale buffered audio to accumulate in a channel ring.
        let max_lag_samples = sample_count * 15;
        let mut accum = vec![0.0f32; sample_count];
        let channels: Vec<Arc<MixerChannel>> = self.channels.lock().clone();

        for ch in channels {
            let enabled = ch.enabled.load(Ordering::Relaxed);
            let muted = ch.muted.load(Ordering::Relaxed);
            let gain = ch.volume();

            let mut pulled = vec![0.0f32; sample_count];
            {
                let mut ring = ch.ring.lock();
                if ring.len() > max_lag_samples {
                    let drop_count = ring.len() - max_lag_samples;
                    ring.drain(..drop_count);
                }
                let avail = ring.len().min(sample_count);
                for slot in pulled.iter_mut().take(avail) {
                    if let Some(v) = ring.pop_front() {
                        *slot = v;
                    }
                }
            }

            let mut raw_peak = 0.0f32;
            for (i, &sample) in pulled.iter().enumerate() {
                let scaled = if muted { 0.0 } else { sample * gain };
                let abs = scaled.abs();
                if abs > raw_peak {
                    raw_peak = abs;
                }
                if enabled && !muted {
                    accum[i] += scaled;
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

        accum.into_iter().map(soft_limit_to_i16).collect()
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
}
