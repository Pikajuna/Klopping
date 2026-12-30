pub mod auto_fullscreen;
mod cursor;
pub mod d3d;
pub mod desktop_dup;
pub mod enumerator;
pub mod wgc;

use klopping_core::config::CaptureTarget;
use klopping_core::Result;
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
    /// Hand the last frame back once the GPU work reading its texture has been submitted.
    /// Sources that lend out an OS-owned surface can then receive the next image in the
    /// background, so the next `next_frame` call does not have to wait for it.
    fn release_frame(&mut self) {}
    fn backend_name(&self) -> &'static str;
    /// Name of the app currently being captured (e.g. a game's exe name), used for clip naming.
    fn active_app_name(&self) -> Option<String> {
        None
    }
    /// True while the source deliberately records nothing (e.g. no game is focused and the
    /// user chose to record only in game). The pipeline then skips encoding entirely.
    fn is_idle(&self) -> bool {
        false
    }
}

/// Build a capture source for `target`. Every backend is a read-only OS capture API
/// (DXGI Desktop Duplication or Windows Graphics Capture): nothing is injected into
/// the captured process, so anti-cheat protected games are captured safely.
pub fn create_capture_source(
    d3d: &d3d::D3DContext,
    target: &CaptureTarget,
) -> Result<Box<dyn VideoFrameSource>> {
    match target {
        CaptureTarget::AutoFullscreen {
            pause_on_alt_tab,
            record_only_in_game,
        } => {
            let auto_src = auto_fullscreen::AutoFullscreenSource::new(
                d3d,
                *pause_on_alt_tab,
                *record_only_in_game,
            )?;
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
        CaptureTarget::Window {
            hwnd, process_name, ..
        } => {
            let wgc_src = wgc::WgcCaptureSource::for_window(d3d, *hwnd)?
                .with_app_name(process_name.clone());
            Ok(Box::new(wgc_src))
        }
    }
}
