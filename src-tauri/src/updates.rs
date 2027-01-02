//! Signed auto-updates through `tauri-plugin-updater`.
//!
//! Release builds carry the updater public key and endpoint in their Tauri config (merged in
//! from `tauri.release.conf.json` by the release workflow). Development builds have no
//! updater config, so the plugin is not registered there and update checks report that
//! updates are not set up, instead of failing at startup.

use crate::AppState;
use parking_lot::Mutex;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Delay before the automatic check at launch, so it never competes with startup work.
const LAUNCH_CHECK_DELAY: Duration = Duration::from_secs(20);
/// How often to check again. Klopping often stays in the tray for days.
const CHECK_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Default)]
pub struct UpdateState {
    enabled: AtomicBool,
    pending: Mutex<Option<Update>>,
    installing: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub notes: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateProgress {
    downloaded: u64,
    total: Option<u64>,
}

/// Register the updater when this build is configured for it, and schedule quiet checks.
pub fn init(app: &mut tauri::App) -> tauri::Result<()> {
    if !app.config().plugins.0.contains_key("updater") {
        tracing::info!("Updater not configured in this build; update checks are disabled");
        return Ok(());
    }
    app.handle()
        .plugin(tauri_plugin_updater::Builder::new().build())?;
    app.state::<AppState>()
        .updates
        .enabled
        .store(true, Ordering::SeqCst);

    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(LAUNCH_CHECK_DELAY).await;
        loop {
            match check(&handle).await {
                Ok(Some(info)) => {
                    tracing::info!("Update {} available", info.version);
                    let _ = handle.emit("klopping://update-available", info);
                }
                Ok(None) => tracing::info!("Klopping is up to date"),
                Err(e) => tracing::warn!("Update check failed: {e}"),
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
    Ok(())
}

async fn check(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
    let state = app.state::<AppState>();
    if !state.updates.enabled.load(Ordering::SeqCst) {
        return Err("Automatic updates are not set up in this build.".into());
    }
    let updater = app.updater().map_err(|e| e.to_string())?;
    match updater.check().await {
        Ok(Some(update)) => {
            let info = UpdateInfo {
                version: update.version.clone(),
                current_version: update.current_version.clone(),
                notes: update.body.clone(),
                date: update.date.map(|d| d.to_string()),
            };
            *state.updates.pending.lock() = Some(update);
            Ok(Some(info))
        }
        Ok(None) => {
            *state.updates.pending.lock() = None;
            Ok(None)
        }
        Err(e) => Err(format!("Could not check for updates: {e}")),
    }
}

#[tauri::command]
pub async fn check_for_update(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    check(&app).await
}

/// Download the update found by the last check, verify its signature, install it and
/// restart. The replay buffer is stopped first so capture shuts down cleanly.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    if state.updates.installing.swap(true, Ordering::SeqCst) {
        return Err("An update is already being installed.".into());
    }
    // Kept until the restart, so a failed download can be tried again.
    let Some(update) = state.updates.pending.lock().clone() else {
        state.updates.installing.store(false, Ordering::SeqCst);
        return Err("No update is waiting to be installed. Check for updates first.".into());
    };

    state.pipeline.stop();
    let progress_handle = app.clone();
    let mut downloaded = 0u64;
    let result = update
        .download_and_install(
            move |chunk, total| {
                downloaded += chunk as u64;
                let _ = progress_handle.emit(
                    "klopping://update-progress",
                    UpdateProgress { downloaded, total },
                );
            },
            || {},
        )
        .await;

    if let Err(e) = result {
        state.updates.installing.store(false, Ordering::SeqCst);
        return Err(format!("Update failed: {e}"));
    }
    app.restart();
}
