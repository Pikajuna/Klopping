use crate::{overlay_draw, shared_surface};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
use windows::core::{Interface, HRESULT, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDeviceAndSwapChain, ID3D11Device, ID3D11DeviceContext, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_DESC, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGISwapChain, DXGI_SWAP_CHAIN_DESC, DXGI_SWAP_EFFECT_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{VirtualProtect, PAGE_EXECUTE_READWRITE, PAGE_PROTECTION_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, UnregisterClassW,
    WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
type ResizeBuffersFn = unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32) -> HRESULT;

static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static VTABLE_ADDR: AtomicUsize = AtomicUsize::new(0);
static ORIG_PRESENT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static ORIG_RESIZE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

const PRESENT_VTABLE_INDEX: usize = 8;
const RESIZE_VTABLE_INDEX: usize = 13;

pub fn install_dxgi_hooks() -> Result<(), String> {
    if HOOK_INSTALLED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }

    unsafe {
        let class_name: Vec<u16> = "KloppingDummyDxgiWnd\0".encode_utf16().collect();
        let hmodule = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(dummy_wnd_proc),
            hInstance: hmodule.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            64,
            64,
            HWND::default(),
            None,
            hmodule,
            None,
        )
        .map_err(|e| format!("Dummy CreateWindowExW: {e}"))?;

        let sd = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC {
                Width: 64,
                Height: 64,
                RefreshRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ..Default::default()
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 1,
            OutputWindow: hwnd,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
            Flags: 0,
        };

        let mut swap_chain: Option<IDXGISwapChain> = None;
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let feature_levels = [D3D_FEATURE_LEVEL_11_0];

        let res = D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            Default::default(),
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&sd),
            Some(&mut swap_chain),
            Some(&mut device),
            None,
            Some(&mut context),
        );

        if let (Ok(()), Some(sc)) = (res, swap_chain) {
            let raw_sc = sc.as_raw() as *mut *mut *mut c_void;
            let vtable = *raw_sc;
            VTABLE_ADDR.store(vtable as usize, Ordering::SeqCst);

            let mut old_prot = PAGE_PROTECTION_FLAGS(0);
            let protect_len = (RESIZE_VTABLE_INDEX + 1) * std::mem::size_of::<*mut c_void>();
            if VirtualProtect(
                vtable as *const c_void,
                protect_len,
                PAGE_EXECUTE_READWRITE,
                &mut old_prot,
            )
            .is_ok()
            {
                let present_slot = vtable.add(PRESENT_VTABLE_INDEX);
                let resize_slot = vtable.add(RESIZE_VTABLE_INDEX);
                ORIG_PRESENT.store(*present_slot, Ordering::SeqCst);
                ORIG_RESIZE.store(*resize_slot, Ordering::SeqCst);
                *present_slot = hooked_present as *mut c_void;
                *resize_slot = hooked_resize_buffers as *mut c_void;
                let mut tmp = PAGE_PROTECTION_FLAGS(0);
                let _ = VirtualProtect(vtable as *const c_void, protect_len, old_prot, &mut tmp);
            }
        }

        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), hmodule);
    }

    Ok(())
}

pub fn uninstall_dxgi_hooks() {
    if !HOOK_INSTALLED.swap(false, Ordering::SeqCst) {
        return;
    }
    let vtable_raw = VTABLE_ADDR.load(Ordering::SeqCst);
    if vtable_raw != 0 {
        unsafe {
            let vtable = vtable_raw as *mut *mut c_void;
            let protect_len = (RESIZE_VTABLE_INDEX + 1) * std::mem::size_of::<*mut c_void>();
            let mut old_prot = PAGE_PROTECTION_FLAGS(0);
            if VirtualProtect(
                vtable as *const c_void,
                protect_len,
                PAGE_EXECUTE_READWRITE,
                &mut old_prot,
            )
            .is_ok()
            {
                let orig_p = ORIG_PRESENT.load(Ordering::SeqCst);
                let orig_r = ORIG_RESIZE.load(Ordering::SeqCst);
                if !orig_p.is_null() {
                    *vtable.add(PRESENT_VTABLE_INDEX) = orig_p;
                }
                if !orig_r.is_null() {
                    *vtable.add(RESIZE_VTABLE_INDEX) = orig_r;
                }
                let mut tmp = PAGE_PROTECTION_FLAGS(0);
                let _ = VirtualProtect(vtable as *const c_void, protect_len, old_prot, &mut tmp);
            }
        }
    }
    shared_surface::reset();
}

unsafe extern "system" fn dummy_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn hooked_present(
    this: *mut c_void,
    sync_interval: u32,
    flags: u32,
) -> HRESULT {
    if let Some(sc_ref) = IDXGISwapChain::from_raw_borrowed(&this) {
        let overlay_flags = shared_surface::capture_backbuffer(sc_ref);
        overlay_draw::render_corner_pill(sc_ref, overlay_flags);
    }

    let orig = ORIG_PRESENT.load(Ordering::SeqCst);
    if !orig.is_null() {
        let f: PresentFn = std::mem::transmute(orig);
        f(this, sync_interval, flags)
    } else {
        HRESULT(0)
    }
}

unsafe extern "system" fn hooked_resize_buffers(
    this: *mut c_void,
    buffer_count: u32,
    width: u32,
    height: u32,
    new_format: u32,
    swap_chain_flags: u32,
) -> HRESULT {
    shared_surface::reset();
    let orig = ORIG_RESIZE.load(Ordering::SeqCst);
    if !orig.is_null() {
        let f: ResizeBuffersFn = std::mem::transmute(orig);
        f(this, buffer_count, width, height, new_format, swap_chain_flags)
    } else {
        HRESULT(0)
    }
}
