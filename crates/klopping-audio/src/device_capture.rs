use crate::resampler::StereoResampler;
use klopping_core::config::AudioSourceKind;
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{GUID, PCWSTR};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_S_BUFFER_EMPTY, DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
const MAX_RING_SAMPLES: usize = 48_000 * 2; // 1 second stereo cap

/// How long to wait between reconnect attempts while a device is offline/unplugged.
const DISCONNECTED_RETRY_WAIT: Duration = Duration::from_millis(1500);
/// How long to wait between reconnect attempts after a transient WASAPI open/capture error.
const ERROR_RETRY_WAIT: Duration = Duration::from_millis(600);
/// How often the capture loop checks endpoint state and loopback stall watchdog.
const HEALTH_CHECK_INTERVAL: Duration = Duration::from_millis(500);
/// Consecutive health-check intervals where OS peak meter shows audio while loopback receives
/// nothing, before forcing a clean WASAPI reconnect.
const STALL_CHECKS_BEFORE_RECONNECT: u32 = 3;
/// OS peak meter threshold used to detect a stalled loopback stream (~-34 dBFS).
const STALL_PEAK_THRESHOLD: f32 = 0.02;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceConnectionState {
    Connected,
    Reconnecting,
    Disconnected,
}

impl DeviceConnectionState {
    fn to_u8(self) -> u8 {
        match self {
            DeviceConnectionState::Connected => 0,
            DeviceConnectionState::Reconnecting => 1,
            DeviceConnectionState::Disconnected => 2,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            0 => DeviceConnectionState::Connected,
            1 => DeviceConnectionState::Reconnecting,
            _ => DeviceConnectionState::Disconnected,
        }
    }
}

pub struct DeviceCaptureWorker {
    raw_device_id: String,
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    reconnect_gen: Arc<AtomicU64>,
    wake: Arc<(Mutex<u64>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl DeviceCaptureWorker {
    pub fn start(
        raw_device_id: String,
        kind: AudioSourceKind,
        ring: Arc<Mutex<VecDeque<f32>>>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(AtomicU8::new(DeviceConnectionState::Reconnecting.to_u8()));
        let reconnect_gen = Arc::new(AtomicU64::new(0));
        let wake = Arc::new((Mutex::new(0u64), Condvar::new()));

        let raw_id_thread = raw_device_id.clone();
        let stop_clone = stop.clone();
        let state_clone = state.clone();
        let gen_clone = reconnect_gen.clone();
        let wake_clone = wake.clone();

        let handle = std::thread::Builder::new()
            .name("klopping-wasapi-dev".to_string())
            .spawn(move || {
                run_supervised_device_loop(
                    &raw_id_thread,
                    kind,
                    ring,
                    stop_clone,
                    state_clone,
                    gen_clone,
                    wake_clone,
                );
            })
            .ok();

        Self {
            raw_device_id,
            stop,
            state,
            reconnect_gen,
            wake,
            handle,
        }
    }

    pub fn raw_device_id(&self) -> &str {
        &self.raw_device_id
    }

    pub fn state(&self) -> DeviceConnectionState {
        DeviceConnectionState::from_u8(self.state.load(Ordering::Acquire))
    }

    pub fn is_connected(&self) -> bool {
        self.state() == DeviceConnectionState::Connected
    }

    /// Wake a sleeping reconnect loop immediately without disrupting an already-healthy stream.
    pub fn wake_if_offline(&self) {
        if !self.is_connected() {
            let (lock, cvar) = &*self.wake;
            let mut seq = lock.lock();
            *seq = seq.wrapping_add(1);
            cvar.notify_all();
        }
    }

    /// Force a clean tear-down and re-initialization of the WASAPI audio client.
    pub fn force_reconnect(&self) {
        self.reconnect_gen.fetch_add(1, Ordering::AcqRel);
        let (lock, cvar) = &*self.wake;
        let mut seq = lock.lock();
        *seq = seq.wrapping_add(1);
        cvar.notify_all();
    }
}

impl Drop for DeviceCaptureWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        {
            let (lock, cvar) = &*self.wake;
            let mut seq = lock.lock();
            *seq = seq.wrapping_add(1);
            cvar.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

enum SessionEnd {
    Stopped,
    ReconnectRequested,
    DeviceOffline,
    Error(String),
}

fn wait_interruptible(
    stop: &AtomicBool,
    wake: &(Mutex<u64>, Condvar),
    duration: Duration,
) {
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let (lock, cvar) = wake;
    let mut seq = lock.lock();
    let start_seq = *seq;
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) && *seq == start_seq {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        cvar.wait_for(&mut seq, deadline - now);
    }
}

fn run_supervised_device_loop(
    raw_device_id: &str,
    kind: AudioSourceKind,
    ring: Arc<Mutex<VecDeque<f32>>>,
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    reconnect_gen: Arc<AtomicU64>,
    wake: Arc<(Mutex<u64>, Condvar)>,
) {
    let com_inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let mut last_logged_err: Option<String> = None;

    while !stop.load(Ordering::Relaxed) {
        let gen_at_start = reconnect_gen.load(Ordering::Acquire);
        match run_device_session(
            raw_device_id,
            kind,
            &ring,
            &stop,
            &state,
            &reconnect_gen,
            gen_at_start,
        ) {
            SessionEnd::Stopped => break,
            SessionEnd::ReconnectRequested => {
                tracing::info!("WASAPI device capture reconnecting ({raw_device_id})");
                state.store(DeviceConnectionState::Reconnecting.to_u8(), Ordering::Release);
                ring.lock().clear();
                last_logged_err = None;
                // Brief settle pause when Windows just signalled a format/state change
                wait_interruptible(&stop, &wake, Duration::from_millis(120));
            }
            SessionEnd::DeviceOffline => {
                let prev = DeviceConnectionState::from_u8(
                    state.swap(DeviceConnectionState::Disconnected.to_u8(), Ordering::AcqRel),
                );
                if prev != DeviceConnectionState::Disconnected {
                    tracing::info!("WASAPI device offline, waiting to reconnect ({raw_device_id})");
                }
                ring.lock().clear();
                last_logged_err = None;
                wait_interruptible(&stop, &wake, DISCONNECTED_RETRY_WAIT);
            }
            SessionEnd::Error(msg) => {
                state.store(DeviceConnectionState::Reconnecting.to_u8(), Ordering::Release);
                ring.lock().clear();
                if last_logged_err.as_deref() != Some(msg.as_str()) {
                    tracing::warn!("WASAPI device capture retrying ({raw_device_id}): {msg}");
                    last_logged_err = Some(msg);
                }
                wait_interruptible(&stop, &wake, ERROR_RETRY_WAIT);
            }
        }
    }

    state.store(DeviceConnectionState::Disconnected.to_u8(), Ordering::Release);
    if com_inited {
        unsafe {
            CoUninitialize();
        }
    }
}

fn run_device_session(
    raw_device_id: &str,
    kind: AudioSourceKind,
    ring: &Arc<Mutex<VecDeque<f32>>>,
    stop: &AtomicBool,
    state: &AtomicU8,
    reconnect_gen: &AtomicU64,
    gen_at_start: u64,
) -> SessionEnd {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                Ok(e) => e,
                Err(e) => return SessionEnd::Error(format!("MMDeviceEnumerator: {e}")),
            };

        let wide: Vec<u16> = raw_device_id.encode_utf16().chain(Some(0)).collect();
        let device: IMMDevice = match enumerator.GetDevice(PCWSTR(wide.as_ptr())) {
            Ok(d) => d,
            Err(_) => return SessionEnd::DeviceOffline,
        };

        let dev_state = device.GetState().unwrap_or(DEVICE_STATE_ACTIVE);
        if dev_state != DEVICE_STATE_ACTIVE {
            return SessionEnd::DeviceOffline;
        }

        let audio_client: IAudioClient = match device.Activate(CLSCTX_ALL, None) {
            Ok(c) => c,
            Err(e) => return SessionEnd::Error(format!("Activate IAudioClient: {e}")),
        };

        let mix_fmt_ptr = match audio_client.GetMixFormat() {
            Ok(p) => p,
            Err(e) => return SessionEnd::Error(format!("GetMixFormat: {e}")),
        };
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
        let init_res = audio_client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            stream_flags,
            buffer_duration_100ns,
            0,
            mix_fmt_ptr,
            None,
        );
        CoTaskMemFree(Some(mix_fmt_ptr as *const core::ffi::c_void));
        if let Err(e) = init_res {
            return SessionEnd::Error(format!("IAudioClient::Initialize: {e}"));
        }

        let capture_client: IAudioCaptureClient = match audio_client.GetService() {
            Ok(c) => c,
            Err(e) => return SessionEnd::Error(format!("GetService IAudioCaptureClient: {e}")),
        };

        if let Err(e) = audio_client.Start() {
            return SessionEnd::Error(format!("IAudioClient::Start: {e}"));
        }

        // Optional OS peak meter for render loopback stall detection: catches rare Windows driver
        // / sleep-wake bugs where loopback silently stops delivering packets without an HRESULT.
        let endpoint_meter: Option<IAudioMeterInformation> =
            if kind == AudioSourceKind::DeviceRender {
                device.Activate(CLSCTX_ALL, None).ok()
            } else {
                None
            };

        let prev = DeviceConnectionState::from_u8(
            state.swap(DeviceConnectionState::Connected.to_u8(), Ordering::AcqRel),
        );
        if prev != DeviceConnectionState::Connected {
            tracing::info!(
                "WASAPI device capture connected ({raw_device_id}, {sample_rate}Hz, {channels}ch, {bits}bit)"
            );
        }

        let mut resampler = StereoResampler::new(sample_rate, channels);
        let mut scratch = Vec::with_capacity(4096);
        let mut last_health_check = Instant::now();
        let mut captured_audible_since_check = false;
        let mut consecutive_stall_checks = 0u32;

        while !stop.load(Ordering::Relaxed) {
            if reconnect_gen.load(Ordering::Acquire) != gen_at_start {
                let _ = audio_client.Stop();
                return SessionEnd::ReconnectRequested;
            }

            std::thread::sleep(Duration::from_millis(5));
            if stop.load(Ordering::Relaxed) {
                break;
            }

            loop {
                let packet_len = match capture_client.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(e) => {
                        let _ = audio_client.Stop();
                        if device.GetState().ok() != Some(DEVICE_STATE_ACTIVE) {
                            return SessionEnd::DeviceOffline;
                        }
                        return SessionEnd::Error(format!("GetNextPacketSize: {e}"));
                    }
                };
                if packet_len == 0 {
                    break;
                }

                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                if let Err(e) =
                    capture_client.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                {
                    if e.code() == AUDCLNT_S_BUFFER_EMPTY {
                        break;
                    }
                    let _ = audio_client.Stop();
                    if device.GetState().ok() != Some(DEVICE_STATE_ACTIVE) {
                        return SessionEnd::DeviceOffline;
                    }
                    return SessionEnd::Error(format!("GetBuffer: {e}"));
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
                } else if !is_float && bits == 32 {
                    let slice = std::slice::from_raw_parts(
                        data_ptr as *const i32,
                        (num_frames as usize) * (channels as usize),
                    );
                    let converted: Vec<f32> = slice
                        .iter()
                        .map(|&s| (s as f32) / 2_147_483_648.0)
                        .collect();
                    resampler.push_f32(&converted, &mut scratch);
                }

                let _ = capture_client.ReleaseBuffer(num_frames);

                if !scratch.is_empty() {
                    if !captured_audible_since_check
                        && scratch.iter().any(|&s| s.abs() > 0.0005)
                    {
                        captured_audible_since_check = true;
                    }
                    let mut guard = ring.lock();
                    guard.extend(scratch.iter().copied());
                    while guard.len() > MAX_RING_SAMPLES {
                        guard.pop_front();
                    }
                }
            }

            if last_health_check.elapsed() >= HEALTH_CHECK_INTERVAL {
                last_health_check = Instant::now();

                if device.GetState().ok() != Some(DEVICE_STATE_ACTIVE) {
                    let _ = audio_client.Stop();
                    return SessionEnd::DeviceOffline;
                }

                if let Some(meter) = &endpoint_meter {
                    if captured_audible_since_check {
                        consecutive_stall_checks = 0;
                    } else if let Ok(os_peak) = meter.GetPeakValue() {
                        if os_peak >= STALL_PEAK_THRESHOLD {
                            consecutive_stall_checks += 1;
                            if consecutive_stall_checks >= STALL_CHECKS_BEFORE_RECONNECT {
                                let _ = audio_client.Stop();
                                return SessionEnd::Error(format!(
                                    "Loopback stream stalled while endpoint peak was {os_peak:.2}"
                                ));
                            }
                        } else {
                            consecutive_stall_checks = 0;
                        }
                    }
                }
                captured_audible_since_check = false;
            }
        }

        let _ = audio_client.Stop();
    }

    SessionEnd::Stopped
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
