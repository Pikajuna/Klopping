use klopping_core::config::AudioSourceKind;
use klopping_core::{KloppingError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use windows::core::{Interface, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredAudioSource {
    pub id: String,
    pub kind: AudioSourceKind,
    pub name: String,
    pub process_id: Option<u32>,
    pub is_default: bool,
}

pub fn list_all_audio_sources() -> Result<Vec<DiscoveredAudioSource>> {
    // Always run WASAPI COM enumeration on a dedicated MTA worker thread so we never
    // conflict with the UI main thread's STA (`OleInitialize`) apartment.
    std::thread::spawn(list_all_audio_sources_on_mta_thread)
        .join()
        .map_err(|_| KloppingError::Audio("Audio enumeration thread panicked".into()))?
}

fn list_all_audio_sources_on_mta_thread() -> Result<Vec<DiscoveredAudioSource>> {
    let com_inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let res = list_all_audio_sources_inner();
    if com_inited {
        unsafe {
            CoUninitialize();
        }
    }
    res
}

fn list_all_audio_sources_inner() -> Result<Vec<DiscoveredAudioSource>> {
    let mut out = Vec::new();

    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| KloppingError::Audio(format!("MMDeviceEnumerator failed: {e}")))?;

        let default_render_id = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|d| device_id(&d));
        let default_capture_id = enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .ok()
            .and_then(|d| device_id(&d));

        // 1. Output devices (Desktop / Headset Loopback)
        if let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
            let count = collection.GetCount().unwrap_or(0);
            for i in 0..count {
                if let Ok(dev) = collection.Item(i) {
                    if let (Some(id), Some(name)) = (device_id(&dev), device_friendly_name(&dev)) {
                        let is_default = default_render_id.as_deref() == Some(id.as_str());
                        out.push(DiscoveredAudioSource {
                            id: format!("render:{id}"),
                            kind: AudioSourceKind::DeviceRender,
                            name,
                            process_id: None,
                            is_default,
                        });
                    }
                }
            }
        }

        // 2. Input devices (Microphones)
        if let Ok(collection) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
            let count = collection.GetCount().unwrap_or(0);
            for i in 0..count {
                if let Ok(dev) = collection.Item(i) {
                    if let (Some(id), Some(name)) = (device_id(&dev), device_friendly_name(&dev)) {
                        let is_default = default_capture_id.as_deref() == Some(id.as_str());
                        out.push(DiscoveredAudioSource {
                            id: format!("capture:{id}"),
                            kind: AudioSourceKind::DeviceCapture,
                            name,
                            process_id: None,
                            is_default,
                        });
                    }
                }
            }
        }

        // 3. Per-Application Audio Sessions (Windows 11 Process Loopback targets)
        if let Ok(default_render) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) {
            if let Ok(mgr) = default_render.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) {
                if let Ok(sess_enum) = mgr.GetSessionEnumerator() {
                    let count = sess_enum.GetCount().unwrap_or(0);
                    let self_pid = GetCurrentProcessId();
                    let mut seen_pids = HashSet::new();
                    for i in 0..count {
                        if let Ok(ctrl) = sess_enum.GetSession(i) {
                            if let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() {
                                let pid = ctrl2.GetProcessId().unwrap_or(0);
                                if pid == 0 || pid == self_pid || !seen_pids.insert(pid) {
                                    continue;
                                }
                                let proc_name = resolve_process_name(pid)
                                    .unwrap_or_else(|| format!("App (PID {pid})"));
                                out.push(DiscoveredAudioSource {
                                    id: format!("app:{pid}:{proc_name}"),
                                    kind: AudioSourceKind::ProcessLoopback,
                                    name: proc_name,
                                    process_id: Some(pid),
                                    is_default: false,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(out)
}

pub(crate) unsafe fn device_id(dev: &IMMDevice) -> Option<String> {
    let pwstr = dev.GetId().ok()?;
    let s = pwstr.to_string().ok();
    CoTaskMemFree(Some(pwstr.0 as *const core::ffi::c_void));
    s
}

pub(crate) unsafe fn device_friendly_name(dev: &IMMDevice) -> Option<String> {
    let store = dev.OpenPropertyStore(STGM_READ).ok()?;
    let prop = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
    let pwstr = PropVariantToStringAlloc(&prop).ok()?;
    let s = pwstr.to_string().ok();
    CoTaskMemFree(Some(pwstr.0 as *const core::ffi::c_void));
    s
}

fn resolve_process_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && len > 0 {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            let stem = std::path::Path::new(&full)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&full)
                .to_string();
            return Some(stem);
        }
    }
    None
}
