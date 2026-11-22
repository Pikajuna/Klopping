use crate::resampler::StereoResampler;
use klopping_core::config::AudioSourceKind;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
const MAX_RING_SAMPLES: usize = 48_000 * 2; // 1 second stereo cap

pub struct DeviceCaptureWorker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl DeviceCaptureWorker {
    pub fn start(
        raw_device_id: String,
        kind: AudioSourceKind,
        ring: Arc<Mutex<VecDeque<f32>>>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();

        let handle = std::thread::Builder::new()
            .name(format!("klopping-wasapi-dev"))
            .spawn(move || {
                if let Err(e) = run_device_loop(&raw_device_id, kind, ring, stop_clone) {
                    tracing::warn!("WASAPI device capture ended ({raw_device_id}): {e}");
                }
            })
            .ok();

        Self { stop, handle }
    }
}

impl Drop for DeviceCaptureWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run_device_loop(
    raw_device_id: &str,
    kind: AudioSourceKind,
    ring: Arc<Mutex<VecDeque<f32>>>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;

        let device: IMMDevice = {
            let wide: Vec<u16> = raw_device_id.encode_utf16().chain(Some(0)).collect();
            enumerator
                .GetDevice(PCWSTR(wide.as_ptr()))
                .or_else(|_| {
                    let flow = if kind == AudioSourceKind::DeviceRender {
                        eRender
                    } else {
                        eCapture
                    };
                    enumerator.GetDefaultAudioEndpoint(flow, eConsole)
                })
                .map_err(|e| format!("GetDevice failed: {e}"))?
        };

        let audio_client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("Activate IAudioClient: {e}"))?;

        let mix_fmt_ptr = audio_client
            .GetMixFormat()
            .map_err(|e| format!("GetMixFormat: {e}"))?;
        let mix_fmt = *mix_fmt_ptr;

        let is_float = is_ieee_float(mix_fmt_ptr);
        let sample_rate = mix_fmt.nSamplesPerSec;
        let channels = mix_fmt.nChannels;
        let bits = mix_fmt.wBitsPerSample;

        let stream_flags = if kind == AudioSourceKind::DeviceRender {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        };

        let buffer_duration_100ns = 500_000; // 50ms
        audio_client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                stream_flags,
                buffer_duration_100ns,
                0,
                mix_fmt_ptr,
                None,
            )
            .map_err(|e| {
                CoTaskMemFree(Some(mix_fmt_ptr as *const core::ffi::c_void));
                format!("IAudioClient::Initialize: {e}")
            })?;

        CoTaskMemFree(Some(mix_fmt_ptr as *const core::ffi::c_void));

        let capture_client: IAudioCaptureClient = audio_client
            .GetService()
            .map_err(|e| format!("GetService IAudioCaptureClient: {e}"))?;

        audio_client
            .Start()
            .map_err(|e| format!("IAudioClient::Start: {e}"))?;

        let mut resampler = StereoResampler::new(sample_rate, channels);
        let mut scratch = Vec::with_capacity(4096);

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

                scratch.clear();
                let silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
                if silent || data_ptr.is_null() {
                    let zero_in = vec![0.0f32; (num_frames as usize) * (channels as usize)];
                    resampler.push_f32(&zero_in, &mut scratch);
                } else if is_float && bits == 32 {
                    let slice = std::slice::from_raw_parts(
                        data_ptr as *const f32,
                        (num_frames as usize) * (channels as usize),
                    );
                    resampler.push_f32(slice, &mut scratch);
                } else if bits == 16 {
                    let slice = std::slice::from_raw_parts(
                        data_ptr as *const i16,
                        (num_frames as usize) * (channels as usize),
                    );
                    resampler.push_i16(slice, &mut scratch);
                }

                let _ = capture_client.ReleaseBuffer(num_frames);

                if !scratch.is_empty() {
                    let mut guard = ring.lock();
                    guard.extend(scratch.iter().copied());
                    while guard.len() > MAX_RING_SAMPLES {
                        guard.pop_front();
                    }
                }
            }
        }

        let _ = audio_client.Stop();
    }
    Ok(())
}

unsafe fn is_ieee_float(fmt: *const WAVEFORMATEX) -> bool {
    let tag = (*fmt).wFormatTag;
    if tag == WAVE_FORMAT_IEEE_FLOAT_TAG {
        return true;
    }
    if tag == WAVE_FORMAT_EXTENSIBLE_TAG {
        let ext = &*(fmt as *const WAVEFORMATEXTENSIBLE);
        let sub = ext.SubFormat;
        return sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    }
    false
}
