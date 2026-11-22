mod pipeline;

use klopping_audio::enumerator::{list_all_audio_sources, DiscoveredAudioSource};
use klopping_capture::enumerator::{list_monitors, list_windows, MonitorInfo, WindowInfo};
use klopping_capture::hook_receiver::inject_hook_dll;
use klopping_core::clip::{scan_clips, ClipMetadata};
use klopping_core::config::{AudioSourceConfig, KloppingConfig};
use parking_lot::RwLock;
use pipeline::{KloppingPipeline, PipelineStatus};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tracing_subscriber::EnvFilter;

pub struct AppState {
    config: RwLock<KloppingConfig>,
    pipeline: Arc<KloppingPipeline>,
    hotkey_paused: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSourcesPayload {
    pub monitors: Vec<MonitorInfo>,
    pub windows: Vec<WindowInfo>,
}

#[tauri::command]
fn get_config(state: State<'_, AppState>) -> KloppingConfig {
    state.config.read().clone()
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

    let video_restart_needed = state.pipeline.is_running()
        && (prev.capture_target != new_config.capture_target
            || prev.quality_preset != new_config.quality_preset
            || prev.fps != new_config.fps
            || prev.codec != new_config.codec
            || prev.custom_bitrate_kbps != new_config.custom_bitrate_kbps
            || prev.hook_mode_enabled != new_config.hook_mode_enabled);

    state.pipeline.set_overlay_enabled(new_config.overlay_enabled);
    state
        .pipeline
        .update_replay_duration(new_config.replay_duration_secs);
    state.pipeline.sync_audio_sources(&new_config);

    new_config.save().map_err(|e| e.to_string())?;
    *state.config.write() = new_config.clone();

    if video_restart_needed {
        let pl = state.pipeline.clone();
        let cfg_clone = new_config.clone();
        if let Ok(Ok(status)) =
            tauri::async_runtime::spawn_blocking(move || pl.start(&cfg_clone)).await
        {
            let _ = app.emit("klopping://pipeline-status", status);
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

#[tauri::command]
async fn save_clip(app: AppHandle, state: State<'_, AppState>) -> Result<ClipMetadata, String> {
    let cfg = state.config.read().clone();
    let pipeline = state.pipeline.clone();
    let clip = tauri::async_runtime::spawn_blocking(move || pipeline.save_clip(&cfg))
        .await
        .map_err(|e| format!("Clip save task failed: {e}"))?
        .map_err(|e| e.to_string())?;

    let _ = app.emit("klopping://clip-saved", clip.clone());
    let _ = app.emit("klopping://pipeline-status", state.pipeline.status());
    Ok(clip)
}

#[tauri::command]
fn list_clips(state: State<'_, AppState>) -> Result<Vec<ClipMetadata>, String> {
    let dir = state.config.read().output_dir.clone();
    scan_clips(&dir).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_clip(file_path: String) -> Result<(), String> {
    let path = PathBuf::from(&file_path);
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("Failed deleting clip: {e}"))?;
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
fn reveal_clip_in_explorer(file_path: String) -> Result<(), String> {
    let _ = std::process::Command::new("explorer")
        .arg("/select,")
        .arg(&file_path)
        .spawn();
    Ok(())
}

#[tauri::command]
fn open_clip_external(file_path: String) -> Result<(), String> {
    let path = PathBuf::from(&file_path);
    if !path.exists() {
        return Err("Clip file not found on disk.".into());
    }
    let _ = std::process::Command::new("explorer")
        .arg(&path)
        .spawn()
        .map_err(|e| format!("Failed opening clip in default player: {e}"))?;
    Ok(())
}

#[tauri::command]
fn prepare_clip_for_playback(file_path: String) -> Result<bool, String> {
    let path = PathBuf::from(&file_path);
    if !path.exists() {
        return Err("Clip file not found on disk.".into());
    }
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

#[tauri::command]
fn attach_game_hook(state: State<'_, AppState>, pid: u32) -> Result<String, String> {
    if !state.config.read().hook_mode_enabled {
        return Err("Enable Exclusive Fullscreen Hook Mode first.".into());
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

    let candidates = [
        exe_dir.join("klopping_hook.dll"),
        exe_dir.join("../release/klopping_hook.dll"),
        exe_dir.join("../debug/klopping_hook.dll"),
        PathBuf::from("target/release/klopping_hook.dll"),
        PathBuf::from("target/debug/klopping_hook.dll"),
    ];

    let dll_path = candidates
        .into_iter()
        .find(|p| p.exists())
        .ok_or_else(|| {
            "klopping_hook.dll was not found beside the executable. Build it with `cargo build --release -p klopping-hook`."
                .to_string()
        })?;

    inject_hook_dll(pid, &dll_path).map_err(|e| e.to_string())?;
    Ok(format!("Attached klopping_hook.dll to PID {pid}"))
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
                    let state = h.state::<AppState>();
                    let cfg = state.config.read().clone();
                    let pipeline = state.pipeline.clone();
                    match tauri::async_runtime::spawn_blocking(move || pipeline.save_clip(&cfg))
                        .await
                    {
                        Ok(Ok(clip)) => {
                            let _ = h.emit("klopping://clip-saved", clip);
                        }
                        Ok(Err(e)) => {
                            let _ = h.emit("klopping://error", e.to_string());
                        }
                        Err(e) => {
                            let _ = h.emit("klopping://error", e.to_string());
                        }
                    }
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

    let mut initial_config = KloppingConfig::load_or_default();
    seed_default_audio_sources(&mut initial_config);
    let _ = initial_config.ensure_output_dir();

    let pipeline = Arc::new(KloppingPipeline::new(&initial_config));
    let state = AppState {
        config: RwLock::new(initial_config.clone()),
        pipeline: pipeline.clone(),
        hotkey_paused: AtomicBool::new(false),
    };

    tauri::Builder::default()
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
            // Register Clip Save global hotkey
            if let Err(err) = register_clip_hotkey(app.handle(), &initial_config.clip_hotkey) {
                tracing::warn!("Initial clip hotkey registration failed: {err}");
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
                                let st = h.state::<AppState>();
                                let cfg = st.config.read().clone();
                                let pl = st.pipeline.clone();
                                match tauri::async_runtime::spawn_blocking(move || pl.save_clip(&cfg))
                                    .await
                                {
                                    Ok(Ok(clip)) => {
                                        let _ = h.emit("klopping://clip-saved", clip);
                                    }
                                    Ok(Err(e)) => {
                                        let _ = h.emit("klopping://error", e.to_string());
                                    }
                                    Err(e) => {
                                        let _ = h.emit("klopping://error", e.to_string());
                                    }
                                }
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
                    let window_visible = handle
                        .get_webview_window("main")
                        .and_then(|w| w.is_visible().ok())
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
            save_clip,
            list_clips,
            delete_clip,
            open_output_folder,
            reveal_clip_in_explorer,
            open_clip_external,
            prepare_clip_for_playback,
            attach_game_hook,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Klopping");
}
