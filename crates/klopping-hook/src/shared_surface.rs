use klopping_core::ipc::{KloppingHookHeader, KLOPPING_HOOK_MAGIC, KLOPPING_HOOK_VERSION};
use parking_lot::Mutex;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_RESOURCE_MISC_SHARED, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::{IDXGIResource, IDXGISwapChain};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
use windows::Win32::System::Threading::GetCurrentProcessId;

struct SharedSurfaceState {
    map_handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    shared_tex: Option<ID3D11Texture2D>,
    width: u32,
    height: u32,
}

unsafe impl Send for SharedSurfaceState {}

impl Drop for SharedSurfaceState {
    fn drop(&mut self) {
        unsafe {
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
            }
            if !self.map_handle.is_invalid() {
                let _ = CloseHandle(self.map_handle);
            }
        }
    }
}

static STATE: Mutex<Option<SharedSurfaceState>> = Mutex::new(None);

pub fn reset() {
    let mut guard = STATE.lock();
    if let Some(st) = guard.as_mut() {
        st.shared_tex = None;
        st.width = 0;
        st.height = 0;
    }
}

pub fn capture_backbuffer(swap_chain: &IDXGISwapChain) -> u32 {
    let mut guard = STATE.lock();
    unsafe {
        if guard.is_none() {
            if let Some(init) = init_ipc_mapping() {
                *guard = Some(init);
            } else {
                return 0;
            }
        }

        let Some(state) = guard.as_mut() else {
            return 0;
        };

        let Ok(backbuffer) = swap_chain.GetBuffer::<ID3D11Texture2D>(0) else {
            return 0;
        };
        let Ok(device) = swap_chain.GetDevice::<ID3D11Device>() else {
            return 0;
        };
        let Ok(context) = device.GetImmediateContext() else {
            return 0;
        };

        let mut bb_desc = D3D11_TEXTURE2D_DESC::default();
        backbuffer.GetDesc(&mut bb_desc);

        if state.shared_tex.is_none() || state.width != bb_desc.Width || state.height != bb_desc.Height {
            let shared_desc = D3D11_TEXTURE2D_DESC {
                Width: bb_desc.Width,
                Height: bb_desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: bb_desc.Format,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
            };

            let mut tex = None;
            if device
                .CreateTexture2D(&shared_desc, None, Some(&mut tex))
                .is_ok()
            {
                if let Some(shared_tex) = tex {
                    if let Ok(dxgi_res) = shared_tex.cast::<IDXGIResource>() {
                        if let Ok(handle) = dxgi_res.GetSharedHandle() {
                            let header = &mut *(state.view.Value as *mut KloppingHookHeader);
                            header.width = bb_desc.Width;
                            header.height = bb_desc.Height;
                            header.dxgi_format = bb_desc.Format.0 as u32;
                            header.shared_handle = handle.0 as usize as u64;
                            state.width = bb_desc.Width;
                            state.height = bb_desc.Height;
                            state.shared_tex = Some(shared_tex);
                        }
                    }
                }
            }
        }

        if let Some(dst) = &state.shared_tex {
            context.CopyResource(dst, &backbuffer);
            let header = &mut *(state.view.Value as *mut KloppingHookHeader);
            header.frame_counter = header.frame_counter.wrapping_add(1);
            return header.overlay_flags;
        }

        0
    }
}

unsafe fn init_ipc_mapping() -> Option<SharedSurfaceState> {
    let pid = GetCurrentProcessId();
    let name = KloppingHookHeader::shm_name_for_pid(pid);
    let wide: Vec<u16> = OsStr::new(&name).encode_wide().chain(Some(0)).collect();

    let map_handle = CreateFileMappingW(
        INVALID_HANDLE_VALUE,
        None,
        PAGE_READWRITE,
        0,
        std::mem::size_of::<KloppingHookHeader>() as u32,
        PCWSTR(wide.as_ptr()),
    )
    .ok()?;

    let view = MapViewOfFile(
        map_handle,
        FILE_MAP_ALL_ACCESS,
        0,
        0,
        std::mem::size_of::<KloppingHookHeader>(),
    );
    if view.Value.is_null() {
        let _ = CloseHandle(map_handle);
        return None;
    }

    let header = &mut *(view.Value as *mut KloppingHookHeader);
    *header = KloppingHookHeader {
        magic: KLOPPING_HOOK_MAGIC,
        version: KLOPPING_HOOK_VERSION,
        pid,
        ..Default::default()
    };

    Some(SharedSurfaceState {
        map_handle,
        view,
        shared_tex: None,
        width: 0,
        height: 0,
    })
}
