mod dxgi_hook;
mod overlay_draw;
mod shared_surface;

use std::ffi::c_void;
use windows::Win32::Foundation::{BOOL, HINSTANCE};
use windows::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn DllMain(
    _module: HINSTANCE,
    call_reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    match call_reason {
        DLL_PROCESS_ATTACH => {
            std::thread::spawn(|| {
                let _ = dxgi_hook::install_dxgi_hooks();
            });
            BOOL(1)
        }
        DLL_PROCESS_DETACH => {
            dxgi_hook::uninstall_dxgi_hooks();
            BOOL(1)
        }
        _ => BOOL(1),
    }
}
