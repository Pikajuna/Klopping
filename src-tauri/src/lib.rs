mod pipeline;
mod system;
mod timer;
mod updates;

use klopping_audio::enumerator::{list_all_audio_sources, DiscoveredAudioSource};
use klopping_capture::enumerator::{list_monitors, list_windows, MonitorInfo, WindowInfo};
use klopping_core::clip::{
    enforce_storage_limit, scan_clips, unique_clip_path, validate_clip_path, ClipMetadata,
};
use klopping_core::config::{AudioSourceConfig, KloppingConfig, VideoCodec, VideoContainer};
use parking_lot::{Mutex, RwLock};
use pipeline::{KloppingPipeline, PipelineStatus};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tracing_subscriber::EnvFilter;

const GB: u64 = 1024 * 1024 * 1024;

/// Real clip durations keyed by path, invalidated when the file's size or mtime changes.
type DurationCache = HashMap<PathBuf, (u64, SystemTime, f64)>;

pub struct AppState {
    config: RwLock<KloppingConfig>,
    pipeline: Arc<KloppingPipeline>,
    hotkey_paused: AtomicBool,
    startup_warning: Mutex<Option<String>>,
    duration_cache: Mutex<DurationCache>,
    /// Serializes thumbnail generation: one decode at a time, and never two writers for the
    /// same thumbnail file.
    thumbnail_lock: Mutex<()>,
    updates: updates::UpdateState,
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

/// Cache file for a clip's thumbnail. The name hashes the clip path, size and modification
/// time, so a re-written or trimmed clip never shows a stale picture.
fn thumbnail_path(app: &AppHandle, clip: &Path) -> Option<PathBuf> {
    let meta = std::fs::metadata(clip).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    // FNV-1a: stable across builds, unlike std's DefaultHasher.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let key = format!("{}|{}|{}", clip.to_string_lossy().to_lowercase(), meta.len(), mtime);
    for b in key.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(thumbnail_dir(app)?.join(format!("{hash:016x}.jpg")))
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
            || prev.custom_bitrate_kbps != new_config.custom_bitrate_kbps
            || prev.keyframe_interval_secs != new_config.keyframe_interval_secs
            || prev.buffer_storage != new_config.buffer_storage);

    state.pipeline.set_overlay_enabled(new_config.overlay_enabled);
    state
        .pipeline
        .update_replay_duration(new_config.replay_duration_secs);
    state.pipeline.sync_audio_sources(&new_config);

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
                let _ = app.emit("klopping://pipeline-status", status);
            }
            Ok(Err(e)) => {
                let _ = app.emit("klopping://error", format!("Replay restart failed: {e}"));
                let _ = app.emit("klopping://pipeline-status", state.pipeline.status());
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

#[tauri::command]
fn list_capture_sources() -> Result<CaptureSourcesPayload, String> {
    let monitors = list_monitors().map_err(|e| e.to_string())?;
    let windows = list_windows().map_err(|e| e.to_string())?;
    Ok(CaptureSourcesPayload { monitors, windows })
}

#[tauri::command]
fn list_audio_sources() -> Result<Vec<DiscoveredAudioSource>, String> {
    list_all_audio_sources().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_audio_source_gain(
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
    let _ = cfg.save();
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

#[tauri::command]
fn set_audio_source_enabled(
    state: State<'_, AppState>,
    source: AudioSourceConfig,
) -> Result<Vec<AudioSourceConfig>, String> {
    let mut cfg = state.config.write();
    if let Some(existing) = cfg.audio_sources.iter_mut().find(|s| s.id == source.id) {
        existing.enabled = source.enabled;
        existing.volume = source.clamped_volume();
        existing.muted = source.muted;
    } else {
        cfg.audio_sources.push(source);
    }
    state.pipeline.sync_audio_sources(&cfg);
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
    let _ = app.emit("klopping://pipeline-status", status.clone());
    Ok(status)
}

#[tauri::command]
fn stop_replay_buffer(app: AppHandle, state: State<'_, AppState>) -> PipelineStatus {
    state.pipeline.stop();
    let status = state.pipeline.status();
    let _ = app.emit("klopping://pipeline-status", status.clone());
    status
}

#[tauri::command]
fn get_pipeline_status(state: State<'_, AppState>) -> PipelineStatus {
    state.pipeline.status()
}

/// Estimated replay-buffer RAM for a (possibly unsaved) config, using the primary display
/// size for the "Native" preset.
#[tauri::command]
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

fn run_storage_cleanup(app: &AppHandle, cfg: &KloppingConfig, keep: Option<&Path>) {
    if cfg.max_storage_gb == 0 {
        return;
    }
    let deleted = enforce_storage_limit(&cfg.output_dir, cfg.max_storage_gb as u64 * GB, keep);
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
            tauri::async_runtime::spawn_blocking(move || {
                let _priority = pipeline::BelowNormalPriority::enter();
                ensure_thumbnail(&h, &clip_path);
            });
        }
        Err(e) => {
            let _ = app.emit("klopping://error", e.clone());
        }
    }
    let _ = app.emit("klopping://pipeline-status", state.pipeline.status());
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

#[tauri::command]
async fn list_clips(app: AppHandle) -> Result<Vec<ClipMetadata>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let dir = state.config.read().output_dir.clone();
        let mut clips = scan_clips(&dir).map_err(|e| e.to_string())?;
        for clip in &mut clips {
            if let Some(secs) = clip_duration_cached(&state, Path::new(&clip.file_path)) {
                clip.duration_hint_secs = Some(secs.round().max(1.0) as u32);
            }
        }
        Ok(clips)
    })
    .await
    .map_err(|e| format!("Clip scan failed: {e}"))?
}

#[tauri::command]
fn delete_clip(app: AppHandle, state: State<'_, AppState>, file_path: String) -> Result<(), String> {
    let path = checked_clip_path(&state, &file_path)?;
    let thumb = thumbnail_path(&app, &path);
    std::fs::remove_file(&path).map_err(|e| format!("Failed deleting clip: {e}"))?;
    if let Some(thumb) = thumb {
        let _ = std::fs::remove_file(thumb);
    }
    Ok(())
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

#[tauri::command]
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

/// Lossless keyframe-aligned trim of a saved clip into a new file next to it.
#[tauri::command]
async fn trim_clip(
    app: AppHandle,
    file_path: String,
    start_secs: f64,
    end_secs: f64,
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
    let approx = (end_secs - start_secs).round().max(1.0) as u32;
    let output = unique_clip_path(&dir, &format!("{stem}_trim_{approx}s.{ext}"));

    let out_clone = output.clone();
    tauri::async_runtime::spawn_blocking(move || {
        klopping_encoder::clip_reader::trim_clip(&input, &out_clone, start_secs, end_secs, container)
    })
    .await
    .map_err(|e| format!("Trim task failed: {e}"))?
    .map_err(|e| e.to_string())?;

    let clip = scan_clips(&dir)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|c| Path::new(&c.file_path) == output)
        .ok_or_else(|| "Trimmed clip was written but could not be found.".to_string())?;
    let cfg = state.config.read().clone();
    run_storage_cleanup(&app, &cfg, Some(&output));
    Ok(clip)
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
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        let status = app.state::<AppState>().pipeline.status();
        let _ = app.emit("klopping://pipeline-status", status);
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
        hotkey_paused: AtomicBool::new(false),
        startup_warning: Mutex::new(startup_warning),
        duration_cache: Mutex::new(HashMap::new()),
        thumbnail_lock: Mutex::new(()),
        updates: updates::UpdateState::default(),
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
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                    let app = window.app_handle();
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
            if !system::launched_minimized() {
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
                            let _ = handle.emit("klopping://pipeline-status", status);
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
            let menu = Menu::with_items(app, &[&show_item, &clip_item, &quit_item])?;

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
                        "quit" => {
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

            // Telemetry & 25Hz live audio VU meter broadcaster (paused while hidden in tray)
            let handle = app.handle().clone();
            let pl = pipeline.clone();
            tauri::async_runtime::spawn(async move {
                let mut tick = 0u64;
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                    tick += 1;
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
                    let meters = pl.meter_snapshot();
                    if !meters.is_empty() {
                        let _ = handle.emit("klopping://audio-meters", meters);
                    }
                    if tick % 12 == 0 {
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
            delete_clip,
            open_output_folder,
            reveal_clip_in_explorer,
            open_clip_external,
            prepare_clip_for_playback,
            trim_clip,
            get_encoder_support,
            get_clip_thumbnail,
            updates::check_for_update,
            updates::install_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Klopping");
}
