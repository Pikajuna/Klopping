use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GetDC,
    ReleaseDC, SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
    FF_SWISS, FW_SEMIBOLD, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetSystemMetrics,
    PeekMessageW, RegisterClassW, SetWindowPos, ShowWindow, TranslateMessage,
    UpdateLayeredWindow, HWND_TOPMOST, MSG, PM_REMOVE, SM_CXSCREEN, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};

#[derive(Clone)]
struct HudState {
    enabled: bool,
    armed: bool,
    badge_text: String,
    toast_text: Option<String>,
    toast_until: Option<Instant>,
    dirty: bool,
}

pub struct HudOverlay {
    state: Arc<Mutex<HudState>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl HudOverlay {
    pub fn start(enabled: bool) -> Self {
        let state = Arc::new(Mutex::new(HudState {
            enabled,
            armed: false,
            badge_text: "KLOPPING".to_string(),
            toast_text: None,
            toast_until: None,
            dirty: true,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let st_clone = state.clone();
        let stop_clone = stop.clone();

        let handle = std::thread::Builder::new()
            .name("klopping-hud-overlay".into())
            .spawn(move || {
                run_hud_thread(st_clone, stop_clone);
            })
            .ok();

        Self {
            state,
            stop,
            handle,
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut g = self.state.lock();
        if g.enabled != enabled {
            g.enabled = enabled;
            g.dirty = true;
        }
    }

    pub fn set_armed(&self, armed: bool, badge_text: impl Into<String>) {
        let mut g = self.state.lock();
        g.armed = armed;
        g.badge_text = badge_text.into();
        g.dirty = true;
    }

    pub fn show_clip_saved(&self, message: impl Into<String>) {
        let mut g = self.state.lock();
        g.toast_text = Some(message.into());
        g.toast_until = Some(Instant::now() + Duration::from_millis(2800));
        g.dirty = true;
    }
}

impl Drop for HudOverlay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

unsafe extern "system" fn hud_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn run_hud_thread(state: Arc<Mutex<HudState>>, stop: Arc<AtomicBool>) {
    unsafe {
        let class_name: Vec<u16> = "KloppingAppleHudClass\0".encode_utf16().collect();
        let Ok(hinstance) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(hud_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let ex_style = WS_EX_LAYERED
            | WS_EX_TRANSPARENT
            | WS_EX_TOPMOST
            | WS_EX_NOACTIVATE
            | WS_EX_TOOLWINDOW;

        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WS_POPUP,
            0,
            0,
            260,
            40,
            HWND::default(),
            None,
            hinstance,
            None,
        ) else {
            return;
        };

        let mut msg = MSG::default();
        while !stop.load(Ordering::Relaxed) {
            while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let snapshot = {
                let mut g = state.lock();
                if let Some(until) = g.toast_until {
                    if Instant::now() >= until {
                        g.toast_text = None;
                        g.toast_until = None;
                        g.dirty = true;
                    }
                }
                if g.dirty {
                    g.dirty = false;
                    Some(g.clone())
                } else {
                    None
                }
            };

            if let Some(snap) = snapshot {
                let should_show = snap.enabled && (snap.armed || snap.toast_text.is_some());
                if !should_show {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                } else {
                    let is_toast = snap.toast_text.is_some();
                    let label = snap
                        .toast_text
                        .as_deref()
                        .unwrap_or(snap.badge_text.as_str());
                    render_layered_pill(hwnd, label, is_toast, snap.armed);
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
            }

            std::thread::sleep(Duration::from_millis(40));
        }

        let _ = DestroyWindow(hwnd);
    }
}

unsafe fn render_layered_pill(hwnd: HWND, text: &str, is_toast: bool, armed: bool) {
    let w: i32 = if is_toast { 248 } else { 156 };
    let h: i32 = 38;
    let screen_w = GetSystemMetrics(SM_CXSCREEN).max(800);
    let pos_x = screen_w - w - 24;
    let pos_y = 24;

    let screen_dc = GetDC(HWND::default());
    let mem_dc = CreateCompatibleDC(screen_dc);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let Ok(hbmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        let _ = DeleteDC(mem_dc);
        ReleaseDC(HWND::default(), screen_dc);
        return;
    };

    if !bits_ptr.is_null() {
        let pixels = std::slice::from_raw_parts_mut(bits_ptr as *mut u32, (w * h) as usize);
        draw_apple_pill_pixels(pixels, w, h, is_toast, armed);

        let old_bmp = SelectObject(mem_dc, hbmp);
        let font_face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
        let hfont = CreateFontW(
            16,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            PCWSTR(font_face.as_ptr()),
        );
        let old_font = SelectObject(mem_dc, hfont);
        SetBkMode(mem_dc, TRANSPARENT);
        SetTextColor(mem_dc, COLORREF(0x00F5F5F7));

        let mut wide_text: Vec<u16> = text.encode_utf16().collect();
        let mut rect = RECT {
            left: 34,
            top: 0,
            right: w - 12,
            bottom: h,
        };
        DrawTextW(
            mem_dc,
            &mut wide_text,
            &mut rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        // Fix alpha channel on GDI-drawn glyphs so they stay crisp & opaque inside the pill
        for y in 4..(h - 4) {
            for x in 32..(w - 10) {
                let idx = (y * w + x) as usize;
                let px = pixels[idx];
                let a = (px >> 24) & 0xFF;
                if a == 0 {
                    // GDI zeroed alpha on glyph pixels — restore opaque premultiplied white
                    let r = (px >> 16) & 0xFF;
                    let g = (px >> 8) & 0xFF;
                    let b = px & 0xFF;
                    if r > 18 || g > 18 || b > 18 {
                        pixels[idx] = (0xF5 << 24) | (r << 16) | (g << 8) | b;
                    }
                }
            }
        }

        let dst_pt = POINT { x: pos_x, y: pos_y };
        let size = SIZE { cx: w, cy: h };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        let _ = UpdateLayeredWindow(
            hwnd,
            screen_dc,
            Some(&dst_pt),
            Some(&size),
            mem_dc,
            Some(&src_pt),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );

        SelectObject(mem_dc, old_font);
        let _ = DeleteObject(hfont);
        SelectObject(mem_dc, old_bmp);
    }

    let _ = DeleteObject(hbmp);
    let _ = DeleteDC(mem_dc);
    ReleaseDC(HWND::default(), screen_dc);
}

fn draw_apple_pill_pixels(pixels: &mut [u32], w: i32, h: i32, is_toast: bool, armed: bool) {
    let radius = (h as f32) * 0.5;
    let dot_cx = 19.0f32;
    let dot_cy = (h as f32) * 0.5;
    let dot_r = 5.0f32;

    let (dot_r_c, dot_g_c, dot_b_c) = if is_toast {
        (48.0f32, 209.0f32, 88.0f32) // Apple System Green
    } else if armed {
        (255.0f32, 69.0f32, 58.0f32) // Apple System Red
    } else {
        (142.0f32, 142.0f32, 147.0f32)
    };

    for y in 0..h {
        for x in 0..w {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            // Signed distance to capsule pill
            let cx = fx.clamp(radius, (w as f32) - radius);
            let cy = radius;
            let dist = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt() - (radius - 1.0);

            if dist > 1.0 {
                pixels[(y * w + x) as usize] = 0;
                continue;
            }

            let cov = (1.0 - dist.clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let is_border = dist > -1.2;

            // Subtle dark translucent frosted glass pill + 1px specular border
            let (mut r, mut g, mut b, mut a) = if is_border {
                (255.0f32, 255.0f32, 255.0f32, 0.22 * cov)
            } else {
                let top_sheen = (1.0 - (fy / h as f32)).max(0.0) * 14.0;
                (22.0 + top_sheen, 22.0 + top_sheen, 26.0 + top_sheen, 0.84 * cov)
            };

            // Status dot with soft halo
            let d_dot = ((fx - dot_cx).powi(2) + (fy - dot_cy).powi(2)).sqrt();
            if d_dot <= dot_r + 1.0 {
                let dot_cov = (1.0 - (d_dot - dot_r).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                r = r * (1.0 - dot_cov) + dot_r_c * dot_cov;
                g = g * (1.0 - dot_cov) + dot_g_c * dot_cov;
                b = b * (1.0 - dot_cov) + dot_b_c * dot_cov;
                a = a.max(dot_cov);
            }

            let alpha = (a * 255.0).round() as u32;
            let pr = ((r * a).round() as u32).min(255);
            let pg = ((g * a).round() as u32).min(255);
            let pb = ((b * a).round() as u32).min(255);
            pixels[(y * w + x) as usize] = (alpha << 24) | (pr << 16) | (pg << 8) | pb;
        }
    }
}
