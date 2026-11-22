use klopping_audio::mixer::{AudioMeterLevel, AudioMixer};
use klopping_audio::{MIX_CHANNELS, MIX_CHUNK_FRAMES, MIX_SAMPLE_RATE};
use klopping_capture::create_capture_source;
use klopping_capture::d3d::{D3DContext, GpuScalerNv12};
use klopping_core::clip::{generate_clip_filename, ClipMetadata};
use klopping_core::config::KloppingConfig;
use klopping_core::{KloppingError, Result};
use klopping_encoder::mf_encoder::{AacAudioEncoder, HardwareVideoEncoder};
use klopping_encoder::replay_buffer::{
    AudioTrackInfo, BufferTelemetry, ReplayBuffer, StreamHeaderInfo,
};
use klopping_encoder::{write_replay_clip, HNS_PER_SEC};
use klopping_overlay::HudOverlay;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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
    pub buffer: BufferTelemetry,
    pub last_error: Option<String>,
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
    workers: Mutex<Option<RunningWorkers>>,
}

impl KloppingPipeline {
    pub fn new(initial_config: &KloppingConfig) -> Self {
        let audio_mixer = Arc::new(AudioMixer::new());
        audio_mixer.sync_sources(&initial_config.audio_sources);

        let replay_buffer = Arc::new(ReplayBuffer::new(initial_config.replay_duration_secs));
        let overlay = Arc::new(HudOverlay::start(initial_config.overlay_enabled));

        let status = Arc::new(Mutex::new(PipelineStatus {
            running: false,
            backend_name: "Idle".into(),
            encoder_name: "Ready (Media Foundation NVENC)".into(),
            output_width: 2560,
            output_height: 1440,
            target_fps: initial_config.fps,
            measured_fps: 0.0,
            buffer: replay_buffer.telemetry(),
            last_error: None,
        }));

        Self {
            audio_mixer,
            replay_buffer,
            overlay,
            status,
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
        let mut source = create_capture_source(&d3d, &config.capture_target, config.hook_mode_enabled)?;
        let (src_w, src_h) = source.dimensions();
        let (out_w, out_h) = config.quality_preset.resolve_dimensions(src_w, src_h);
        let bitrate_kbps = config.custom_bitrate_kbps.unwrap_or_else(|| {
            config
                .quality_preset
                .recommended_bitrate_kbps(config.fps, src_w, src_h)
        });
        let bitrate_bps = bitrate_kbps * 1000;

        let scaler = GpuScalerNv12::new(&d3d, src_w, src_h, out_w, out_h, config.fps)?;
        let mut video_encoder = HardwareVideoEncoder::new(
            &d3d.device,
            &d3d.context,
            out_w,
            out_h,
            config.fps,
            bitrate_bps,
            config.codec,
        )?;
        let mut initial_audio_encoders: Vec<(String, usize, AacAudioEncoder)> = Vec::new();
        let mut initial_audio_tracks: Vec<AudioTrackInfo> = Vec::new();
        for src in config.audio_sources.iter().filter(|s| s.enabled) {
            let enc = AacAudioEncoder::new()?;
            let track_index = initial_audio_tracks.len();
            initial_audio_tracks.push(AudioTrackInfo {
                id: src.id.clone(),
                name: src.name.clone(),
                user_data: enc.user_data().to_vec(),
                sample_rate: MIX_SAMPLE_RATE,
                channels: MIX_CHANNELS as u32,
                avg_bytes_per_sec: enc.avg_bytes_per_sec(),
            });
            initial_audio_encoders.push((src.id.clone(), track_index, enc));
        }

        let backend_name = source.backend_name().to_string();
        let encoder_name = video_encoder.encoder_name().to_string();

        let header = StreamHeaderInfo {
            width: out_w,
            height: out_h,
            fps: config.fps,
            bitrate_bps,
            codec: config.codec,
            video_seq_header: video_encoder.seq_header().to_vec(),
            audio_tracks: initial_audio_tracks,
        };
        self.replay_buffer.configure(header, config.replay_duration_secs);

        {
            let mut st = self.status.lock();
            st.running = true;
            st.backend_name = backend_name.clone();
            st.encoder_name = encoder_name.clone();
            st.output_width = out_w;
            st.output_height = out_h;
            st.target_fps = config.fps;
            st.measured_fps = config.fps as f32;
            st.last_error = None;
        }

        let stop = Arc::new(AtomicBool::new(false));
        // Flush any pre-arm queued audio so audio and video start in exact lockstep.
        self.audio_mixer.flush_rings();
        let start_epoch = Instant::now();

        // Video capture + GPU scale/NV12 + Hardware encode thread
        let v_stop = stop.clone();
        let v_rb = self.replay_buffer.clone();
        let v_status = self.status.clone();
        let fps = config.fps.max(15);
        let d3d_clone = d3d.clone();

        let video_thread = std::thread::Builder::new()
            .name("klopping-video-pipeline".into())
            .spawn(move || {
                let frame_interval = Duration::from_secs_f64(1.0 / (fps as f64));
                let mut scaler = scaler;
                let mut next_tick = Instant::now();
                let mut frames_in_window = 0u32;
                let mut window_start = Instant::now();
                let mut last_texture = None;

                while !v_stop.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    if now < next_tick {
                        let rem = next_tick - now;
                        if rem > Duration::from_millis(2) {
                            std::thread::sleep(rem - Duration::from_millis(1));
                        } else {
                            std::hint::spin_loop();
                        }
                        continue;
                    }
                    next_tick += frame_interval;
                    if next_tick + frame_interval * 3 < now {
                        next_tick = now + frame_interval;
                    }

                    match source.next_frame(4) {
                        Ok(Some(frame)) => {
                            let (in_w, in_h, cur_out_w, cur_out_h) = scaler.dimensions();
                            if frame.width != in_w || frame.height != in_h {
                                if let Ok(new_scaler) = GpuScalerNv12::new(
                                    &d3d_clone,
                                    frame.width,
                                    frame.height,
                                    cur_out_w,
                                    cur_out_h,
                                    fps,
                                ) {
                                    scaler = new_scaler;
                                }
                            }
                            last_texture = Some(frame.texture);
                        }
                        Ok(None) => {}
                        Err(e) => {
                            tracing::warn!("Capture frame error: {e}");
                            v_status.lock().last_error = Some(e.to_string());
                            std::thread::sleep(Duration::from_millis(16));
                            continue;
                        }
                    }

                    if let Some(bgra_tex) = &last_texture {
                        let pts_100ns = (start_epoch.elapsed().as_nanos() / 100) as i64;
                        match scaler.convert(bgra_tex) {
                            Ok(nv12_tex) => {
                                match video_encoder.encode_nv12_frame(&nv12_tex, pts_100ns) {
                                    Ok(packets) => {
                                        let seq = video_encoder.seq_header();
                                        if !seq.is_empty() {
                                            v_rb.update_video_seq_header(seq);
                                        }
                                        for pkt in packets {
                                            v_rb.push_video(pkt);
                                        }
                                        frames_in_window += 1;
                                    }
                                    Err(e) => {
                                        tracing::warn!("Video encode error: {e}");
                                        v_status.lock().last_error = Some(e.to_string());
                                    }
                                }
                            }
                            Err(e) => {
                                tracing::warn!("GPU NV12 convert error: {e}");
                            }
                        }
                    }

                    let elapsed = window_start.elapsed().as_secs_f32();
                    if elapsed >= 1.0 {
                        v_status.lock().measured_fps = (frames_in_window as f32) / elapsed;
                        frames_in_window = 0;
                        window_start = Instant::now();
                    }
                }
            })
            .map_err(|e| KloppingError::Capture(format!("Failed spawning video thread: {e}")))?;

        // Multi-track audio capture + per-track AAC encode thread (10ms chunks = 480 frames @ 48kHz),
        // strictly wall-clock locked to `start_epoch` so Alt-Tab stalls never desync audio from video.
        // Each enabled audio source gets its own independent AAC encoder and output track so editing
        // software (DaVinci Resolve, Premiere, etc.) imports every enabled source on its own track.
        let a_stop = stop.clone();
        let a_rb = self.replay_buffer.clone();
        let a_mixer = self.audio_mixer.clone();

        let audio_thread = std::thread::Builder::new()
            .name("klopping-audio-pipeline".into())
            .spawn(move || {
                let mut encoders = initial_audio_encoders;
                let mut total_samples: i64 = 0;
                let chunk_frames = MIX_CHUNK_FRAMES as i64;
                let sample_rate = MIX_SAMPLE_RATE as i64;

                while !a_stop.load(Ordering::Relaxed) {
                    let elapsed_ns = start_epoch.elapsed().as_nanos() as i128;
                    let target_samples = ((elapsed_ns * (sample_rate as i128)) / 1_000_000_000) as i64;

                    if total_samples + chunk_frames > target_samples {
                        let remaining_frames = (total_samples + chunk_frames) - target_samples;
                        let sleep_us = ((remaining_frames * 1_000_000) / sample_rate).clamp(500, 10_000) as u64;
                        std::thread::sleep(Duration::from_micros(sleep_us));
                        continue;
                    }

                    // Drain and encode all elapsed 10ms chunks (e.g. after an Alt-Tab stall) so
                    // audio sample timestamps stay permanently aligned with video wall-clock PTS.
                    let mut chunks_this_wake = 0u32;
                    while total_samples + chunk_frames <= target_samples && chunks_this_wake < 50 {
                        let track_chunks = a_mixer.pull_track_chunks_i16();
                        let pts_100ns = (total_samples * HNS_PER_SEC) / sample_rate;
                        total_samples += chunk_frames;
                        chunks_this_wake += 1;

                        for chunk in track_chunks {
                            let enc_pos = if let Some(pos) =
                                encoders.iter().position(|(id, _, _)| id == &chunk.id)
                            {
                                pos
                            } else if let Ok(new_enc) = AacAudioEncoder::new() {
                                let track_index = a_rb.ensure_audio_track(AudioTrackInfo {
                                    id: chunk.id.clone(),
                                    name: chunk.name.clone(),
                                    user_data: new_enc.user_data().to_vec(),
                                    sample_rate: MIX_SAMPLE_RATE,
                                    channels: MIX_CHANNELS as u32,
                                    avg_bytes_per_sec: new_enc.avg_bytes_per_sec(),
                                });
                                encoders.push((chunk.id.clone(), track_index, new_enc));
                                encoders.len() - 1
                            } else {
                                continue;
                            };

                            let (_, track_index, encoder) = &mut encoders[enc_pos];
                            if let Ok(packets) = encoder.encode_pcm_i16(&chunk.pcm_i16, pts_100ns) {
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
        }
    }

    /// Snapshot the GOP-aligned replay buffer, reset it for non-overlapping future clips,
    /// and remux directly to disk in < 250ms.
    pub fn save_clip(&self, config: &KloppingConfig) -> Result<ClipMetadata> {
        let snapshot = self
            .replay_buffer
            .snapshot_and_reset(Some(config.replay_duration_secs))
            .ok_or_else(|| {
                KloppingError::Encoder(
                    "Replay buffer has no video frames yet — arm Instant Replay for a couple seconds first."
                        .into(),
                )
            })?;

        config.ensure_output_dir()?;
        let rounded_secs = snapshot.duration_secs.round().max(1.0) as u32;
        let filename = generate_clip_filename(
            &config.quality_preset,
            config.fps,
            rounded_secs,
            config.container,
        );
        let full_path = config.output_dir.join(&filename);

        write_replay_clip(&snapshot, &full_path, config.container)?;

        let size_bytes = std::fs::metadata(&full_path).map(|m| m.len()).unwrap_or(0);
        self.overlay.show_clip_saved(format!("Saved {filename}"));

        Ok(ClipMetadata {
            id: filename.clone(),
            file_name: filename,
            file_path: full_path.to_string_lossy().to_string(),
            size_bytes,
            created_at: chrono::Utc::now(),
            quality_label: config.quality_preset.short_label().to_string(),
            format: config.container.label().to_string(),
            duration_hint_secs: Some(rounded_secs),
        })
    }
}
