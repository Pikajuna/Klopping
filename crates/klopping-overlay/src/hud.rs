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
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CALCRECT, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_MODERN, FW_BOLD, FW_SEMIBOLD, OUT_DEFAULT_PRECIS,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetSystemMetrics,
    PeekMessageW, RegisterClassW, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
    TranslateMessage, UpdateLayeredWindow, HWND_TOPMOST, MSG, PM_REMOVE, SM_CXSCREEN,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA,
    WDA_EXCLUDEFROMCAPTURE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

// Top-left placement with comfortable breathing room from the screen edges.
const OVERLAY_MARGIN_LEFT: i32 = 32;
const OVERLAY_MARGIN_TOP: i32 = 64;
const CARD_HEIGHT: i32 = 34;
const SHADOW_OFFSET: i32 = 2;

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
        g.toast_until = Some(Instant::now() + Duration::from_millis(3200));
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
        let class_name: Vec<u16> = "KloppingHudOverlayClass\0".encode_utf16().collect();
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
            OVERLAY_MARGIN_LEFT,
            OVERLAY_MARGIN_TOP,
            320,
            CARD_HEIGHT + SHADOW_OFFSET,
            HWND::default(),
            None,
            hinstance,
            None,
        ) else {
            return;
        };

        // Keep the on-screen HUD visible to the user without burning it into recorded clips.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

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
                    render_studio_toast(hwnd, label, is_toast, snap.armed);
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

unsafe fn render_studio_toast(hwnd: HWND, text: &str, is_toast: bool, armed: bool) {
    let screen_w = GetSystemMetrics(SM_CXSCREEN).max(800);
    let pos_x = OVERLAY_MARGIN_LEFT;
    let pos_y = OVERLAY_MARGIN_TOP;
    let max_card_w = (screen_w - pos_x - 32).max(240);

    let screen_dc = GetDC(HWND::default());
    let mem_dc = CreateCompatibleDC(screen_dc);

    let font_face: Vec<u16> = "Consolas\0".encode_utf16().collect();
    let tag_font = CreateFontW(
        14,
        0,
        0,
        0,
        FW_BOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_MODERN.0) as u32,
        PCWSTR(font_face.as_ptr()),
    );
    let text_font = CreateFontW(
        15,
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
        (DEFAULT_PITCH.0 | FF_MODERN.0) as u32,
        PCWSTR(font_face.as_ptr()),
    );

    let tag_str = "[OK]";
    let mut wide_tag: Vec<u16> = tag_str.encode_utf16().collect();
    let mut wide_text: Vec<u16> = text.encode_utf16().collect();

    let tag_w = if is_toast {
        let old = SelectObject(mem_dc, tag_font);
        let mut r = RECT::default();
        DrawTextW(
            mem_dc,
            &mut wide_tag,
            &mut r,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(mem_dc, old);
        (r.right - r.left).max(28)
    } else {
        0
    };

    let text_w = {
        let old = SelectObject(mem_dc, text_font);
        let mut r = RECT::default();
        DrawTextW(
            mem_dc,
            &mut wide_text,
            &mut r,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(mem_dc, old);
        (r.right - r.left).max(40)
    };

    let left_pad = 10;
    let icon_area_w = if is_toast { 16 } else { 8 };
    let gap = 8;
    let right_pad = 12;

    let tag_x = left_pad + icon_area_w + gap;
    let text_x = if is_toast {
        tag_x + tag_w + gap
    } else {
        left_pad + icon_area_w + gap
    };

    let card_w = (text_x + text_w + right_pad).clamp(148, max_card_w);
    let card_h = CARD_HEIGHT;
    let total_w = card_w + SHADOW_OFFSET;
    let total_h = card_h + SHADOW_OFFSET;

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: total_w,
            biHeight: -total_h, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let Ok(hbmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        let _ = DeleteObject(tag_font);
        let _ = DeleteObject(text_font);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(HWND::default(), screen_dc);
        return;
    };

    if !bits_ptr.is_null() {
        let pixels =
            std::slice::from_raw_parts_mut(bits_ptr as *mut u32, (total_w * total_h) as usize);
        draw_studio_toast_pixels(pixels, total_w, total_h, card_w, card_h, is_toast, armed);

        let old_bmp = SelectObject(mem_dc, hbmp);
        SetBkMode(mem_dc, TRANSPARENT);

        if is_toast {
            let old_font = SelectObject(mem_dc, tag_font);
            // --success-text-dark: #34d399 -> COLORREF 0x00BBGGRR
            SetTextColor(mem_dc, COLORREF(0x0099D334));
            let mut tag_rect = RECT {
                left: tag_x,
                top: 0,
                right: (tag_x + tag_w + 4).min(card_w - right_pad),
                bottom: card_h,
            };
            DrawTextW(
                mem_dc,
                &mut wide_tag,
                &mut tag_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(mem_dc, old_font);
        }

        let old_font = SelectObject(mem_dc, text_font);
        // --text-primary-dark: #f4f4f4
        SetTextColor(mem_dc, COLORREF(0x00F4F4F4));
        let mut text_rect = RECT {
            left: text_x,
            top: 0,
            right: (card_w - right_pad).max(text_x + 16),
            bottom: card_h,
        };
        DrawTextW(
            mem_dc,
            &mut wide_text,
            &mut text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(mem_dc, old_font);

        // GDI DrawTextW zeroes the alpha byte of pixels it writes. Because the card interior is
        // opaque (#111111, alpha 0xFF), restoring 0xFF alpha yields crisp, premultiplied text.
        for y in 1..(card_h - 1) {
            for x in 1..(card_w - 1) {
                let idx = (y * total_w + x) as usize;
                pixels[idx] |= 0xFF00_0000;
            }
        }

        let dst_pt = POINT { x: pos_x, y: pos_y };
        let size = SIZE {
            cx: total_w,
            cy: total_h,
        };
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

        SelectObject(mem_dc, old_bmp);
    }

    let _ = DeleteObject(hbmp);
    let _ = DeleteObject(tag_font);
    let _ = DeleteObject(text_font);
    let _ = DeleteDC(mem_dc);
    ReleaseDC(HWND::default(), screen_dc);
}

#[inline]
fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

fn fill_rect(pixels: &mut [u32], stride: i32, max_h: i32, x: i32, y: i32, w: i32, h: i32, color: u32) {
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(stride);
    let y1 = (y + h).min(max_h);
    for py in y0..y1 {
        let row = (py * stride) as usize;
        for px in x0..x1 {
            pixels[row + px as usize] = color;
        }
    }
}

fn draw_studio_toast_pixels(
    pixels: &mut [u32],
    total_w: i32,
    total_h: i32,
    card_w: i32,
    card_h: i32,
    is_toast: bool,
    armed: bool,
) {
    pixels.fill(0);

    // Match Klopping 1-bit pixel studio dark theme tokens:
    // --surface-1-dark: #111111, --border-strong-dark: #5c5c5c, --pixel-shadow-hi-dark: #3a3a3a
    let shadow_col = argb(0xFF, 0x3A, 0x3A, 0x3A);
    let border_col = argb(0xFF, 0x5C, 0x5C, 0x5C);
    let bg_col = argb(0xFF, 0x11, 0x11, 0x11);

    // Hard offset 2px pixel shadow (--stl-shadow-1)
    fill_rect(
        pixels,
        total_w,
        total_h,
        SHADOW_OFFSET,
        SHADOW_OFFSET,
        card_w,
        card_h,
        shadow_col,
    );

    // 1px outer border
    fill_rect(pixels, total_w, total_h, 0, 0, card_w, card_h, border_col);

    // Card interior surface
    fill_rect(
        pixels,
        total_w,
        total_h,
        1,
        1,
        card_w - 2,
        card_h - 2,
        bg_col,
    );

    if is_toast {
        // Exact 16x16 centered PixelCheckCircle in --success-text-dark (#34d399)
        let green = argb(0xFF, 0x34, 0xD3, 0x99);
        let ox = 10;
        let oy = (card_h - 16) / 2;
        const CHECK_CIRCLE_RECTS: [(i32, i32, i32, i32); 10] = [
            (4, 1, 8, 2),
            (2, 3, 2, 10),
            (12, 3, 2, 10),
            (4, 13, 8, 2),
            (5, 8, 1, 2),
            (6, 9, 1, 2),
            (7, 8, 1, 2),
            (8, 7, 1, 2),
            (9, 6, 1, 2),
            (10, 5, 1, 2),
        ];
        for (rx, ry, rw, rh) in CHECK_CIRCLE_RECTS {
            fill_rect(pixels, total_w, total_h, ox + rx, oy + ry, rw, rh, green);
        }
    } else {
        // Crisp 8x8 pixel status square matching ReplayDock .live-dot
        let dot_col = if armed {
            argb(0xFF, 0xEF, 0x23, 0x3C) // --danger-dark
        } else {
            argb(0xFF, 0x9C, 0x9C, 0x9C) // --text-secondary-dark
        };
        let ox = 10;
        let oy = (card_h - 8) / 2;
        fill_rect(pixels, total_w, total_h, ox, oy, 8, 8, dot_col);
    }
}
