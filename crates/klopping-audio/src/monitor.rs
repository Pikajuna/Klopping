use crate::enumerator::{device_friendly_name, device_id};
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{implement, GUID, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, DEVICE_STATE,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

/// `PKEY_AudioEngine_DeviceFormat` (`{f19f064d-082c-4e27-bc73-6882a1bb8e4c}`, pid 0).
/// Changes when the user or a driver switches sample rate / bit depth / channel layout.
const PKEY_AUDIO_ENGINE_DEVICE_FORMAT: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xf19f064d_082c_4e27_bc73_6882a1bb8e4c),
    pid: 0,
};

/// Polling cadence for lightweight `IAudioMeterInformation::GetPeakValue()` checks.
const METER_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Minimum OS peak meter level (~-36 dBFS) counted as active audio output.
const ACTIVE_AUDIO_PEAK_THRESHOLD: f32 = 0.015;
/// Sustained active audio needed before auto-enabling a non-default output device.
const SUSTAINED_AUDIO_TRIGGER_SECS: f32 = 1.5;
/// Decay multiplier when silent between brief pauses in speech/music.
const SILENCE_DECAY_FACTOR: f32 = 0.5;
/// Cooldown after emitting an activity-based auto-enable for the same device.
const ACTIVITY_TRIGGER_COOLDOWN: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutoEnableReason {
    WindowsDefault,
    AudioActivity,
}

#[derive(Debug, Clone)]
pub enum AudioMonitorEvent {
    /// Windows audio endpoint topology or default device changed; UI should refresh list.
    DevicesChanged,
    /// A specific endpoint changed state/format; wake or rebuild its capture worker.
    DeviceReconnect { raw_device_id: String, force: bool },
    /// An output device became Windows default or played sustained audio and should be enabled.
    AutoEnableOutput {
        id: String,
        name: String,
        reason: AutoEnableReason,
    },
}

#[derive(Debug)]
enum RawNotification {
    StateChanged { raw_id: String, active: bool },
    Added { raw_id: String },
    Removed { raw_id: String },
    DefaultChanged { flow: EDataFlow, role: ERole, raw_id: Option<String> },
    FormatChanged { raw_id: String },
    NameChanged,
    ResetActivityTimer { source_id: String },
    AutoEnableToggledOn,
    ForceRescan,
}

struct NotificationQueue {
    items: Mutex<Vec<RawNotification>>,
    cvar: Condvar,
}

impl NotificationQueue {
    fn new() -> Self {
        Self {
            items: Mutex::new(Vec::new()),
            cvar: Condvar::new(),
        }
    }

    fn push(&self, item: RawNotification) {
        let mut g = self.items.lock();
        g.push(item);
        self.cvar.notify_all();
    }

    fn drain_or_wait(&self, stop: &AtomicBool, timeout: Duration) -> Vec<RawNotification> {
        let mut g = self.items.lock();
        if g.is_empty() && !stop.load(Ordering::Relaxed) {
            self.cvar.wait_for(&mut g, timeout);
        }
        std::mem::take(&mut *g)
    }
}

#[implement(IMMNotificationClient)]
struct EndpointNotificationClient {
    queue: Arc<NotificationQueue>,
}

unsafe fn pcwstr_to_string(ptr: &PCWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    ptr.to_string().ok()
}

impl IMMNotificationClient_Impl for EndpointNotificationClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        pwstrdeviceid: &PCWSTR,
        dwnewstate: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        if let Some(raw_id) = unsafe { pcwstr_to_string(pwstrdeviceid) } {
            self.queue.push(RawNotification::StateChanged {
                raw_id,
                active: dwnewstate == DEVICE_STATE_ACTIVE,
            });
        }
        Ok(())
    }

    fn OnDeviceAdded(&self, pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        if let Some(raw_id) = unsafe { pcwstr_to_string(pwstrdeviceid) } {
            self.queue.push(RawNotification::Added { raw_id });
        }
        Ok(())
    }

    fn OnDeviceRemoved(&self, pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        if let Some(raw_id) = unsafe { pcwstr_to_string(pwstrdeviceid) } {
            self.queue.push(RawNotification::Removed { raw_id });
        }
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows::core::Result<()> {
        let raw_id = unsafe { pcwstr_to_string(pwstrdefaultdeviceid) };
        self.queue
            .push(RawNotification::DefaultChanged { flow, role, raw_id });
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        pwstrdeviceid: &PCWSTR,
        key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        if key.fmtid == PKEY_AUDIO_ENGINE_DEVICE_FORMAT.fmtid
            && key.pid == PKEY_AUDIO_ENGINE_DEVICE_FORMAT.pid
        {
            if let Some(raw_id) = unsafe { pcwstr_to_string(pwstrdeviceid) } {
                self.queue.push(RawNotification::FormatChanged { raw_id });
            }
        } else if key.fmtid == PKEY_Device_FriendlyName.fmtid
            && key.pid == PKEY_Device_FriendlyName.pid
        {
            self.queue.push(RawNotification::NameChanged);
        }
        Ok(())
    }
}

struct WatchedRenderEndpoint {
    source_id: String,
    name: String,
    meter: IAudioMeterInformation,
    active_secs: f32,
    last_trigger: Option<Instant>,
}

pub struct AudioDeviceMonitor {
    stop: Arc<AtomicBool>,
    auto_enable_outputs: Arc<AtomicBool>,
    queue: Arc<NotificationQueue>,
    handle: Option<JoinHandle<()>>,
}

impl AudioDeviceMonitor {
    pub fn start<F>(auto_enable_outputs: bool, on_event: F) -> Self
    where
        F: Fn(AudioMonitorEvent) + Send + Sync + 'static,
    {
        let stop = Arc::new(AtomicBool::new(false));
        let auto_enable = Arc::new(AtomicBool::new(auto_enable_outputs));
        let queue = Arc::new(NotificationQueue::new());

        let stop_t = stop.clone();
        let auto_t = auto_enable.clone();
        let queue_t = queue.clone();
        let callback = Arc::new(on_event);

        let handle = std::thread::Builder::new()
            .name("klopping-audio-monitor".to_string())
            .spawn(move || {
                run_monitor_thread(stop_t, auto_t, queue_t, callback);
            })
            .ok();

        Self {
            stop,
            auto_enable_outputs: auto_enable,
            queue,
            handle,
        }
    }

    pub fn set_auto_enable_outputs(&self, enabled: bool) {
        let prev = self.auto_enable_outputs.swap(enabled, Ordering::AcqRel);
        if enabled && !prev {
            self.queue.push(RawNotification::AutoEnableToggledOn);
        }
    }

    /// Clear sustained-audio accumulation for a device (e.g. right after manual `[OFF]`).
    pub fn reset_activity_timer(&self, source_id: &str) {
        self.queue.push(RawNotification::ResetActivityTimer {
            source_id: source_id.to_string(),
        });
    }

    pub fn trigger_rescan(&self) {
        self.queue.push(RawNotification::ForceRescan);
    }
}

impl Drop for AudioDeviceMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.queue.cvar.notify_all();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run_monitor_thread<F>(
    stop: Arc<AtomicBool>,
    auto_enable_outputs: Arc<AtomicBool>,
    queue: Arc<NotificationQueue>,
    on_event: Arc<F>,
) where
    F: Fn(AudioMonitorEvent) + Send + Sync + 'static,
{
    let com_inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };

    unsafe {
        let enumerator: IMMDeviceEnumerator =
            match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!("Audio monitor could not create MMDeviceEnumerator: {e}");
                    if com_inited {
                        CoUninitialize();
                    }
                    return;
                }
            };

        let client: IMMNotificationClient = EndpointNotificationClient {
            queue: queue.clone(),
        }
        .into();

        if let Err(e) = enumerator.RegisterEndpointNotificationCallback(&client) {
            tracing::warn!("RegisterEndpointNotificationCallback failed: {e}");
        }

        let mut watched = refresh_render_meters(&enumerator, HashMap::new());
        let mut last_poll = Instant::now();

        // On launch, if auto-enable is on, ensure the current Windows default output is enabled.
        if auto_enable_outputs.load(Ordering::Acquire) {
            emit_current_default_render(&enumerator, &on_event);
        }

        while !stop.load(Ordering::Relaxed) {
            let events = queue.drain_or_wait(&stop, METER_POLL_INTERVAL);
            if stop.load(Ordering::Relaxed) {
                break;
            }

            let mut need_meter_refresh = false;
            let mut need_devices_changed_emit = false;
            let mut check_default_now = false;

            for ev in events {
                match ev {
                    RawNotification::StateChanged { raw_id, active } => {
                        need_meter_refresh = true;
                        need_devices_changed_emit = true;
                        on_event(AudioMonitorEvent::DeviceReconnect {
                            raw_device_id: raw_id,
                            force: active,
                        });
                    }
                    RawNotification::Added { raw_id } => {
                        need_meter_refresh = true;
                        need_devices_changed_emit = true;
                        on_event(AudioMonitorEvent::DeviceReconnect {
                            raw_device_id: raw_id,
                            force: false,
                        });
                    }
                    RawNotification::Removed { raw_id } => {
                        need_meter_refresh = true;
                        need_devices_changed_emit = true;
                        on_event(AudioMonitorEvent::DeviceReconnect {
                            raw_device_id: raw_id,
                            force: false,
                        });
                    }
                    RawNotification::FormatChanged { raw_id } => {
                        need_meter_refresh = true;
                        on_event(AudioMonitorEvent::DeviceReconnect {
                            raw_device_id: raw_id,
                            force: true,
                        });
                    }
                    RawNotification::NameChanged => {
                        need_meter_refresh = true;
                        need_devices_changed_emit = true;
                    }
                    RawNotification::DefaultChanged { flow, role, raw_id } => {
                        if role == eConsole && (flow == eRender || flow == eCapture) {
                            need_devices_changed_emit = true;
                        }
                        if flow == eRender && role == eConsole {
                            need_meter_refresh = true;
                            if auto_enable_outputs.load(Ordering::Acquire) {
                                if let Some(rid) = raw_id {
                                    emit_render_by_raw_id(
                                        &enumerator,
                                        &rid,
                                        AutoEnableReason::WindowsDefault,
                                        &on_event,
                                    );
                                }
                            }
                        }
                    }
                    RawNotification::ResetActivityTimer { source_id } => {
                        if let Some(ep) = watched.get_mut(&source_id) {
                            ep.active_secs = 0.0;
                            ep.last_trigger = None;
                        }
                    }
                    RawNotification::AutoEnableToggledOn => {
                        check_default_now = true;
                        need_meter_refresh = true;
                    }
                    RawNotification::ForceRescan => {
                        need_meter_refresh = true;
                    }
                }
            }

            if need_meter_refresh {
                watched = refresh_render_meters(&enumerator, watched);
            }
            if need_devices_changed_emit {
                on_event(AudioMonitorEvent::DevicesChanged);
            }
            if check_default_now && auto_enable_outputs.load(Ordering::Acquire) {
                emit_current_default_render(&enumerator, &on_event);
            }

            let elapsed = last_poll.elapsed();
            if elapsed >= METER_POLL_INTERVAL {
                let dt = elapsed.as_secs_f32().min(1.0);
                last_poll = Instant::now();

                if auto_enable_outputs.load(Ordering::Acquire) {
                    let mut stale = false;
                    for ep in watched.values_mut() {
                        match ep.meter.GetPeakValue() {
                            Ok(peak) => {
                                if peak >= ACTIVE_AUDIO_PEAK_THRESHOLD {
                                    ep.active_secs =
                                        (ep.active_secs + dt).min(SUSTAINED_AUDIO_TRIGGER_SECS + 1.0);
                                    let cooled_down = ep
                                        .last_trigger
                                        .map(|t| t.elapsed() >= ACTIVITY_TRIGGER_COOLDOWN)
                                        .unwrap_or(true);
                                    if ep.active_secs >= SUSTAINED_AUDIO_TRIGGER_SECS && cooled_down
                                    {
                                        ep.last_trigger = Some(Instant::now());
                                        ep.active_secs = 0.0;
                                        on_event(AudioMonitorEvent::AutoEnableOutput {
                                            id: ep.source_id.clone(),
                                            name: ep.name.clone(),
                                            reason: AutoEnableReason::AudioActivity,
                                        });
                                    }
                                } else {
                                    ep.active_secs =
                                        (ep.active_secs - dt * SILENCE_DECAY_FACTOR).max(0.0);
                                }
                            }
                            Err(_) => {
                                ep.active_secs = 0.0;
                                stale = true;
                            }
                        }
                    }
                    if stale {
                        watched = refresh_render_meters(&enumerator, watched);
                    }
                } else {
                    for ep in watched.values_mut() {
                        ep.active_secs = 0.0;
                    }
                }
            }
        }

        let _ = enumerator.UnregisterEndpointNotificationCallback(&client);
    }

    if com_inited {
        unsafe {
            CoUninitialize();
        }
    }
}

unsafe fn refresh_render_meters(
    enumerator: &IMMDeviceEnumerator,
    mut prev: HashMap<String, WatchedRenderEndpoint>,
) -> HashMap<String, WatchedRenderEndpoint> {
    let mut next = HashMap::new();
    let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
        return next;
    };
    let count = collection.GetCount().unwrap_or(0);
    for i in 0..count {
        let Ok(dev) = collection.Item(i) else {
            continue;
        };
        let Some(raw_id) = device_id(&dev) else {
            continue;
        };
        let Some(name) = device_friendly_name(&dev) else {
            continue;
        };
        let source_id = format!("render:{raw_id}");
        if let Ok(meter) = dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) {
            let (active_secs, last_trigger) = prev
                .remove(&source_id)
                .map(|old| (old.active_secs, old.last_trigger))
                .unwrap_or((0.0, None));
            next.insert(
                source_id.clone(),
                WatchedRenderEndpoint {
                    source_id,
                    name,
                    meter,
                    active_secs,
                    last_trigger,
                },
            );
        }
    }
    next
}

unsafe fn emit_current_default_render<F>(enumerator: &IMMDeviceEnumerator, on_event: &Arc<F>)
where
    F: Fn(AudioMonitorEvent) + Send + Sync + 'static,
{
    let Ok(dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
        return;
    };
    if let (Some(raw_id), Some(name)) = (device_id(&dev), device_friendly_name(&dev)) {
        on_event(AudioMonitorEvent::AutoEnableOutput {
            id: format!("render:{raw_id}"),
            name,
            reason: AutoEnableReason::WindowsDefault,
        });
    }
}

unsafe fn emit_render_by_raw_id<F>(
    enumerator: &IMMDeviceEnumerator,
    raw_id: &str,
    reason: AutoEnableReason,
    on_event: &Arc<F>,
) where
    F: Fn(AudioMonitorEvent) + Send + Sync + 'static,
{
    let wide: Vec<u16> = raw_id.encode_utf16().chain(Some(0)).collect();
    let Ok(dev): windows::core::Result<IMMDevice> = enumerator.GetDevice(PCWSTR(wide.as_ptr()))
    else {
        return;
    };
    if dev.GetState().ok() != Some(DEVICE_STATE_ACTIVE) {
        return;
    }
    if let Some(name) = device_friendly_name(&dev) {
        on_event(AudioMonitorEvent::AutoEnableOutput {
            id: format!("render:{raw_id}"),
            name,
            reason,
        });
    }
}
