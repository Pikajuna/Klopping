use crate::system::{format_bytes, free_disk_bytes};
use crate::timer::PreciseSleeper;
use klopping_audio::mixer::{
    AudioMeterLevel, AudioMixer, PulledAudio, MASTER_TRACK_ID, MASTER_TRACK_NAME,
};
use klopping_audio::{MIX_CHANNELS, MIX_CHUNK_FRAMES, MIX_SAMPLE_RATE};
use klopping_capture::create_capture_source;
use klopping_capture::d3d::{D3DContext, GpuScalerNv12};
use klopping_core::clip::{generate_clip_filename, sanitize_app_tag, unique_clip_path, ClipMetadata};
use klopping_core::config::KloppingConfig;
use klopping_core::pacing::{FramePacer, OverloadDetector};
use klopping_core::{KloppingError, Result};
use klopping_encoder::mf_encoder::{AacAudioEncoder, HardwareVideoEncoder};
use klopping_encoder::replay_buffer::{
    estimate_buffer_bytes, AudioTrackInfo, BufferTelemetry, ReplayBuffer, StreamHeaderInfo,
};
use klopping_encoder::{write_replay_clip, HNS_PER_SEC};
use klopping_overlay::HudOverlay;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Consecutive capture errors before the capture source is torn down and rebuilt.
const CAPTURE_ERRORS_BEFORE_REBUILD: u32 = 30;
/// Minimum delay between capture source rebuild attempts.
const CAPTURE_REBUILD_INTERVAL: Duration = Duration::from_secs(2);
/// Consecutive encode errors before the hardware encoder is rebuilt.
const ENCODE_ERRORS_BEFORE_REBUILD: u32 = 15;
/// Free space kept in reserve on the clips drive, on top of the clip itself.
const DISK_RESERVE_BYTES: u64 = 256 * 1024 * 1024;
/// How often the video thread checks whether an idle source (no game) became active again.
const IDLE_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Folder for the disk-backed replay buffer's temporary segment files.
fn replay_spill_dir() -> PathBuf {
    std::env::temp_dir().join("Klopping").join("replay-buffer")
}

/// Lowers the calling thread's priority until dropped. Clip saving runs on a shared
/// blocking-pool thread, so the old priority is restored afterwards.
pub(crate) struct BelowNormalPriority(i32);

impl BelowNormalPriority {
    pub(crate) fn enter() -> Self {
        use windows::Win32::System::Threading::{
            GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        unsafe {
            let previous = GetThreadPriority(GetCurrentThread());
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            Self(previous)
        }
    }
}

impl Drop for BelowNormalPriority {
    fn drop(&mut self) {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY,
        };
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(self.0));
        }
    }
}

/// Run the calling capture/encode thread slightly above normal priority. Each wake-up does
/// well under a millisecond of CPU work, so this costs the game nothing, but it keeps frame
/// pacing steady while a CPU-heavy game (e.g. Minecraft) keeps every core busy.
fn raise_current_thread_priority() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineStatus {
    pub running: bool,
    pub backend_name: String,
    pub encoder_name: String,
    pub output_width: u32,
    pub output_height: u32,
    pub target_fps: u32,
    pub measured_fps: f32,
    /// Frames are being skipped because this PC cannot record at the chosen settings.
    pub overloaded: bool,
    pub buffer: BufferTelemetry,
    pub last_error: Option<String>,
    /// Game / app currently being captured, when known.
    pub active_app: Option<String>,
    /// Recording is paused because no game is focused (record-only-in-game mode).
    pub idle: bool,
}

struct RunningWorkers {
    stop: Arc<AtomicBool>,
    video_thread: Option<JoinHandle<()>>,
    audio_thread: Option<JoinHandle<()>>,
}

impl Drop for RunningWorkers {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.video_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.audio_thread.take() {
            let _ = h.join();
        }
    }
}

pub struct KloppingPipeline {
    audio_mixer: Arc<AudioMixer>,
    replay_buffer: Arc<ReplayBuffer>,
    overlay: Arc<HudOverlay>,
    status: Arc<Mutex<PipelineStatus>>,
    active_app: Arc<Mutex<Option<String>>>,
    workers: Mutex<Option<RunningWorkers>>,
}

fn new_aac_track(id: &str, name: &str) -> Result<(AacAudioEncoder, AudioTrackInfo)> {
    let enc = AacAudioEncoder::new()?;
    let info = AudioTrackInfo {
        id: id.to_string(),
        name: name.to_string(),
        user_data: enc.user_data().to_vec(),
        sample_rate: MIX_SAMPLE_RATE,
        channels: MIX_CHANNELS as u32,
        avg_bytes_per_sec: enc.avg_bytes_per_sec(),
    };
    Ok((enc, info))
}

/// Bitrate (bps) the pipeline will use for `config` given the source size. Recommended
/// bitrates are scaled down for codecs that need less for the same quality (AV1).
pub fn resolve_bitrate_bps(config: &KloppingConfig, src_w: u32, src_h: u32) -> u32 {
    let kbps = config.custom_bitrate_kbps.unwrap_or_else(|| {
        let base = config
            .quality_preset
            .recommended_bitrate_kbps(config.fps, src_w, src_h);
        (base as f64 * config.codec.bitrate_factor()).round() as u32
    });
    kbps * 1000
}

/// Estimated replay-buffer RAM for `config`, before the buffer is armed.
pub fn estimate_buffer_memory(config: &KloppingConfig, src_w: u32, src_h: u32) -> u64 {
    let enabled = config.audio_sources.iter().filter(|s| s.enabled).count() as u64;
    // Master mix track + one track per source when more than one source is enabled.
    let audio_tracks = 1 + if enabled > 1 { enabled } else { 0 };
    let audio_rate = audio_tracks * 24_000;
    estimate_buffer_bytes(
        resolve_bitrate_bps(config, src_w, src_h),
        audio_rate,
        config.replay_duration_secs,
    )
}

impl KloppingPipeline {
    pub fn new(initial_config: &KloppingConfig) -> Self {
        let audio_mixer = Arc::new(AudioMixer::new());
        audio_mixer.sync_sources(&initial_config.audio_sources);

        let replay_buffer = Arc::new(ReplayBuffer::new(initial_config.replay_duration_secs));
        // Segment files are deleted on close, even after a crash; this catches anything left
        // behind if Windows could not.
        klopping_encoder::spill::clean_stale_segments(&replay_spill_dir());
        let overlay = Arc::new(HudOverlay::start(initial_config.overlay_enabled));

        let status = Arc::new(Mutex::new(PipelineStatus {
            running: false,
            backend_name: "Idle".into(),
            encoder_name: "Ready (Media Foundation hardware encoder)".into(),
            output_width: 0,
            output_height: 0,
            target_fps: initial_config.fps,
            measured_fps: 0.0,
            overloaded: false,
            buffer: replay_buffer.telemetry(),
            last_error: None,
            active_app: None,
            idle: false,
        }));

        Self {
            audio_mixer,
            replay_buffer,
            overlay,
            status,
            active_app: Arc::new(Mutex::new(None)),
            workers: Mutex::new(None),
        }
    }

    pub fn audio_mixer(&self) -> Arc<AudioMixer> {
        self.audio_mixer.clone()
    }

    pub fn is_running(&self) -> bool {
        self.workers.lock().is_some()
    }

    pub fn status(&self) -> PipelineStatus {
        let mut s = self.status.lock().clone();
        s.buffer = self.replay_buffer.telemetry();
        s.active_app = self.active_app.lock().clone();
        s
    }

    pub fn meter_snapshot(&self) -> Vec<AudioMeterLevel> {
        self.audio_mixer.meter_snapshot()
    }

    pub fn sync_audio_sources(&self, config: &KloppingConfig) {
        self.audio_mixer.sync_sources(&config.audio_sources);
    }

    pub fn set_overlay_enabled(&self, enabled: bool) {
        self.overlay.set_enabled(enabled);
    }

    pub fn update_replay_duration(&self, secs: u32) {
        self.replay_buffer.update_target_secs(secs);
    }

    pub fn start(&self, config: &KloppingConfig) -> Result<PipelineStatus> {
        self.stop();

        self.audio_mixer.sync_sources(&config.audio_sources);
        self.overlay.set_enabled(config.overlay_enabled);

        let d3d = D3DContext::new()?;
        let source = create_capture_source(&d3d, &config.capture_target)?;
        let (src_w, src_h) = source.dimensions();
        let (out_w, out_h) = config.quality_preset.resolve_dimensions(src_w, src_h);
        let bitrate_bps = resolve_bitrate_bps(config, src_w, src_h);
        let fps = config.fps.max(15);
        let codec = config.codec;
        let keyframe_secs = config.keyframe_interval_secs;

        let scaler = GpuScalerNv12::new(&d3d, src_w, src_h, out_w, out_h, fps)?;
        let video_encoder = HardwareVideoEncoder::new(
            &d3d.device,
            &d3d.context,
            out_w,
            out_h,
            fps,
            bitrate_bps,
            codec,
            keyframe_secs,
        )?;

        // Track 0 is always the mixed-down master so players that only play the first audio
        // track (browsers, Discord, phones) hear every source. With 2+ connected sources, each
        // connected source additionally gets its own track for editing software; unplugged
        // devices stay enabled in the mixer and register dynamically once reconnected.
        let connected_enabled_sources: Vec<_> = config
            .audio_sources
            .iter()
            .filter(|s| s.enabled && self.audio_mixer.is_channel_connected(&s.id))
            .collect();
        let mut initial_audio_encoders: Vec<(String, usize, AacAudioEncoder)> = Vec::new();
        let mut initial_audio_tracks: Vec<AudioTrackInfo> = Vec::new();
        let (master_enc, master_info) = new_aac_track(MASTER_TRACK_ID, MASTER_TRACK_NAME)?;
        initial_audio_tracks.push(master_info);
        initial_audio_encoders.push((MASTER_TRACK_ID.to_string(), 0, master_enc));
        if connected_enabled_sources.len() > 1 {
            for src in connected_enabled_sources {
                let (enc, info) = new_aac_track(&src.id, &src.name)?;
                let track_index = initial_audio_tracks.len();
                initial_audio_tracks.push(info);
                initial_audio_encoders.push((src.id.clone(), track_index, enc));
            }
        }

        let backend_name = source.backend_name().to_string();
        let encoder_name = video_encoder.encoder_name().to_string();

        let header = StreamHeaderInfo {
            width: out_w,
            height: out_h,
            fps,
            bitrate_bps,
            codec,
            video_seq_header: video_encoder.seq_header().to_vec(),
            audio_tracks: initial_audio_tracks,
        };
        // Large buffers (long durations / high bitrates) live in temporary files so they do
        // not take gigabytes of RAM; see `BufferStorage`.
        let estimated = estimate_buffer_memory(config, src_w, src_h);
        let on_disk = config.buffer_storage.use_disk(estimated);
        self.replay_buffer
            .set_spill_dir(on_disk.then(replay_spill_dir));
        if on_disk {
            tracing::info!(
                "Replay buffer on disk ({} estimated) in {}",
                format_bytes(estimated),
                replay_spill_dir().display()
            );
        }
        self.replay_buffer.configure(header, config.replay_duration_secs);

        {
            let mut st = self.status.lock();
            st.running = true;
            st.backend_name = backend_name;
            st.encoder_name = encoder_name;
            st.output_width = out_w;
            st.output_height = out_h;
            st.target_fps = fps;
            st.measured_fps = fps as f32;
            st.overloaded = false;
            st.last_error = None;
            st.idle = false;
        }
        *self.active_app.lock() = None;

        let stop = Arc::new(AtomicBool::new(false));
        // Record-only-in-game: while the source is idle nothing is encoded, and the idle time
        // is cut out of the timeline (subtracted from every later timestamp) so the buffer
        // stays one continuous recording with no gap, and eviction keeps the game footage.
        let idle = Arc::new(AtomicBool::new(false));
        let idle_offset_100ns = Arc::new(AtomicI64::new(0));
        // Flush any pre-arm queued audio so audio and video start in exact lockstep.
        self.audio_mixer.flush_rings();
        let start_epoch = Instant::now();

        // Video capture + GPU scale/NV12 + hardware encode thread
        let v_stop = stop.clone();
        let v_rb = self.replay_buffer.clone();
        let v_status = self.status.clone();
        let v_app = self.active_app.clone();
        let v_target = config.capture_target.clone();
        let d3d_clone = d3d.clone();
        let v_idle = idle.clone();
        let v_idle_offset = idle_offset_100ns.clone();

        let video_thread = std::thread::Builder::new()
            .name("klopping-video-pipeline".into())
            .spawn(move || {
                raise_current_thread_priority();
                let sleeper = PreciseSleeper::new();
                let mut pacer = FramePacer::new(fps, start_epoch);
                // Longest wait for a free encoder slot before this frame is skipped. Half a
                // frame keeps the captured image close to its timestamp.
                let encoder_wait = pacer.interval() / 2;
                let mut overload = OverloadDetector::default();
                let mut source = source;
                let mut scaler = scaler;
                let mut video_encoder = video_encoder;
                let mut frames_in_window = 0u32;
                let mut window_start = Instant::now();
                // Last converted NV12 frame.
                // A static screen (menus, paused game, idle desktop) re-encodes the previous
                // NV12 frame instead of running the GPU scaler again on identical pixels.
                let mut last_nv12 = None;
                let mut capture_failures = 0u32;
                let mut encode_failures = 0u32;
                let mut error_shown = false;
                let mut last_source_rebuild = Instant::now();
                let mut last_app_poll = Instant::now() - Duration::from_secs(1);
                // Scheduled tick at which the source went idle.
                let mut idle_since: Option<Instant> = None;

                let report_error = |msg: String, shown: &mut bool| {
                    v_status.lock().last_error = Some(msg);
                    *shown = true;
                };

                while !v_stop.load(Ordering::Relaxed) {
                    sleeper.sleep_until(pacer.next_tick());
                    if v_stop.load(Ordering::Relaxed) {
                        break;
                    }

                    // Stamp frames with their scheduled tick, not "whenever capture returned":
                    // the output is constant-frame-rate, so this removes capture-latency jitter
                    // and keeps audio/video locked to the same wall clock.
                    let tick = pacer.advance(Instant::now());

                    let elapsed = window_start.elapsed().as_secs_f32();
                    if elapsed >= 1.0 {
                        let measured = (frames_in_window as f32) / elapsed;
                        // Without an image to record (capture starting or failing), a low
                        // framerate says nothing about the encoder.
                        let overloaded = if last_nv12.is_some() && capture_failures == 0 {
                            overload.observe(measured, fps)
                        } else {
                            overload = OverloadDetector::default();
                            false
                        };
                        let mut st = v_status.lock();
                        st.measured_fps = measured;
                        if overloaded != st.overloaded {
                            st.overloaded = overloaded;
                            if overloaded {
                                tracing::warn!("Recording cannot keep up: {measured:.0} of {fps} fps");
                            } else {
                                tracing::info!("Recording keeps up again at {fps} fps");
                            }
                        }
                        drop(st);
                        frames_in_window = 0;
                        window_start = Instant::now();
                    }

                    if last_app_poll.elapsed() >= Duration::from_secs(1) {
                        last_app_poll = Instant::now();
                        *v_app.lock() = source.active_app_name();
                    }

                    // Ask for a free encoder slot before capturing: when there is none, this
                    // one frame is skipped without spending any GPU time on it. An encoder
                    // error is handled below, together with the errors from encoding.
                    let mut packets = Vec::new();
                    let ready = video_encoder.poll_ready(encoder_wait, &mut packets);
                    for pkt in packets {
                        v_rb.push_video(pkt);
                    }
                    if matches!(ready, Ok(false)) {
                        continue;
                    }

                    // The newest image is already waiting (see `release_frame`), so never block
                    // here: with no new image, the previous frame is encoded again.
                    let frame_result = source.next_frame(0);
                    if source.is_idle() {
                        if idle_since.is_none() {
                            idle_since = Some(tick);
                            v_idle.store(true, Ordering::Release);
                            let mut st = v_status.lock();
                            st.idle = true;
                            st.measured_fps = 0.0;
                            st.overloaded = false;
                            overload = OverloadDetector::default();
                            tracing::info!("No game focused: recording paused");
                        }
                        // Only the source's foreground polling has to keep running.
                        pacer.restart_at(Instant::now() + IDLE_POLL_INTERVAL);
                        frames_in_window = 0;
                        window_start = Instant::now();
                        continue;
                    }
                    if let Some(since) = idle_since.take() {
                        let skipped = (tick.saturating_duration_since(since).as_nanos() / 100) as i64;
                        // Offset first, then the flag: the audio thread reads them in reverse.
                        v_idle_offset.fetch_add(skipped, Ordering::AcqRel);
                        v_idle.store(false, Ordering::Release);
                        v_status.lock().idle = false;
                        tracing::info!("Game focused: recording resumed");
                    }
                    let pts_100ns = (tick.saturating_duration_since(start_epoch).as_nanos() / 100)
                        as i64
                        - v_idle_offset.load(Ordering::Acquire);

                    let mut fresh_texture = None;
                    match frame_result {
                        Ok(Some(frame)) => {
                            capture_failures = 0;
                            let (in_w, in_h, cur_out_w, cur_out_h) = scaler.dimensions();
                            if frame.width != in_w || frame.height != in_h {
                                // Output size is fixed for the session, so only the scaler needs
                                // rebuilding; the new source is aspect-fit into the same frame.
                                match GpuScalerNv12::new(
                                    &d3d_clone,
                                    frame.width,
                                    frame.height,
                                    cur_out_w,
                                    cur_out_h,
                                    fps,
                                ) {
                                    Ok(new_scaler) => {
                                        scaler = new_scaler;
                                    }
                                    Err(e) => {
                                        tracing::warn!("Scaler rebuild for {}x{} failed: {e}", frame.width, frame.height);
                                        report_error(
                                            format!("Resolution change to {}x{} failed: {e}", frame.width, frame.height),
                                            &mut error_shown,
                                        );
                                        // Don't feed a mismatched texture into the old scaler.
                                        continue;
                                    }
                                }
                            }
                            // Only a new image is converted. The texture of an older one may
                            // already be back with Windows and can no longer be read.
                            fresh_texture = frame.updated.then_some(frame.texture);
                        }
                        Ok(None) => {}
                        Err(e) => {
                            capture_failures += 1;
                            tracing::warn!("Capture frame error ({capture_failures}x): {e}");
                            report_error(e.to_string(), &mut error_shown);
                            if capture_failures >= CAPTURE_ERRORS_BEFORE_REBUILD
                                && last_source_rebuild.elapsed() >= CAPTURE_REBUILD_INTERVAL
                            {
                                last_source_rebuild = Instant::now();
                                match create_capture_source(&d3d_clone, &v_target) {
                                    Ok(new_source) => {
                                        tracing::info!("Capture source rebuilt after repeated errors");
                                        v_status.lock().backend_name =
                                            new_source.backend_name().to_string();
                                        source = new_source;
                                        capture_failures = 0;
                                    }
                                    Err(e) => {
                                        report_error(
                                            format!("Capture lost and could not restart: {e}"),
                                            &mut error_shown,
                                        );
                                    }
                                }
                            }
                            continue;
                        }
                    }

                    let converted = match fresh_texture {
                        Some(tex) => scaler.convert(&tex).map(|nv12| {
                            source.release_frame();
                            last_nv12 = Some(nv12);
                        }),
                        None => Ok(()),
                    };
                    match (converted, &last_nv12) {
                        (Ok(()), Some(nv12_tex)) => {
                            let encoded = ready
                                .and_then(|_| video_encoder.encode_nv12_frame(nv12_tex, pts_100ns));
                            match encoded {
                                Ok(packets) => {
                                    encode_failures = 0;
                                    let seq = video_encoder.seq_header();
                                    if !seq.is_empty() {
                                        v_rb.update_video_seq_header(seq);
                                    }
                                    for pkt in packets {
                                        v_rb.push_video(pkt);
                                    }
                                    frames_in_window += 1;
                                    if error_shown && capture_failures == 0 {
                                        v_status.lock().last_error = None;
                                        error_shown = false;
                                    }
                                }
                                Err(e) => {
                                    encode_failures += 1;
                                    tracing::warn!("Video encode error ({encode_failures}x): {e}");
                                    report_error(e.to_string(), &mut error_shown);
                                    if encode_failures >= ENCODE_ERRORS_BEFORE_REBUILD {
                                        encode_failures = 0;
                                        match HardwareVideoEncoder::new(
                                            &d3d_clone.device,
                                            &d3d_clone.context,
                                            out_w,
                                            out_h,
                                            fps,
                                            bitrate_bps,
                                            codec,
                                            keyframe_secs,
                                        ) {
                                            Ok(new_enc) => {
                                                tracing::warn!("Hardware encoder rebuilt; replay buffer restarted");
                                                v_rb.restart_video_stream(new_enc.seq_header().to_vec());
                                                v_status.lock().encoder_name =
                                                    new_enc.encoder_name().to_string();
                                                video_encoder = new_enc;
                                            }
                                            Err(e) => report_error(
                                                format!("Encoder failed and could not restart: {e}"),
                                                &mut error_shown,
                                            ),
                                        }
                                    }
                                }
                            }
                        }
                        (Ok(()), None) => {}
                        (Err(e), _) => {
                            tracing::warn!("GPU NV12 convert error: {e}");
                            report_error(format!("GPU color conversion failed: {e}"), &mut error_shown);
                        }
                    }
                }
            })
            .map_err(|e| KloppingError::Capture(format!("Failed spawning video thread: {e}")))?;

        // Multi-track audio capture + per-track AAC encode thread (10ms chunks = 480 frames @ 48kHz),
        // strictly wall-clock locked to `start_epoch` so Alt-Tab stalls never desync audio from video.
        let a_stop = stop.clone();
        let a_rb = self.replay_buffer.clone();
        let a_mixer = self.audio_mixer.clone();
        let a_idle = idle.clone();
        let a_idle_offset = idle_offset_100ns.clone();

        let audio_thread = std::thread::Builder::new()
            .name("klopping-audio-pipeline".into())
            .spawn(move || {
                raise_current_thread_priority();
                let sleeper = PreciseSleeper::new();
                let mut encoders = initial_audio_encoders;
                let mut total_samples: i64 = 0;
                let chunk_frames = MIX_CHUNK_FRAMES as i64;
                let sample_rate = MIX_SAMPLE_RATE as i64;
                let mut pulled = PulledAudio::default();

                while !a_stop.load(Ordering::Relaxed) {
                    let elapsed_ns = start_epoch.elapsed().as_nanos() as i128;
                    let target_samples = ((elapsed_ns * (sample_rate as i128)) / 1_000_000_000) as i64;

                    if total_samples + chunk_frames > target_samples {
                        let remaining_frames = (total_samples + chunk_frames) - target_samples;
                        let sleep_us = ((remaining_frames * 1_000_000) / sample_rate).clamp(500, 10_000) as u64;
                        sleeper.sleep(Duration::from_micros(sleep_us));
                        continue;
                    }

                    // Drain and encode all elapsed 10ms chunks (e.g. after an Alt-Tab stall) so
                    // audio sample timestamps stay permanently aligned with video wall-clock PTS.
                    let mut chunks_this_wake = 0u32;
                    while total_samples + chunk_frames <= target_samples && chunks_this_wake < 50 {
                        // Always drain the sources (keeps meters live and rings short), but
                        // encode nothing while recording is paused for lack of a game.
                        a_mixer.pull_chunks_into(&mut pulled);
                        let raw_pts = (total_samples * HNS_PER_SEC) / sample_rate;
                        total_samples += chunk_frames;
                        chunks_this_wake += 1;
                        if a_idle.load(Ordering::Acquire) {
                            continue;
                        }
                        let pts_100ns = raw_pts - a_idle_offset.load(Ordering::Acquire);

                        // Track 0 is the master mix; per-source tracks only with 2+ connected sources.
                        let per_source = if pulled.tracks.len() > 1 { pulled.tracks.len() } else { 0 };
                        // Drop per-source encoders for disconnected/disabled devices so they
                        // consume zero encoder resources and start fresh if plugged back in.
                        if encoders.len() > 1 {
                            encoders.retain(|(eid, _, _)| {
                                eid == MASTER_TRACK_ID
                                    || (per_source > 0
                                        && pulled.tracks.iter().any(|t| t.id == *eid))
                            });
                        }
                        for k in 0..=per_source {
                            let (id, name, pcm) = if k == 0 {
                                (MASTER_TRACK_ID, MASTER_TRACK_NAME, pulled.master_i16.as_slice())
                            } else {
                                let t = &pulled.tracks[k - 1];
                                (t.id.as_str(), t.name.as_str(), t.pcm_i16.as_slice())
                            };

                            let enc_pos = if let Some(pos) =
                                encoders.iter().position(|(eid, _, _)| eid == id)
                            {
                                pos
                            } else if let Ok((new_enc, info)) = new_aac_track(id, name) {
                                let track_index = a_rb.ensure_audio_track(info);
                                encoders.push((id.to_string(), track_index, new_enc));
                                encoders.len() - 1
                            } else {
                                continue;
                            };

                            let (_, track_index, encoder) = &mut encoders[enc_pos];
                            if let Ok(packets) = encoder.encode_pcm_i16(pcm, pts_100ns) {
                                for mut pkt in packets {
                                    pkt.track_index = *track_index;
                                    a_rb.push_audio(pkt);
                                }
                            }
                        }
                    }
                }
            })
            .map_err(|e| KloppingError::Audio(format!("Failed spawning audio thread: {e}")))?;

        *self.workers.lock() = Some(RunningWorkers {
            stop,
            video_thread: Some(video_thread),
            audio_thread: Some(audio_thread),
        });

        Ok(self.status())
    }

    pub fn stop(&self) {
        let existing = self.workers.lock().take();
        drop(existing);
        {
            let mut st = self.status.lock();
            st.running = false;
            st.measured_fps = 0.0;
            st.overloaded = false;
            st.idle = false;
        }
        *self.active_app.lock() = None;
    }

    /// Snapshot the GOP-aligned replay buffer and remux it straight to disk (no re-encode).
    /// Depending on `clear_buffer_after_save`, the buffer is emptied afterwards so the next
    /// clip never repeats footage, or kept so back-to-back saves may overlap.
    pub fn save_clip(&self, config: &KloppingConfig) -> Result<ClipMetadata> {
        let telemetry = self.replay_buffer.telemetry();
        if telemetry.video_packets == 0 {
            return Err(KloppingError::Encoder(
                "Replay buffer has no video frames yet — arm Instant Replay for a couple seconds first."
                    .into(),
            ));
        }

        config.ensure_output_dir()?;
        // Clips are written once (to `<name>.part`, then renamed), so the clip size plus a
        // reserve is enough.
        let needed = telemetry.memory_bytes as u64 + DISK_RESERVE_BYTES;
        if let Some(free) = free_disk_bytes(&config.output_dir) {
            if free < needed {
                return Err(KloppingError::Encoder(format!(
                    "Not enough disk space to save the clip: about {} needed, {} free on the clips drive.",
                    format_bytes(needed),
                    format_bytes(free)
                )));
            }
        }

        let snapshot = if config.clear_buffer_after_save {
            self.replay_buffer
                .snapshot_and_reset(Some(config.replay_duration_secs))
        } else {
            self.replay_buffer.snapshot(Some(config.replay_duration_secs))
        }
        .ok_or_else(|| {
            KloppingError::Encoder("Replay buffer has no keyframe yet — try again in a second.".into())
        })?;

        let app_name = self.active_app.lock().clone();
        let rounded_secs = snapshot.duration_secs.round().max(1.0) as u32;
        let filename = generate_clip_filename(
            &config.quality_preset,
            config.fps,
            rounded_secs,
            config.container,
            app_name.as_deref(),
        );
        let full_path = unique_clip_path(&config.output_dir, &filename);
        let file_name = full_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or(filename);

        {
            // Writing (and the MP4 fast-start rewrite) is a burst of CPU and disk work.
            // Below-normal priority lets the game keep its frame times while it runs.
            let _priority = BelowNormalPriority::enter();
            write_replay_clip(&snapshot, &full_path, config.container)?;
        }

        let size_bytes = std::fs::metadata(&full_path).map(|m| m.len()).unwrap_or(0);
        self.overlay.show_clip_saved(format!("Saved {file_name}"));

        Ok(ClipMetadata {
            id: file_name.clone(),
            file_name,
            file_path: full_path.to_string_lossy().to_string(),
            size_bytes,
            created_at: chrono::Utc::now(),
            quality_label: config.quality_preset.short_label().to_string(),
            format: config.container.label().to_string(),
            duration_hint_secs: Some(rounded_secs),
            game_name: app_name.as_deref().and_then(sanitize_app_tag),
            title: None,
            favorite: false,
        })
    }
}
