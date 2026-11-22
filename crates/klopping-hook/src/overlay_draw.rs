use klopping_core::ipc::{OVERLAY_FLAG_ACTIVE, OVERLAY_FLAG_TOAST_VISIBLE};
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext1, ID3D11Texture2D, D3D11_TEXTURE2D_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain;

/// Draws a minimal, state-safe Apple-style corner status pill directly onto the game's
/// DX11 backbuffer using `ID3D11DeviceContext1::ClearView`, leaving all game shaders,
/// blend states, and viewports completely untouched.
pub fn render_corner_pill(swap_chain: &IDXGISwapChain, overlay_flags: u32) {
    if (overlay_flags & OVERLAY_FLAG_ACTIVE) == 0 {
        return;
    }
    unsafe {
        let Ok(backbuffer) = swap_chain.GetBuffer::<ID3D11Texture2D>(0) else {
            return;
        };
        let Ok(device) = swap_chain.GetDevice::<ID3D11Device>() else {
            return;
        };
        let Ok(context) = device.GetImmediateContext() else {
            return;
        };
        let Ok(ctx1) = context.cast::<ID3D11DeviceContext1>() else {
            return;
        };

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        backbuffer.GetDesc(&mut desc);
        if desc.Width < 320 || desc.Height < 200 {
            return;
        }

        let mut rtv = None;
        if device
            .CreateRenderTargetView(&backbuffer, None, Some(&mut rtv))
            .is_err()
        {
            return;
        }
        let Some(rtv) = rtv else {
            return;
        };

        let right = (desc.Width as i32) - 24;
        let top = 24;
        let is_toast = (overlay_flags & OVERLAY_FLAG_TOAST_VISIBLE) != 0;
        let pill_w = if is_toast { 156 } else { 52 };
        let pill_h = 26;

        let pill_rect = RECT {
            left: right - pill_w,
            top,
            right,
            bottom: top + pill_h,
        };
        let dot_rect = RECT {
            left: pill_rect.left + 10,
            top: top + 8,
            right: pill_rect.left + 20,
            bottom: top + 18,
        };

        let bg_color: [f32; 4] = [0.09, 0.09, 0.11, 0.92];
        let dot_color: [f32; 4] = if is_toast {
            [0.20, 0.84, 0.45, 1.0] // Apple Green on Clip Saved
        } else {
            [1.0, 0.27, 0.23, 1.0] // Apple Red when Replay Buffer armed
        };

        ctx1.ClearView(&rtv, &bg_color, Some(&[pill_rect]));
        ctx1.ClearView(&rtv, &dot_color, Some(&[dot_rect]));
    }
}
