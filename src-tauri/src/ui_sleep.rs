//! Puts the UI to sleep while its window is in the tray or minimized.
//!
//! Hiding the window alone is not enough: WebView2 is not told about it and keeps drawing
//! animations at the full refresh rate, taking GPU time from the game in front.

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use webview2_core::Interface;

static AWAKE: AtomicBool = AtomicBool::new(true);

/// Stop (or resume) drawing the UI and let WebView2 give back (or use) memory. The page stays
/// loaded and still receives events while asleep.
pub fn set_awake(app: &AppHandle, awake: bool) {
    if AWAKE.swap(awake, Ordering::SeqCst) == awake {
        return;
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let result = window.with_webview(move |webview| unsafe {
        let controller = webview.controller();
        if let Err(e) = controller.SetIsVisible(awake) {
            tracing::warn!("Could not change the UI's visibility: {e}");
        }
        let level = if awake {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        };
        // Older WebView2 runtimes do not have the memory setting.
        if let Ok(core) = controller
            .CoreWebView2()
            .and_then(|core| core.cast::<ICoreWebView2_19>())
        {
            let _ = core.SetMemoryUsageTargetLevel(level);
        }
    });
    if let Err(e) = result {
        tracing::warn!("Could not reach the UI: {e}");
    }
}
