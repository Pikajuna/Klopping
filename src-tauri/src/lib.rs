mod app_icons;
mod pipeline;
mod system;
mod timer;
mod ui_sleep;
mod updates;

use klopping_audio::enumerator::{list_all_audio_sources, DiscoveredAudioSource};
use klopping_audio::monitor::{AudioDeviceMonitor, AudioMonitorEvent, AutoEnableReason};
use klopping_capture::enumerator::{list_monitors, list_windows, MonitorInfo, WindowInfo};
use klopping_core::clip::{
    enforce_storage_limit, scan_clips, unique_clip_path, validate_clip_path, ClipMetadata,
};
use klopping_core::config::{
    AudioSourceConfig, AudioSourceKind, KloppingConfig, VideoCodec, VideoContainer,
};
use klopping_core::library::{library_file_path, ClipLibrary};
use klopping_encoder::clip_reader::{AudioTrackMixSpec, ClipAudioAnalysis};
use parking_lot::{Mutex, RwLock};
use pipeline::{KloppingPipeline, PipelineStatus};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::SystemTime;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tracing_subscriber::EnvFilter;

const GB: u64 = 1024 * 1024 * 1024;
const VOLUME_SAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(400);
/// How often live audio levels are sent while the Audio tab shows them.
const METER_INTERVAL: std::time::Duration = std::time::Duration::from_millis(40);
/// How often the replay status is sent while the window is visible.
const STATUS_INTERVAL: std::time::Duration = std::time::Duration::from_millis(480);
/// How often to check whether the UI needs either of them.
const UI_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(240);

/// Real clip durations keyed by path, invalidated when the file's size or mtime changes.
type DurationCache = HashMap<PathBuf, (u64, SystemTime, f64)>;

pub struct AppState {
    config: RwLock<KloppingConfig>,
    pipeline: Arc<KloppingPipeline>,
    audio_monitor: Mutex<Option<AudioDeviceMonitor>>,
    hotkey_paused: AtomicBool,
    startup_warning: Mutex<Option<String>>,
    duration_cache: Mutex<DurationCache>,
    /// Serializes thumbnail and app icon generation: one decode at a time, and never two
    /// writers for the same file.
    thumbnail_lock: Mutex<()>,
    /// Serializes audio track inspection/extraction so two calls never race on the same cache files.
    audio_analysis_lock: Mutex<()>,
    updates: updates::UpdateState,
    library: Mutex<ClipLibrary>,
    /// The Audio tab is open, so live levels are worth sending to the UI.
    meters_wanted: AtomicBool,
    /// Bumped by every volume change; only the last one in a burst writes the config file.
    volume_save_generation: AtomicU64,
    /// Tray menu entry that starts/stops the replay buffer.
    tray_replay_item: Mutex<Option<MenuItem<tauri::Wry>>>,
}

/// Tell the UI and the tray menu about the pipeline's current state.
fn publish_status(app: &AppHandle, status: PipelineStatus) {
    if let Some(item) = app.state::<AppState>().tray_replay_item.lock().as_ref() {
        let _ = item.set_text(tray_replay_label(status.running));
    }
    let _ = app.emit("klopping://pipeline-status", status);
}

fn tray_replay_label(running: bool) -> &'static str {
    if running {
        "Stop Replay"
    } else {
        "Start Replay"
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioAutoEnabledPayload {
    pub source: AudioSourceConfig,
    pub audio_sources: Vec<AudioSourceConfig>,
    pub reason: AutoEnableReason,
}

/// Width of generated clip thumbnails.
const THUMBNAIL_WIDTH: u32 = 256;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderSupport {
    pub h264: bool,
    pub hevc: bool,
    pub av1: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSourcesPayload {
    pub monitors: Vec<MonitorInfo>,
    pub windows: Vec<WindowInfo>,
}

/// Resolve a UI-supplied clip path, refusing anything outside the clips folder or that is
/// not a video file. Every command that touches a clip on disk goes through this.
fn checked_clip_path(state: &AppState, file_path: &str) -> Result<PathBuf, String> {
    let dir = state.config.read().output_dir.clone();
    validate_clip_path(&dir, Path::new(file_path)).map_err(|e| e.to_string())
}

/// Let the webview load media only from the clips folder (not the whole disk).
fn allow_clip_folder_in_asset_scope(app: &AppHandle, dir: &Path) {
    if let Err(e) = app.asset_protocol_scope().allow_directory(dir, false) {
        tracing::warn!("Could not add clips folder to asset scope: {e}");
    }
}

fn thumbnail_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_cache_dir().ok().map(|d| d.join("thumbnails"))
}

fn app_icon_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_cache_dir().ok().map(|d| d.join("app-icons"))
}

fn audio_cache_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_cache_dir().ok().map(|d| d.join("audio-tracks"))
}

/// Stable FNV-1a cache key from clip path, byte size, and modification time.
fn clip_cache_key(clip: &Path) -> Option<String> {
    let meta = std::fs::metadata(clip).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let key = format!("{}|{}|{}", clip.to_string_lossy().to_lowercase(), meta.len(), mtime);
    for b in key.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(format!("{hash:016x}"))
}

/// Cache file for a clip's thumbnail. The name hashes the clip path, size and modification
/// time, so a re-written or trimmed clip never shows a stale picture.
fn thumbnail_path(app: &AppHandle, clip: &Path) -> Option<PathBuf> {
    let key = clip_cache_key(clip)?;
    Some(thumbnail_dir(app)?.join(format!("{key}.jpg")))
}

const AUDIO_CACHE_VERSION: &str = "v2";

fn cleanup_clip_audio_cache(app: &AppHandle, key: &str) {
    let Some(dir) = audio_cache_dir(app) else {
        return;
    };
    for prefix in [key.to_string(), format!("{AUDIO_CACHE_VERSION}_{key}")] {
        let _ = std::fs::remove_file(dir.join(format!("{prefix}.json")));
        for i in 0..16 {
            let p = dir.join(format!("{prefix}_t{i}.m4a"));
            if p.exists() {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

/// Return the clip's cached thumbnail, generating it first if needed (blocking).
fn ensure_thumbnail(app: &AppHandle, clip: &Path) -> Option<PathBuf> {
    let out = thumbnail_path(app, clip)?;
    if out.exists() {
        return Some(out);
    }
    let state = app.state::<AppState>();
    let _guard = state.thumbnail_lock.lock();
    if out.exists() {
        return Some(out);
    }
    match klopping_encoder::thumbnail::generate_thumbnail(clip, &out, THUMBNAIL_WIDTH) {
        Ok(()) => Some(out),
        Err(e) => {
            tracing::warn!("Thumbnail for {} failed: {e}", clip.display());
            None
        }
    }
}

#[tauri::command]
fn get_config(state: State<'_, AppState>) -> KloppingConfig {
    state.config.read().clone()
}

#[tauri::command]
fn take_startup_warning(state: State<'_, AppState>) -> Option<String> {
    state.startup_warning.lock().take()
}

#[tauri::command]
async fn update_config(
    app: AppHandle,
    state: State<'_, AppState>,
    mut new_config: KloppingConfig,
) -> Result<KloppingConfig, String> {
    new_config.normalize();
    let prev = state.config.read().clone();

    let hotkey_changed = prev.clip_hotkey != new_config.clip_hotkey;
    let was_paused = state.hotkey_paused.swap(false, Ordering::SeqCst);

    if hotkey_changed || was_paused {
        if let Err(err) = register_clip_hotkey(&app, &new_config.clip_hotkey) {
            // Roll back to the previous working hotkey so the user is never left without one.
            let _ = register_clip_hotkey(&app, &prev.clip_hotkey);
            return Err(err);
        }
    }

    if prev.launch_on_startup != new_config.launch_on_startup {
        system::set_launch_on_startup(new_config.launch_on_startup)?;
    }

    let video_restart_needed = state.pipeline.is_running()
        && (prev.capture_target != new_config.capture_target
            || prev.quality_preset != new_config.quality_preset
            || prev.fps != new_config.fps
            || prev.codec != new_config.codec
            || prev.clip_quality != new_config.clip_quality
            || prev.custom_bitrate_kbps != new_config.custom_bitrate_kbps
            || prev.keyframe_interval_secs != new_config.keyframe_interval_secs
            || prev.buffer_storage != new_config.buffer_storage);

    state.pipeline.set_overlay_enabled(new_config.overlay_enabled);
    state
        .pipeline
        .update_replay_duration(new_config.replay_duration_secs);
    state.pipeline.sync_audio_sources(&new_config);
    if prev.auto_enable_audio_outputs != new_config.auto_enable_audio_outputs {
        if let Some(monitor) = state.audio_monitor.lock().as_ref() {
            monitor.set_auto_enable_outputs(new_config.auto_enable_audio_outputs);
        }
    }

    new_config.save().map_err(|e| e.to_string())?;
    *state.config.write() = new_config.clone();

    if prev.output_dir != new_config.output_dir {
        let _ = new_config.ensure_output_dir();
        allow_clip_folder_in_asset_scope(&app, &new_config.output_dir);
    }
    if new_config.max_storage_gb > 0
        && (prev.max_storage_gb != new_config.max_storage_gb
            || prev.output_dir != new_config.output_dir)
    {
        run_storage_cleanup(&app, &new_config, None);
    }

    if video_restart_needed {
        let pl = state.pipeline.clone();
        let cfg_clone = new_config.clone();
        match tauri::async_runtime::spawn_blocking(move || pl.start(&cfg_clone)).await {
            Ok(Ok(status)) => {
                publish_status(&app, status);
            }
            Ok(Err(e)) => {
                let _ = app.emit("klopping://error", format!("Replay restart failed: {e}"));
                publish_status(&app, state.pipeline.status());
            }
            Err(e) => {
                let _ = app.emit("klopping://error", format!("Replay restart failed: {e}"));
            }
        }
    }

    Ok(new_config)
}

#[tauri::command]
fn set_hotkey_capture_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    capturing: bool,
) -> Result<(), String> {
    if capturing {
        state.hotkey_paused.store(true, Ordering::SeqCst);
        let _ = app.global_shortcut().unregister_all();
        Ok(())
    } else {
        state.hotkey_paused.store(false, Ordering::SeqCst);
        let current = state.config.read().clip_hotkey.clone();
        register_clip_hotkey(&app, &current)
    }
}

#[tauri::command(async)]
fn list_capture_sources() -> Result<CaptureSourcesPayload, String> {
    let monitors = list_monitors().map_err(|e| e.to_string())?;
    let windows = list_windows().map_err(|e| e.to_string())?;
    Ok(CaptureSourcesPayload { monitors, windows })
}

#[tauri::command(async)]
fn list_audio_sources(state: State<'_, AppState>) -> Result<Vec<DiscoveredAudioSource>, String> {
    // Manual Scan also wakes any offline/reconnecting capture workers immediately.
    state.pipeline.audio_mixer().reconnect_offline_devices();
    if let Some(monitor) = state.audio_monitor.lock().as_ref() {
        monitor.trigger_rescan();
    }
    list_all_audio_sources().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_audio_source_gain(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    volume: f32,
) -> Result<(), String> {
    let clamped = volume.clamp(0.0, 2.0);
    state.pipeline.audio_mixer().set_gain(&id, clamped);
    let mut cfg = state.config.write();
    if let Some(src) = cfg.audio_sources.iter_mut().find(|s| s.id == id) {
        src.volume = clamped;
    }
    drop(cfg);

    // Dragging a slider sends dozens of changes; write the file once it settles.
    let generation = state.volume_save_generation.fetch_add(1, Ordering::SeqCst) + 1;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(VOLUME_SAVE_DELAY).await;
        let state = app.state::<AppState>();
        if state.volume_save_generation.load(Ordering::SeqCst) == generation {
            let _ = state.config.read().save();
        }
    });
    Ok(())
}

#[tauri::command]
fn set_audio_source_muted(
    state: State<'_, AppState>,
    id: String,
    muted: bool,
) -> Result<(), String> {
    state.pipeline.audio_mixer().set_muted(&id, muted);
    let mut cfg = state.config.write();
    if let Some(src) = cfg.audio_sources.iter_mut().find(|s| s.id == id) {
        src.muted = muted;
    }
    let _ = cfg.save();
    Ok(())
}

#[tauri::command(async)]
fn set_audio_source_enabled(
    state: State<'_, AppState>,
    source: AudioSourceConfig,
) -> Result<Vec<AudioSourceConfig>, String> {
    let source_id = source.id.clone();
    let enabled = source.enabled;
    let mut cfg = state.config.write();
    if let Some(existing) = cfg.audio_sources.iter_mut().find(|s| s.id == source.id) {
        existing.enabled = source.enabled;
        existing.volume = source.clamped_volume();
        existing.muted = source.muted;
        existing.name = source.name;
    } else {
        cfg.audio_sources.push(source);
    }
    state.pipeline.sync_audio_sources(&cfg);
    if !enabled {
        if let Some(monitor) = state.audio_monitor.lock().as_ref() {
            monitor.reset_activity_timer(&source_id);
        }
    }
    let _ = cfg.save();
    Ok(cfg.audio_sources.clone())
}

#[tauri::command]
async fn start_replay_buffer(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<PipelineStatus, String> {
    let cfg = state.config.read().clone();
    let pl = state.pipeline.clone();
    let status = tauri::async_runtime::spawn_blocking(move || pl.start(&cfg))
        .await
        .map_err(|e| format!("Replay start task failed: {e}"))?
        .map_err(|e| e.to_string())?;
    publish_status(&app, status.clone());
    Ok(status)
}

#[tauri::command(async)]
fn stop_replay_buffer(app: AppHandle, state: State<'_, AppState>) -> PipelineStatus {
    state.pipeline.stop();
    let status = state.pipeline.status();
    publish_status(&app, status.clone());
    status
}

#[tauri::command]
fn get_pipeline_status(state: State<'_, AppState>) -> PipelineStatus {
    state.pipeline.status()
}

/// Estimated replay-buffer RAM for a (possibly unsaved) config, using the primary display
/// size for the "Native" preset.
#[tauri::command(async)]
fn estimate_buffer_memory(config: KloppingConfig) -> u64 {
    let (w, h) = list_monitors()
        .ok()
        .and_then(|m| {
            m.iter()
                .find(|x| x.is_primary)
                .or_else(|| m.first())
                .map(|x| (x.width, x.height))
        })
        .unwrap_or((1920, 1080));
    let mut cfg = config;
    cfg.normalize();
    pipeline::estimate_buffer_memory(&cfg, w, h)
}

/// Which video codecs have a hardware encoder on this PC.
#[tauri::command]
async fn get_encoder_support() -> EncoderSupport {
    tauri::async_runtime::spawn_blocking(|| EncoderSupport {
        h264: klopping_encoder::mf_encoder::hardware_encoder_available(VideoCodec::H264),
        hevc: klopping_encoder::mf_encoder::hardware_encoder_available(VideoCodec::Hevc),
        av1: klopping_encoder::mf_encoder::hardware_encoder_available(VideoCodec::Av1),
    })
    .await
    .unwrap_or(EncoderSupport {
        h264: false,
        hevc: false,
        av1: false,
    })
}

/// Path of a JPEG thumbnail for the clip (generated on first request), or `None` when this
/// PC cannot decode the clip's codec.
#[tauri::command]
async fn get_clip_thumbnail(app: AppHandle, file_path: String) -> Result<Option<String>, String> {
    let clip = checked_clip_path(&app.state::<AppState>(), &file_path)?;
    let thumb = tauri::async_runtime::spawn_blocking(move || ensure_thumbnail(&app, &clip))
        .await
        .map_err(|e| format!("Thumbnail task failed: {e}"))?;
    Ok(thumb.map(|p| p.to_string_lossy().to_string()))
}

fn ensure_app_icons(app: &AppHandle, games: &[String]) -> HashMap<String, PathBuf> {
    let Some(dir) = app_icon_dir(app) else {
        return HashMap::new();
    };
    let state = app.state::<AppState>();
    let _guard = state.thumbnail_lock.lock();
    app_icons::icons_for(&dir, games)
}

/// Paths of PNG icons for the given games (`gameName` of clips). Games without one are left out.
#[tauri::command]
async fn get_app_icons(
    app: AppHandle,
    games: Vec<String>,
) -> Result<HashMap<String, PathBuf>, String> {
    tauri::async_runtime::spawn_blocking(move || ensure_app_icons(&app, &games))
        .await
        .map_err(|e| format!("App icon task failed: {e}"))
}

fn run_storage_cleanup(app: &AppHandle, cfg: &KloppingConfig, keep: Option<&Path>) {
    if cfg.max_storage_gb == 0 {
        return;
    }
    let favorites = app.state::<AppState>().library.lock().favorites.clone();
    let deleted =
        enforce_storage_limit(&cfg.output_dir, cfg.max_storage_gb as u64 * GB, keep, &favorites);
    if !deleted.is_empty() {
        tracing::info!("Storage limit: deleted {} old clip(s)", deleted.len());
        let names: Vec<String> = deleted
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .collect();
        let _ = app.emit("klopping://clips-cleaned", names);
    }
}

/// Shared clip-save path for the UI button, the global hotkey and the tray menu.
async fn perform_save(app: &AppHandle) -> Result<ClipMetadata, String> {
    let state = app.state::<AppState>();
    let cfg = state.config.read().clone();
    let pipeline = state.pipeline.clone();
    let save_cfg = cfg.clone();
    let result = tauri::async_runtime::spawn_blocking(move || pipeline.save_clip(&save_cfg))
        .await
        .map_err(|e| format!("Clip save task failed: {e}"))
        .and_then(|r| r.map_err(|e| e.to_string()));

    match &result {
        Ok(clip) => {
            if cfg.play_save_sound {
                system::play_save_sound();
            }
            let _ = app.emit("klopping://clip-saved", clip.clone());
            run_storage_cleanup(app, &cfg, Some(Path::new(&clip.file_path)));
            // Make the library thumbnail now, off the hot path, so it is ready when opened.
            let h = app.clone();
            let clip_path = PathBuf::from(&clip.file_path);
            let game = clip.game_name.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let _priority = pipeline::BelowNormalPriority::enter();
                ensure_thumbnail(&h, &clip_path);
                // The game is known to be installed now; it may be gone by the next launch.
                ensure_app_icons(&h, game.as_slice());
            });
        }
        Err(e) => {
            let _ = app.emit("klopping://error", e.clone());
        }
    }
    publish_status(&app, state.pipeline.status());
    result
}

#[tauri::command]
async fn save_clip(app: AppHandle) -> Result<ClipMetadata, String> {
    perform_save(&app).await
}

fn clip_duration_cached(state: &AppState, path: &Path) -> Option<f64> {
    let meta = std::fs::metadata(path).ok()?;
    let (len, modified) = (meta.len(), meta.modified().ok()?);
    if let Some((l, m, d)) = state.duration_cache.lock().get(path) {
        if *l == len && *m == modified {
            return Some(*d);
        }
    }
    let secs = klopping_encoder::clip_reader::probe_duration_secs(path).ok()?;
    state
        .duration_cache
        .lock()
        .insert(path.to_path_buf(), (len, modified, secs));
    Some(secs)
}

/// List clips quickly. Durations not measured yet come from the file name (or are missing);
/// the UI follows up with `probe_clip_durations`.
#[tauri::command]
async fn list_clips(app: AppHandle) -> Result<Vec<ClipMetadata>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let dir = state.config.read().output_dir.clone();
        let mut clips = scan_clips(&dir).map_err(|e| e.to_string())?;
        {
            let durations = state.duration_cache.lock();
            for clip in &mut clips {
                if let Some((len, _, secs)) = durations.get(Path::new(&clip.file_path)) {
                    if *len == clip.size_bytes {
                        clip.duration_hint_secs = Some(secs.round().max(1.0) as u32);
                    }
                }
            }
        }
        let library = state.library.lock();
        for clip in &mut clips {
            library.apply(clip);
        }
        Ok(clips)
    })
    .await
    .map_err(|e| format!("Clip scan failed: {e}"))?
}

/// Real durations (seconds) by clip id. Opens every clip not measured yet, so it can take a
/// while on a large folder.
#[tauri::command]
async fn probe_clip_durations(app: AppHandle) -> Result<HashMap<String, u32>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let dir = state.config.read().output_dir.clone();
        let clips = scan_clips(&dir).map_err(|e| e.to_string())?;
        Ok(clips
            .into_iter()
            .filter_map(|c| {
                let secs = clip_duration_cached(&state, Path::new(&c.file_path))?;
                Some((c.id, secs.round().max(1.0) as u32))
            })
            .collect())
    })
    .await
    .map_err(|e| format!("Clip scan failed: {e}"))?
}

fn clip_file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[tauri::command(async)]
fn set_clip_favorite(
    state: State<'_, AppState>,
    file_path: String,
    favorite: bool,
) -> Result<(), String> {
    let path = checked_clip_path(&state, &file_path)?;
    let mut library = state.library.lock();
    library.set_favorite(&clip_file_name(&path), favorite);
    library.save(&library_file_path()).map_err(|e| e.to_string())
}

/// Give a clip a display title (blank removes it). The file itself keeps its name.
#[tauri::command(async)]
fn set_clip_title(
    state: State<'_, AppState>,
    file_path: String,
    title: String,
) -> Result<Option<String>, String> {
    let path = checked_clip_path(&state, &file_path)?;
    let mut library = state.library.lock();
    let stored = library.set_title(&clip_file_name(&path), &title);
    library.save(&library_file_path()).map_err(|e| e.to_string())?;
    Ok(stored)
}

/// The Audio tab turns live level updates on while it is open.
#[tauri::command]
fn set_meters_active(state: State<'_, AppState>, active: bool) {
    state.meters_wanted.store(active, Ordering::Relaxed);
}

/// Whether another handle (e.g. the player) still blocks deleting this file.
fn file_is_locked(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE_ACCESS: u32 = 0x0001_0000;
    const SHARE_ALL: u32 = 0x7;
    std::fs::OpenOptions::new()
        .access_mode(DELETE_ACCESS)
        .share_mode(SHARE_ALL)
        .open(path)
        .is_err_and(|e| e.raw_os_error() == Some(32))
}

/// Move a clip to the Recycle Bin and drop its cached thumbnail and audio previews.
#[tauri::command]
async fn delete_clip(app: AppHandle, file_path: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let path = checked_clip_path(&state, &file_path)?;
    let thumb = thumbnail_path(&app, &path);
    let audio_key = clip_cache_key(&path);

    tauri::async_runtime::spawn_blocking(move || {
        // WebView2 may release the <video>/<audio> file handle a few milliseconds after unmount.
        let mut result = system::move_to_recycle_bin(&path);
        for _ in 0..7 {
            if result.is_ok() || !file_is_locked(&path) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(80));
            result = system::move_to_recycle_bin(&path);
        }
        result.map_err(|e| format!("Failed deleting clip: {e}"))?;
        if let Some(thumb) = thumb {
            let _ = std::fs::remove_file(thumb);
        }
        if let Some(key) = audio_key {
            cleanup_clip_audio_cache(&app, &key);
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("Delete clip task failed: {e}"))?
}

/// Inspect all audio tracks in a saved clip: extract waveform peaks and cached single-track
/// `.m4a` preview streams so the UI can visualize and mix/solo/mute tracks in sync with video.
#[tauri::command]
async fn analyze_clip_audio(
    app: AppHandle,
    file_path: String,
) -> Result<ClipAudioAnalysis, String> {
    let state = app.state::<AppState>();
    let clip = checked_clip_path(&state, &file_path)?;
    let cache_dir = audio_cache_dir(&app)
        .ok_or_else(|| "Could not resolve audio cache directory.".to_string())?;
    let key = clip_cache_key(&clip)
        .map(|k| format!("{AUDIO_CACHE_VERSION}_{k}"))
        .ok_or_else(|| "Could not read clip metadata for audio analysis.".to_string())?;

    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _guard = state.audio_analysis_lock.lock();
        let meta_path = cache_dir.join(format!("{key}.json"));
        if let Ok(raw) = std::fs::read_to_string(&meta_path) {
            if let Ok(cached) = serde_json::from_str::<ClipAudioAnalysis>(&raw) {
                let all_present = cached.tracks.iter().all(|t| {
                    t.preview_path
                        .as_ref()
                        .map(|p| Path::new(p).exists())
                        .unwrap_or(true)
                });
                if all_present {
                    return Ok(cached);
                }
            }
        }
        let analysis =
            klopping_encoder::clip_reader::analyze_clip_audio(&clip, &cache_dir, &key, 280)
                .map_err(|e| e.to_string())?;
        if let Ok(json) = serde_json::to_string(&analysis) {
            let tmp = cache_dir.join(format!("{key}.json.part"));
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &meta_path);
            }
        }
        Ok(analysis)
    })
    .await
    .map_err(|e| format!("Audio analysis task failed: {e}"))?
}

#[tauri::command]
fn open_output_folder(state: State<'_, AppState>) -> Result<(), String> {
    let cfg = state.config.read();
    cfg.ensure_output_dir().map_err(|e| e.to_string())?;
    let _ = std::process::Command::new("explorer")
        .arg(&cfg.output_dir)
        .spawn();
    Ok(())
}

#[tauri::command]
fn reveal_clip_in_explorer(state: State<'_, AppState>, file_path: String) -> Result<(), String> {
    let path = checked_clip_path(&state, &file_path)?;
    let _ = std::process::Command::new("explorer")
        .arg("/select,")
        .arg(&path)
        .spawn();
    Ok(())
}

#[tauri::command]
fn open_clip_external(state: State<'_, AppState>, file_path: String) -> Result<(), String> {
    // Validation guarantees this is a video in the clips folder, never an executable.
    let path = checked_clip_path(&state, &file_path)?;
    std::process::Command::new("explorer")
        .arg(&path)
        .spawn()
        .map_err(|e| format!("Failed opening clip in default player: {e}"))?;
    Ok(())
}

#[tauri::command(async)]
fn prepare_clip_for_playback(state: State<'_, AppState>, file_path: String) -> Result<bool, String> {
    let path = checked_clip_path(&state, &file_path)?;
    let is_isobmff = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("mp4") || e.eq_ignore_ascii_case("mov"))
        .unwrap_or(false);
    if !is_isobmff {
        return Ok(false);
    }
    klopping_encoder::mp4_writer::repair_mf_gap_if_needed(&path).map_err(|e| e.to_string())
}

/// Keyframe-aligned trim of a saved clip into a new file next to it.
/// Video is always copied losslessly; when `audio_mix` is provided, Track 0 (`Master`) is
/// rebuilt with the requested solo/mute/volume mix while Tracks 1..N stay intact.
#[tauri::command]
async fn trim_clip(
    app: AppHandle,
    file_path: String,
    start_secs: f64,
    end_secs: f64,
    audio_mix: Option<Vec<AudioTrackMixSpec>>,
) -> Result<ClipMetadata, String> {
    let state = app.state::<AppState>();
    let input = checked_clip_path(&state, &file_path)?;
    let dir = state.config.read().output_dir.clone();

    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_else(|| "mp4".into());
    let container = match ext.as_str() {
        "mkv" => VideoContainer::Mkv,
        "mov" => VideoContainer::Mov,
        _ => VideoContainer::Mp4,
    };
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "Klopping_clip".into());
    let source_name = clip_file_name(&input);
    let approx = (end_secs - start_secs).round().max(1.0) as u32;
    let tag = if audio_mix.is_some() { "mix" } else { "trim" };
    let output = unique_clip_path(&dir, &format!("{stem}_{tag}_{approx}s.{ext}"));

    let out_clone = output.clone();
    let written_secs = tauri::async_runtime::spawn_blocking(move || {
        klopping_encoder::clip_reader::trim_clip_with_mix(
            &input,
            &out_clone,
            start_secs,
            end_secs,
            container,
            audio_mix.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("Trim task failed: {e}"))?
    .map_err(|e| e.to_string())?;

    finish_derived_clip(&app, &source_name, &output, written_secs)
}

/// Look up a clip file just made from `source_name`, give it the same title, and apply the
/// storage limit.
fn finish_derived_clip(
    app: &AppHandle,
    source_name: &str,
    output: &Path,
    written_secs: f64,
) -> Result<ClipMetadata, String> {
    let state = app.state::<AppState>();
    let cfg = state.config.read().clone();
    let mut clip = scan_clips(&cfg.output_dir)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|c| Path::new(&c.file_path) == output)
        .ok_or_else(|| "The new clip was written but could not be found.".to_string())?;
    clip.duration_hint_secs = Some(written_secs.round().max(1.0) as u32);
    {
        let mut library = state.library.lock();
        if let Some(title) = library.titles.get(source_name).cloned() {
            library.set_title(&clip.file_name, &title);
            let _ = library.save(&library_file_path());
        }
        library.apply(&mut clip);
    }
    run_storage_cleanup(app, &cfg, Some(output));
    Ok(clip)
}

/// Re-encode part of a clip into a new MP4 of at most `max_mb`, for upload limits.
#[tauri::command]
async fn export_clip_for_sharing(
    app: AppHandle,
    file_path: String,
    start_secs: f64,
    end_secs: f64,
    max_mb: u32,
) -> Result<ClipMetadata, String> {
    let state = app.state::<AppState>();
    let input = checked_clip_path(&state, &file_path)?;
    let dir = state.config.read().output_dir.clone();
    let source_name = clip_file_name(&input);
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "Klopping_clip".into());
    let max_mb = max_mb.clamp(1, 2000);
    let output = unique_clip_path(&dir, &format!("{stem}_share-{max_mb}MB.mp4"));

    let out_clone = output.clone();
    let progress_app = app.clone();
    let written_secs = tauri::async_runtime::spawn_blocking(move || {
        let _priority = pipeline::BelowNormalPriority::enter();
        klopping_encoder::share_export::export_for_sharing(
            &input,
            &out_clone,
            start_secs,
            end_secs,
            max_mb as u64 * 1024 * 1024,
            &mut |fraction| {
                let _ = progress_app.emit("klopping://export-progress", fraction);
            },
        )
    })
    .await
    .map_err(|e| format!("Export task failed: {e}"))?
    .map_err(|e| e.to_string())?;

    finish_derived_clip(&app, &source_name, &output, written_secs)
}

fn register_clip_hotkey(app: &AppHandle, hotkey: &str) -> Result<(), String> {
    let trimmed = hotkey.trim();
    if trimmed.is_empty() {
        return Err("Hotkey cannot be empty.".into());
    }
    // Parse and validate BEFORE unregistering the existing shortcut.
    let parsed: Shortcut = trimmed
        .parse()
        .map_err(|e| format!("Unsupported hotkey '{trimmed}': {e}"))?;

    let _ = app.global_shortcut().unregister_all();
    let app_handle = app.clone();
    let hotkey_label = trimmed.to_string();
    app.global_shortcut()
        .on_shortcut(parsed, move |_app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                tracing::info!("Global clip hotkey '{}' pressed", hotkey_label);
                let h = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = perform_save(&h).await;
                });
            }
        })
        .map_err(|e| {
            format!(
                "Could not register '{trimmed}' (it may be reserved by Windows or another app): {e}"
            )
        })?;
    tracing::info!("Registered global clip hotkey '{}'", trimmed);
    Ok(())
}

fn seed_default_audio_sources(cfg: &mut KloppingConfig) {
    if !cfg.audio_sources.is_empty() {
        return;
    }
    if let Ok(discovered) = list_all_audio_sources() {
        for d in discovered {
            if d.is_default {
                cfg.audio_sources.push(AudioSourceConfig {
                    id: d.id,
                    kind: d.kind,
                    name: d.name,
                    process_id: d.process_id,
                    enabled: true,
                    volume: 1.0,
                    muted: false,
                });
            }
        }
    }
}

static LAUNCH_REVEALED: AtomicBool = AtomicBool::new(false);

/// Show the window once at launch (unless started minimized to the tray).
fn reveal_on_launch(app: &AppHandle) {
    if system::launched_minimized() || LAUNCH_REVEALED.swap(true, Ordering::SeqCst) {
        return;
    }
    show_main_window(app);
}

/// Called by the UI after its first render.
#[tauri::command]
fn app_ready(app: AppHandle) {
    reveal_on_launch(&app);
}

fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        ui_sleep::set_awake(app, true);
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        let status = app.state::<AppState>().pipeline.status();
        publish_status(&app, status);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("klopping=info".parse().unwrap()))
        .try_init();

    let (mut initial_config, startup_warning) = KloppingConfig::load_with_report();
    if let Some(w) = &startup_warning {
        tracing::warn!("{w}");
    }
    seed_default_audio_sources(&mut initial_config);
    let _ = initial_config.ensure_output_dir();

    let pipeline = Arc::new(KloppingPipeline::new(&initial_config));
    let state = AppState {
        config: RwLock::new(initial_config.clone()),
        pipeline: pipeline.clone(),
        audio_monitor: Mutex::new(None),
        hotkey_paused: AtomicBool::new(false),
        startup_warning: Mutex::new(startup_warning),
        duration_cache: Mutex::new(HashMap::new()),
        thumbnail_lock: Mutex::new(()),
        audio_analysis_lock: Mutex::new(()),
        updates: updates::UpdateState::default(),
        library: Mutex::new(ClipLibrary::load(&library_file_path())),
        meters_wanted: AtomicBool::new(false),
        volume_save_generation: AtomicU64::new(0),
        tray_replay_item: Mutex::new(None),
    };

    tauri::Builder::default()
        // Must be registered first: a second launch (e.g. double-clicking the shortcut while
        // Klopping sits in the tray) focuses the running copy and exits, instead of starting a
        // second capture pipeline that fights over the clip hotkey.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(state)
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Resized(_) = event {
                if window.label() == "main" {
                    if window.is_minimized().unwrap_or(false) {
                        ui_sleep::set_awake(window.app_handle(), false);
                    } else if window.is_visible().unwrap_or(false) {
                        ui_sleep::set_awake(window.app_handle(), true);
                    }
                }
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                    let app = window.app_handle();
                    // Stops clip playback; otherwise its sound would keep going from the tray.
                    let _ = app.emit("klopping://window-hidden", ());
                    ui_sleep::set_awake(app, false);
                    let state = app.state::<AppState>();
                    if state.hotkey_paused.swap(false, Ordering::SeqCst) {
                        let current = state.config.read().clip_hotkey.clone();
                        let _ = register_clip_hotkey(app, &current);
                    }
                }
            }
        })
        .setup(move |app| {
            allow_clip_folder_in_asset_scope(app.handle(), &initial_config.output_dir);
            if let Some(dir) = thumbnail_dir(app.handle()) {
                let _ = std::fs::create_dir_all(&dir);
                allow_clip_folder_in_asset_scope(app.handle(), &dir);
            }
            if let Some(dir) = app_icon_dir(app.handle()) {
                let _ = std::fs::create_dir_all(&dir);
                allow_clip_folder_in_asset_scope(app.handle(), &dir);
            }
            if let Some(dir) = audio_cache_dir(app.handle()) {
                let _ = std::fs::create_dir_all(&dir);
                allow_clip_folder_in_asset_scope(app.handle(), &dir);
            }
            updates::init(app)?;

            // Keep the startup entry pointing at the current exe (it moves on updates).
            if initial_config.launch_on_startup {
                if let Err(e) = system::set_launch_on_startup(true) {
                    tracing::warn!("{e}");
                }
            }

            // The window starts hidden (tauri.conf.json). The UI calls `app_ready` after its
            // first render so the window appears fully drawn; this fallback shows it anyway if
            // the UI never reports in. Startup launches (`--minimized`) stay in the tray.
            if system::launched_minimized() {
                ui_sleep::set_awake(app.handle(), false);
            } else {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                    reveal_on_launch(&handle);
                });
            }

            // Register Clip Save global hotkey
            if let Err(err) = register_clip_hotkey(app.handle(), &initial_config.clip_hotkey) {
                tracing::warn!("Initial clip hotkey registration failed: {err}");
            }

            // Arm Instant Replay right away so the first moment worth clipping isn't missed.
            if initial_config.auto_start_buffer {
                let handle = app.handle().clone();
                let pl = pipeline.clone();
                let cfg = initial_config.clone();
                tauri::async_runtime::spawn(async move {
                    match tauri::async_runtime::spawn_blocking(move || pl.start(&cfg)).await {
                        Ok(Ok(status)) => {
                            publish_status(&handle, status);
                        }
                        Ok(Err(e)) => {
                            tracing::warn!("Auto-start of replay buffer failed: {e}");
                            let _ = handle.emit(
                                "klopping://error",
                                format!("Could not auto-start Instant Replay: {e}"),
                            );
                        }
                        Err(e) => tracing::warn!("Auto-start task failed: {e}"),
                    }
                });
            }

            // System Tray icon & menu
            let show_item = MenuItem::with_id(app, "show", "Open Klopping", true, None::<&str>)?;
            let clip_item = MenuItem::with_id(app, "clip", "Save Instant Clip", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit Klopping", true, None::<&str>)?;
            let replay_item = MenuItem::with_id(
                app,
                "toggle-replay",
                tray_replay_label(pipeline.is_running()),
                true,
                None::<&str>,
            )?;
            let menu = Menu::with_items(app, &[&show_item, &clip_item, &replay_item, &quit_item])?;
            *app.state::<AppState>().tray_replay_item.lock() = Some(replay_item);

            if let Some(icon) = app.default_window_icon().cloned() {
                let _ = TrayIconBuilder::new()
                    .icon(icon)
                    .tooltip("Klopping — Instant Replay")
                    .menu(&menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| match event.id.as_ref() {
                        "show" => {
                            show_main_window(app);
                        }
                        "clip" => {
                            let h = app.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = perform_save(&h).await;
                            });
                        }
                        "toggle-replay" => {
                            let h = app.clone();
                            tauri::async_runtime::spawn_blocking(move || {
                                let state = h.state::<AppState>();
                                if state.pipeline.is_running() {
                                    state.pipeline.stop();
                                } else {
                                    let cfg = state.config.read().clone();
                                    if let Err(e) = state.pipeline.start(&cfg) {
                                        let _ = h.emit("klopping://error", e.to_string());
                                    }
                                }
                                publish_status(&h, state.pipeline.status());
                            });
                        }
                        "quit" => {
                            // A volume change may still be waiting for its delayed save.
                            let _ = app.state::<AppState>().config.read().save();
                            app.state::<AppState>().audio_monitor.lock().take();
                            app.state::<AppState>().pipeline.stop();
                            app.exit(0);
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            show_main_window(tray.app_handle());
                        }
                    })
                    .build(app);
            }

            // Watch Windows audio endpoints for hot-plug, format changes, default switches, and
            // sustained output audio so capture workers stay healthy and active outputs auto-enable.
            {
                let mon_handle = app.handle().clone();
                let mon_pipeline = pipeline.clone();
                let monitor = AudioDeviceMonitor::start(
                    initial_config.auto_enable_audio_outputs,
                    move |event| match event {
                        AudioMonitorEvent::DeviceReconnect {
                            raw_device_id,
                            force,
                        } => {
                            mon_pipeline
                                .audio_mixer()
                                .notify_device_changed(&raw_device_id, force);
                        }
                        AudioMonitorEvent::DevicesChanged => {
                            mon_pipeline.audio_mixer().reconnect_offline_devices();
                            let h = mon_handle.clone();
                            tauri::async_runtime::spawn_blocking(move || {
                                if let Ok(sources) = list_all_audio_sources() {
                                    let _ = h.emit("klopping://audio-sources-changed", sources);
                                }
                            });
                        }
                        AudioMonitorEvent::AutoEnableOutput { id, name, reason } => {
                            let state = mon_handle.state::<AppState>();
                            let emitted = {
                                let mut cfg = state.config.write();
                                if !cfg.auto_enable_audio_outputs {
                                    None
                                } else if let Some(existing) =
                                    cfg.audio_sources.iter_mut().find(|s| s.id == id)
                                {
                                    existing.name = name.clone();
                                    if existing.enabled {
                                        mon_pipeline.audio_mixer().reconnect_offline_devices();
                                        None
                                    } else {
                                        existing.enabled = true;
                                        let src = existing.clone();
                                        mon_pipeline.sync_audio_sources(&cfg);
                                        let _ = cfg.save();
                                        Some(AudioAutoEnabledPayload {
                                            source: src,
                                            audio_sources: cfg.audio_sources.clone(),
                                            reason,
                                        })
                                    }
                                } else {
                                    let src = AudioSourceConfig {
                                        id: id.clone(),
                                        kind: AudioSourceKind::DeviceRender,
                                        name: name.clone(),
                                        process_id: None,
                                        enabled: true,
                                        volume: 1.0,
                                        muted: false,
                                    };
                                    cfg.audio_sources.push(src.clone());
                                    mon_pipeline.sync_audio_sources(&cfg);
                                    let _ = cfg.save();
                                    Some(AudioAutoEnabledPayload {
                                        source: src,
                                        audio_sources: cfg.audio_sources.clone(),
                                        reason,
                                    })
                                }
                            };
                            if let Some(payload) = emitted {
                                tracing::info!(
                                    "Auto-enabled audio output '{}' ({:?})",
                                    payload.source.name,
                                    payload.reason
                                );
                                let _ = mon_handle.emit("klopping://audio-auto-enabled", payload);
                            }
                        }
                    },
                );
                *app.state::<AppState>().audio_monitor.lock() = Some(monitor);
            }

            // Telemetry & 25Hz live audio VU meter broadcaster (paused while hidden in tray)
            let handle = app.handle().clone();
            let pl = pipeline.clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = UI_POLL_INTERVAL;
                let mut last_status = std::time::Instant::now();
                loop {
                    tokio::time::sleep(interval).await;
                    interval = UI_POLL_INTERVAL;
                    // Skip the UI updates while the window is hidden or minimized: a game is
                    // usually in front, and re-rendering the meters would only cost it CPU.
                    let window_visible = handle
                        .get_webview_window("main")
                        .map(|w| {
                            w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false)
                        })
                        .unwrap_or(false);
                    if !window_visible {
                        continue;
                    }
                    // Levels are only shown on the Audio tab.
                    if handle.state::<AppState>().meters_wanted.load(Ordering::Relaxed) {
                        if !pl.is_running() {
                            pl.audio_mixer().poll_meters_when_idle();
                        }
                        let _ = handle.emit("klopping://audio-meters", pl.meter_snapshot());
                        interval = METER_INTERVAL;
                    }
                    if last_status.elapsed() >= STATUS_INTERVAL {
                        last_status = std::time::Instant::now();
                        let status = pl.status();
                        let _ = handle.emit("klopping://pipeline-status", status);
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            app_ready,
            take_startup_warning,
            update_config,
            set_hotkey_capture_mode,
            list_capture_sources,
            list_audio_sources,
            set_audio_source_gain,
            set_audio_source_muted,
            set_audio_source_enabled,
            start_replay_buffer,
            stop_replay_buffer,
            get_pipeline_status,
            estimate_buffer_memory,
            save_clip,
            list_clips,
            probe_clip_durations,
            set_clip_favorite,
            set_clip_title,
            set_meters_active,
            delete_clip,
            open_output_folder,
            reveal_clip_in_explorer,
            open_clip_external,
            prepare_clip_for_playback,
            analyze_clip_audio,
            trim_clip,
            export_clip_for_sharing,
            get_encoder_support,
            get_clip_thumbnail,
            get_app_icons,
            updates::check_for_update,
            updates::install_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Klopping");
}
