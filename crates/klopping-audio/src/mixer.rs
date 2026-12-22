use crate::device_capture::{DeviceCaptureWorker, DeviceConnectionState};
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
    pub state: DeviceConnectionState,
}

enum WorkerHandle {
    Device(DeviceCaptureWorker),
    Process(ProcessLoopbackWorker),
}

impl WorkerHandle {
    fn state(&self) -> DeviceConnectionState {
        match self {
            WorkerHandle::Device(w) => w.state(),
            WorkerHandle::Process(w) => w.state(),
        }
    }

    fn is_connected(&self) -> bool {
        match self {
            WorkerHandle::Device(w) => w.is_connected(),
            WorkerHandle::Process(w) => w.is_connected(),
        }
    }

    fn matches_raw_device_id(&self, raw_id: &str) -> bool {
        match self {
            WorkerHandle::Device(w) => w.raw_device_id().eq_ignore_ascii_case(raw_id),
            WorkerHandle::Process(_) => false,
        }
    }

    fn wake_if_offline(&self) {
        if let WorkerHandle::Device(w) = self {
            w.wake_if_offline();
        }
    }

    fn force_reconnect(&self) {
        if let WorkerHandle::Device(w) = self {
            w.force_reconnect();
        }
    }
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
    /// One chunk per enabled, connected source.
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
    worker: WorkerHandle,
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

    /// Reconcile running WASAPI capture workers with the user's enabled sources.
    ///
    /// Only enabled sources hold active WASAPI workers so disabled devices never tie up
    /// Bluetooth/USB audio handles, and disabling + re-enabling always starts a fresh session.
    pub fn sync_sources(&self, configs: &[AudioSourceConfig]) {
        let mut guard = self.channels.lock();

        // Drop channels that were removed or disabled.
        guard.retain(|ch| configs.iter().any(|c| c.enabled && c.id == ch.id));

        for cfg in configs.iter().filter(|c| c.enabled) {
            if let Some(existing) = guard.iter().find(|c| c.id == cfg.id) {
                existing.enabled.store(true, Ordering::Relaxed);
                existing.muted.store(cfg.muted, Ordering::Relaxed);
                existing.set_volume(cfg.clamped_volume());
                existing.worker.wake_if_offline();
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
                    enabled: AtomicBool::new(true),
                    muted: AtomicBool::new(cfg.muted),
                    volume_bits: AtomicU32::new(cfg.clamped_volume().to_bits()),
                    peak_bits: AtomicU32::new(0.0f32.to_bits()),
                    clipping: AtomicBool::new(false),
                    ring,
                    worker,
                }));
            }
        }
    }

    /// Notify capture workers that a specific Windows audio endpoint changed state or format.
    pub fn notify_device_changed(&self, raw_device_id: &str, force: bool) {
        let guard = self.channels.lock();
        for ch in guard.iter() {
            if ch.worker.matches_raw_device_id(raw_device_id) {
                if force {
                    ch.worker.force_reconnect();
                } else {
                    ch.worker.wake_if_offline();
                }
            }
        }
    }

    /// Wake every currently disconnected or reconnecting device worker to retry immediately.
    pub fn reconnect_offline_devices(&self) {
        let guard = self.channels.lock();
        for ch in guard.iter() {
            ch.worker.wake_if_offline();
        }
    }

    pub fn is_channel_connected(&self, id: &str) -> bool {
        self.channels
            .lock()
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.worker.is_connected())
            .unwrap_or(false)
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

    /// Drain channel rings and update live VU meters while the replay pipeline is paused.
    pub fn poll_meters_when_idle(&self) {
        let channels = self.channels.lock();
        for ch in channels.iter() {
            let connected = ch.worker.is_connected();
            let muted = ch.muted.load(Ordering::Relaxed);
            let gain = ch.volume();

            let mut raw_peak = 0.0f32;
            {
                let mut ring = ch.ring.lock();
                if connected && !muted {
                    for sample in ring.drain(..) {
                        raw_peak = raw_peak.max((sample * gain).abs());
                    }
                } else {
                    ring.clear();
                }
            }

            if !connected {
                ch.peak_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                ch.clipping.store(false, Ordering::Relaxed);
                continue;
            }

            let prev = ch.peak();
            let clamped = raw_peak.min(1.0);
            let smoothed = if clamped > prev {
                clamped
            } else {
                prev * 0.72 + clamped * 0.28
            };
            ch.peak_bits.store(smoothed.to_bits(), Ordering::Relaxed);
            ch.clipping.store(raw_peak > 0.99, Ordering::Relaxed);
        }
    }

    /// Pull one 10ms chunk (`480` stereo frames = `960` i16 samples) from every channel.
    ///
    /// Returns one chunk per enabled, connected source (so editors get each active source on its
    /// own track without empty tracks for unplugged headsets) plus a `master` mix of all enabled,
    /// unmuted sources (so simple players, browsers and chat apps still hear everything).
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
            let connected = ch.worker.is_connected();
            let muted = ch.muted.load(Ordering::Relaxed);
            let gain = ch.volume();

            if !connected {
                ch.ring.lock().clear();
                ch.peak_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                ch.clipping.store(false, Ordering::Relaxed);
                continue;
            }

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
                } else if out.tracks[used_tracks].id != ch.id
                    || out.tracks[used_tracks].name != ch.name
                {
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
                state: ch.worker.state(),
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

    #[test]
    fn disabled_and_offline_sources_produce_no_active_tracks() {
        let mixer = AudioMixer::new();
        let disabled = AudioSourceConfig {
            id: "render:{0.0.0.00000000}.{nonexistent-disabled}".into(),
            kind: AudioSourceKind::DeviceRender,
            name: "Disabled Headset".into(),
            process_id: None,
            enabled: false,
            volume: 1.0,
            muted: false,
        };
        let offline_enabled = AudioSourceConfig {
            id: "render:{0.0.0.00000000}.{nonexistent-offline}".into(),
            kind: AudioSourceKind::DeviceRender,
            name: "Unplugged Headset".into(),
            process_id: None,
            enabled: true,
            volume: 1.0,
            muted: false,
        };
        mixer.sync_sources(&[disabled, offline_enabled.clone()]);

        // Disabled sources hold no worker; enabled offline source holds a worker in non-connected state.
        let meters = mixer.meter_snapshot();
        assert_eq!(meters.len(), 1);
        assert_eq!(meters[0].id, offline_enabled.id);
        assert_ne!(meters[0].state, DeviceConnectionState::Connected);
        assert!(!mixer.is_channel_connected(&offline_enabled.id));

        // Disconnected enabled sources must not emit silent per-source clip tracks.
        let pulled = mixer.pull_chunks();
        assert!(pulled.tracks.is_empty());
        assert_eq!(pulled.master_i16.len(), MIX_CHUNK_FRAMES * 2);

        // Disabling drops the worker cleanly.
        mixer.sync_sources(&[AudioSourceConfig {
            enabled: false,
            ..offline_enabled
        }]);
        assert!(mixer.meter_snapshot().is_empty());
    }
}
