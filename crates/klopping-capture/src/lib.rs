pub mod auto_fullscreen;
pub mod d3d;
pub mod desktop_dup;
pub mod enumerator;
pub mod hook_receiver;
pub mod wgc;

use klopping_core::config::CaptureTarget;
use klopping_core::{KloppingError, Result};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

pub struct CapturedFrame {
    pub texture: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
    pub updated: bool,
}

pub trait VideoFrameSource: Send {
    fn dimensions(&self) -> (u32, u32);
    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>>;
    fn backend_name(&self) -> &'static str;
}

pub fn create_capture_source(
    d3d: &d3d::D3DContext,
    target: &CaptureTarget,
    hook_mode_enabled: bool,
) -> Result<Box<dyn VideoFrameSource>> {
    match target {
        CaptureTarget::AutoFullscreen { pause_on_alt_tab } => {
            let auto_src = auto_fullscreen::AutoFullscreenSource::new(d3d, *pause_on_alt_tab)?;
            Ok(Box::new(auto_src))
        }
        CaptureTarget::Monitor { index, .. } => {
            match desktop_dup::DesktopDuplicationSource::new(d3d, *index) {
                Ok(src) => Ok(Box::new(src)),
                Err(e) => {
                    tracing::warn!("DXGI Desktop Duplication failed ({e}), falling back to WGC monitor capture");
                    let wgc_src = wgc::WgcCaptureSource::for_monitor(d3d, *index)?;
                    Ok(Box::new(wgc_src))
                }
            }
        }
        CaptureTarget::Window { hwnd, .. } => {
            let wgc_src = wgc::WgcCaptureSource::for_window(d3d, *hwnd)?;
            Ok(Box::new(wgc_src))
        }
        CaptureTarget::GameHook { pid, .. } => {
            if !hook_mode_enabled {
                return Err(KloppingError::Capture(
                    "Exclusive Fullscreen Hook Mode is disabled in settings".into(),
                ));
            }
            let receiver = hook_receiver::HookCaptureReceiver::connect(d3d, *pid)?;
            Ok(Box::new(receiver))
        }
    }
}
