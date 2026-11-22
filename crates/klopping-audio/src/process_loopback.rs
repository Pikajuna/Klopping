use crate::{MIX_CHANNELS, MIX_SAMPLE_RATE};
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::{implement, Interface, PCWSTR, PROPVARIANT};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoInitializeEx, IAgileObject, IAgileObject_Impl, COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::VT_BLOB;

const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const MAX_RING_SAMPLES: usize = 48_000 * 2;

#[repr(C)]
struct RawBlobPropVariant {
    vt: u16,
    reserved1: u16,
    reserved2: u16,
    reserved3: u16,
    cb_size: u32,
    _pad: u32,
    blob_data: *mut u8,
}

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct ActivationCompletion {
    signal: Arc<(Mutex<bool>, Condvar)>,
}

impl IAgileObject_Impl for ActivationCompletion_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationCompletion_Impl {
    fn ActivateCompleted(
        &self,
        _activateoperation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let (lock, cvar) = &*self.signal;
        let mut done = lock.lock();
        *done = true;
        cvar.notify_all();
        Ok(())
    }
}

pub struct ProcessLoopbackWorker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ProcessLoopbackWorker {
    pub fn start(pid: u32, ring: Arc<Mutex<VecDeque<f32>>>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();

        let handle = std::thread::Builder::new()
            .name(format!("klopping-app-audio-{pid}"))
            .spawn(move || {
                if let Err(e) = run_process_loopback(pid, ring, stop_clone) {
                    tracing::warn!("Per-app audio capture ended for PID {pid}: {e}");
                }
            })
            .ok();

        Self { stop, handle }
    }
}

impl Drop for ProcessLoopbackWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run_process_loopback(
    pid: u32,
    ring: Arc<Mutex<VecDeque<f32>>>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let mut activation_params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };

        let raw_prop = RawBlobPropVariant {
            vt: VT_BLOB.0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
            cb_size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            _pad: 0,
            blob_data: (&mut activation_params as *mut AUDIOCLIENT_ACTIVATION_PARAMS) as *mut u8,
        };

        let signal = Arc::new((Mutex::new(false), Condvar::new()));
        let handler: IActivateAudioInterfaceCompletionHandler = ActivationCompletion {
            signal: signal.clone(),
        }
        .into();

        let op = ActivateAudioInterfaceAsync(
            PCWSTR(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK.as_ptr()),
            &IAudioClient::IID,
            Some(&raw_prop as *const RawBlobPropVariant as *const PROPVARIANT),
            &handler,
        )
        .map_err(|e| format!("ActivateAudioInterfaceAsync failed: {e}"))?;

        {
            let (lock, cvar) = &*signal;
            let mut done = lock.lock();
            if !*done {
                cvar.wait_for(&mut done, Duration::from_secs(3));
            }
            if !*done {
                return Err("Timed out waiting for process loopback activation".into());
            }
        }

        let mut hr = windows::core::HRESULT(0);
        let mut activated = None;
        op.GetActivateResult(&mut hr, &mut activated)
            .map_err(|e| format!("GetActivateResult failed: {e}"))?;
        hr.ok()
            .map_err(|e| format!("Process loopback activation HRESULT: {e}"))?;

        let audio_client: IAudioClient = activated
            .ok_or_else(|| "Activated interface was None".to_string())?
            .cast()
            .map_err(|e| format!("Cast to IAudioClient failed: {e}"))?;

        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT_TAG,
            nChannels: MIX_CHANNELS,
            nSamplesPerSec: MIX_SAMPLE_RATE,
            nAvgBytesPerSec: MIX_SAMPLE_RATE * (MIX_CHANNELS as u32) * 4,
            nBlockAlign: MIX_CHANNELS * 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };

        audio_client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                500_000,
                0,
                &fmt,
                None,
            )
            .map_err(|e| format!("Process loopback IAudioClient::Initialize failed: {e}"))?;

        let capture_client: IAudioCaptureClient = audio_client
            .GetService()
            .map_err(|e| format!("GetService IAudioCaptureClient: {e}"))?;

        audio_client
            .Start()
            .map_err(|e| format!("Process loopback Start: {e}"))?;

        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(5));
            loop {
                let packet_len = capture_client.GetNextPacketSize().unwrap_or(0);
                if packet_len == 0 {
                    break;
                }
                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                if capture_client
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .is_err()
                {
                    break;
                }

                let sample_count = (num_frames as usize) * (MIX_CHANNELS as usize);
                let silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
                {
                    let mut guard = ring.lock();
                    if silent || data_ptr.is_null() {
                        guard.extend(std::iter::repeat(0.0f32).take(sample_count));
                    } else {
                        let slice = std::slice::from_raw_parts(data_ptr as *const f32, sample_count);
                        guard.extend(slice.iter().copied());
                    }
                    while guard.len() > MAX_RING_SAMPLES {
                        guard.pop_front();
                    }
                }

                let _ = capture_client.ReleaseBuffer(num_frames);
            }
        }

        let _ = audio_client.Stop();
    }
    Ok(())
}
