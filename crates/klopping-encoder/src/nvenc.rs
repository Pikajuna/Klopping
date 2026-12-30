//! H.264 / HEVC encoding straight through NVIDIA's encoder API.
//!
//! Media Foundation reaches the same hardware but ignores the speed setting, so the encoder
//! always runs at one fixed quality level and falls behind at high resolutions and
//! framerates. Here the preset is chosen from the pixel rate. Frames stay on the GPU.

use crate::nvenc_ffi::{self as ffi, Api, Handle, Status};
use crate::replay_buffer::EncodedVideoPacket;
use crate::HNS_PER_SEC;
use bytes::Bytes;
use klopping_core::config::VideoCodec;
use klopping_core::{KloppingError, Result};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// Frames handed to the encoder and not finished yet. One less than the scaler's ring of
/// output textures, so a texture is never overwritten while it is still being encoded.
const MAX_IN_FLIGHT: usize = 3;
/// Registered input textures kept before unused ones are released (a scaler rebuild replaces
/// all of them).
const MAX_REGISTERED: usize = 8;
/// How long a full encoder may accept nothing before it counts as dead.
const STALL_TIMEOUT: Duration = Duration::from_secs(2);
const NVIDIA_VENDOR_ID: u32 = 0x10DE;

/// Preset (1 = fastest, 7 = best quality) for `pixels_per_sec`. One encoder engine manages
/// very roughly 1700 Mpx/s at P1, 1250 at P3 and 550 at P5 (NVIDIA's published numbers), and
/// this aims for about half of that, leaving room for a stream or call on the same encoder.
pub fn preset_for(pixels_per_sec: u64) -> u32 {
    match pixels_per_sec / 1_000_000 {
        0..=130 => 5,     // up to 1080p60
        131..=320 => 4,   // up to 1080p144
        321..=620 => 3,   // up to 1440p144 / 4K60
        621..=1_000 => 2, // up to 4K120
        _ => 1,
    }
}

/// An output buffer and the event signalled when a frame has been written to it.
struct Slot {
    bitstream: Handle,
    event: HANDLE,
}

/// An input texture known to the encoder.
struct Input {
    /// Keeps the texture alive, so its address cannot be reused by another one.
    texture: ID3D11Texture2D,
    registered: Handle,
    mapped: Handle,
    /// Frames in flight that read this texture (a static screen repeats the same one).
    users: u32,
}

struct Pending {
    slot: usize,
    texture: *mut std::ffi::c_void,
}

pub struct NvencEncoder {
    api: Api,
    session: Handle,
    /// The session uses this device until it is destroyed.
    _device: ID3D11Device,
    width: u32,
    height: u32,
    fps: u32,
    name: String,
    seq_header: Vec<u8>,
    slots: Vec<Slot>,
    next_slot: usize,
    inputs: Vec<Input>,
    in_flight: VecDeque<Pending>,
    frame_idx: u32,
    stalled_since: Option<Instant>,
}

// Used by one thread at a time; the handles are not tied to the thread that created them.
unsafe impl Send for NvencEncoder {}

fn check(status: Status, what: &str) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(KloppingError::Encoder(format!("NVENC {what} failed (error {status})")))
    }
}

pub(crate) fn is_nvidia(device: &ID3D11Device) -> bool {
    let vendor = || unsafe {
        let dxgi: IDXGIDevice = device.cast().ok()?;
        dxgi.GetAdapter().ok()?.GetDesc().ok().map(|d| d.VendorId)
    };
    vendor() == Some(NVIDIA_VENDOR_ID)
}

impl NvencEncoder {
    pub fn new(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        codec: VideoCodec,
        keyframe_interval_secs: u32,
    ) -> Result<Self> {
        let preset = preset_for(width as u64 * height as u64 * fps as u64);
        Self::with_preset(
            device,
            width,
            height,
            fps,
            bitrate_bps,
            codec,
            keyframe_interval_secs,
            preset,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_preset(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        codec: VideoCodec,
        keyframe_interval_secs: u32,
        preset: u32,
    ) -> Result<Self> {
        let (codec_guid, profile, layout) = match codec {
            VideoCodec::H264 => (ffi::CODEC_H264, ffi::H264_PROFILE_HIGH, ffi::H264_LAYOUT),
            VideoCodec::Hevc => (ffi::CODEC_HEVC, ffi::HEVC_PROFILE_MAIN, ffi::HEVC_LAYOUT),
            VideoCodec::Av1 => {
                return Err(KloppingError::Encoder(
                    "Direct NVIDIA encoding covers H.264 and HEVC only".into(),
                ))
            }
        };
        if !is_nvidia(device) {
            return Err(KloppingError::Encoder("Capture is not on an NVIDIA GPU".into()));
        }
        let api = Api::new()?;
        let preset = preset.clamp(1, 7);

        let mut open = ffi::OpenSessionExParams::zeroed();
        open.version = ffi::OPEN_SESSION_EX_PARAMS_VER;
        open.device_type = ffi::DEVICE_TYPE_DIRECTX;
        open.device = device.as_raw();
        open.api_version = ffi::API_VERSION;
        let mut session: Handle = std::ptr::null_mut();
        let status = unsafe { (api.open_session)(&mut open, &mut session) };
        // From here on `Drop` cleans up, including a session whose opening failed halfway.
        let mut this = Self {
            api,
            session,
            _device: device.clone(),
            width,
            height,
            fps,
            name: format!("NVIDIA NVENC {} (P{preset})", codec.label()),
            seq_header: Vec::new(),
            slots: Vec::with_capacity(MAX_IN_FLIGHT),
            next_slot: 0,
            inputs: Vec::new(),
            in_flight: VecDeque::with_capacity(MAX_IN_FLIGHT),
            frame_idx: 0,
            stalled_since: None,
        };
        check(status, "session start")?;

        let (max_w, max_h) = (
            this.cap(codec_guid, ffi::CAPS_WIDTH_MAX)?,
            this.cap(codec_guid, ffi::CAPS_HEIGHT_MAX)?,
        );
        if width as i32 > max_w || height as i32 > max_h {
            return Err(KloppingError::Encoder(format!(
                "{} on this GPU is limited to {max_w}x{max_h}",
                codec.label()
            )));
        }
        if this.cap(codec_guid, ffi::CAPS_ASYNC_ENCODE_SUPPORT)? == 0 {
            return Err(KloppingError::Encoder("NVENC async mode is not supported".into()));
        }

        let preset_guid = ffi::PRESETS[preset as usize - 1];
        let mut preset_cfg = ffi::PresetConfig::zeroed();
        preset_cfg.version = ffi::PRESET_CONFIG_VER;
        preset_cfg.config.version = ffi::CONFIG_VER;
        preset_cfg.config.rc.version = ffi::RC_PARAMS_VER;
        check(
            unsafe {
                (this.api.get_preset_config)(
                    session,
                    codec_guid,
                    preset_guid,
                    ffi::TUNING_HIGH_QUALITY,
                    &mut preset_cfg,
                )
            },
            "preset query",
        )?;

        let gop = fps.max(15) * keyframe_interval_secs.clamp(1, 2);
        let mut config = preset_cfg.config;
        config.profile = profile;
        config.gop_length = gop;
        // No B-frames and no lookahead: every frame comes out as soon as it is encoded.
        config.frame_interval_p = 1;
        config.rc.mode = ffi::RC_VBR;
        config.rc.average_bitrate = bitrate_bps;
        config.rc.max_bitrate = (bitrate_bps as u64 * 3 / 2).min(u32::MAX as u64) as u32;
        config.rc.vbv_buffer_size = 0;
        config.rc.vbv_initial_delay = 0;
        config.rc.multi_pass = 0;
        config.rc.flags &= !(ffi::RC_FLAG_LOOKAHEAD | ffi::RC_FLAG_TEMPORAL_AQ);
        config.rc.flags |= ffi::RC_FLAG_AQ;
        config.codec[layout.idr_period] = gop;
        config.codec[layout.flags] |= 1 << layout.repeat_headers_bit;
        // BT.709, limited range, matching the scaler's colour conversion.
        let vui = &mut config.codec[layout.vui..];
        vui[2] = 1; // videoSignalTypePresentFlag
        vui[3] = 5; // videoFormat: unspecified
        vui[4] = 0; // videoFullRangeFlag
        vui[5] = 1; // colourDescriptionPresentFlag
        vui[6..9].fill(1); // primaries, transfer, matrix: BT.709

        let mut init = ffi::InitializeParams::zeroed();
        init.version = ffi::INITIALIZE_PARAMS_VER;
        init.codec = codec_guid;
        init.preset = preset_guid;
        init.width = width;
        init.height = height;
        init.dar_width = width;
        init.dar_height = height;
        init.frame_rate_num = fps;
        init.frame_rate_den = 1;
        init.enable_async = 1;
        init.enable_ptd = 1;
        init.config = &mut config;
        init.max_width = width;
        init.max_height = height;
        init.tuning = ffi::TUNING_HIGH_QUALITY;
        check(unsafe { (this.api.initialize)(session, &mut init) }, "setup")?;

        for _ in 0..MAX_IN_FLIGHT {
            this.add_slot()?;
        }
        this.seq_header = this.read_seq_header()?;
        tracing::info!("Initialized video encoder: {} ({width}x{height}@{fps})", this.name);
        Ok(this)
    }

    fn cap(&self, codec: windows::core::GUID, caps: u32) -> Result<i32> {
        let mut param = ffi::CapsParam::zeroed();
        param.version = ffi::CAPS_PARAM_VER;
        param.caps = caps;
        let mut value = 0;
        check(
            unsafe { (self.api.get_caps)(self.session, codec, &mut param, &mut value) },
            "capability query",
        )?;
        Ok(value)
    }

    fn add_slot(&mut self) -> Result<()> {
        unsafe {
            let event = CreateEventW(None, false, false, None)
                .map_err(|e| KloppingError::Encoder(format!("CreateEvent failed: {e}")))?;
            let mut params = event_params(event);
            let status = (self.api.register_event)(self.session, &mut params);
            if status != 0 {
                let _ = CloseHandle(event);
                return check(status, "event registration");
            }
            // Pushed before the buffer exists, so `Drop` releases the event either way.
            self.slots.push(Slot {
                bitstream: std::ptr::null_mut(),
                event,
            });
            let mut buffer = ffi::CreateBitstreamBuffer::zeroed();
            buffer.version = ffi::CREATE_BITSTREAM_BUFFER_VER;
            check(
                (self.api.create_bitstream)(self.session, &mut buffer),
                "output buffer creation",
            )?;
            if let Some(slot) = self.slots.last_mut() {
                slot.bitstream = buffer.bitstream_buffer;
            }
        }
        Ok(())
    }

    fn read_seq_header(&self) -> Result<Vec<u8>> {
        let mut data = vec![0u8; 1024];
        let mut written = 0u32;
        let mut payload = ffi::SequenceParamPayload::zeroed();
        payload.version = ffi::SEQUENCE_PARAM_PAYLOAD_VER;
        payload.buffer_size = data.len() as u32;
        payload.buffer = data.as_mut_ptr() as Handle;
        payload.written = &mut written;
        check(
            unsafe { (self.api.get_sequence_params)(self.session, &mut payload) },
            "header query",
        )?;
        data.truncate(written as usize);
        Ok(data)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn seq_header(&self) -> &[u8] {
        &self.seq_header
    }

    /// Collect every finished frame without blocking. Frames finish in order.
    fn collect(&mut self, produced: &mut Vec<EncodedVideoPacket>) -> Result<()> {
        while let Some(front) = self.in_flight.front() {
            let event = self.slots[front.slot].event;
            if unsafe { WaitForSingleObject(event, 0) } != WAIT_OBJECT_0 {
                break;
            }
            let packet = self.read_packet(front.slot);
            // Done with this frame even if reading it failed.
            if let Some(done) = self.in_flight.pop_front() {
                self.release_input(done.texture);
            }
            produced.push(packet?);
        }
        Ok(())
    }

    fn read_packet(&self, slot: usize) -> Result<EncodedVideoPacket> {
        let output = self.slots[slot].bitstream;
        let mut lock = ffi::LockBitstream::zeroed();
        lock.version = ffi::LOCK_BITSTREAM_VER;
        lock.output = output;
        unsafe {
            check((self.api.lock_bitstream)(self.session, &mut lock), "output read")?;
            let data = if lock.data.is_null() {
                Bytes::new()
            } else {
                Bytes::copy_from_slice(std::slice::from_raw_parts(lock.data, lock.size as usize))
            };
            let _ = (self.api.unlock_bitstream)(self.session, output);
            Ok(EncodedVideoPacket {
                pts_100ns: lock.timestamp as i64,
                duration_100ns: HNS_PER_SEC / self.fps.max(1) as i64,
                is_keyframe: lock.picture_type == ffi::PIC_TYPE_IDR,
                data,
            })
        }
    }

    /// Whether another frame can be handed over, waiting at most `max_wait`. Finished packets
    /// are appended to `produced` either way.
    pub fn poll_ready(
        &mut self,
        max_wait: Duration,
        produced: &mut Vec<EncodedVideoPacket>,
    ) -> Result<bool> {
        let started = Instant::now();
        loop {
            self.collect(produced)?;
            if self.in_flight.len() < self.slots.len() {
                self.stalled_since = None;
                return Ok(true);
            }
            let left = max_wait.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(Duration::from_micros(500)));
        }
        let since = *self.stalled_since.get_or_insert(started);
        if since.elapsed() >= STALL_TIMEOUT {
            self.stalled_since = None;
            return Err(KloppingError::Encoder("NVENC stopped accepting frames".into()));
        }
        Ok(false)
    }

    /// Start encoding `texture` and return the packets finished so far (usually earlier
    /// frames). The texture must stay unchanged until `MAX_IN_FLIGHT` more frames went in.
    pub fn encode_nv12_frame(
        &mut self,
        texture: &ID3D11Texture2D,
        pts_100ns: i64,
    ) -> Result<Vec<EncodedVideoPacket>> {
        let mut produced = Vec::new();
        if !self.poll_ready(STALL_TIMEOUT, &mut produced)? {
            return Err(KloppingError::Encoder("NVENC stopped accepting frames".into()));
        }
        let mapped = self.acquire_input(texture)?;
        let slot = self.next_slot;

        let mut pic = ffi::PicParams::zeroed();
        pic.version = ffi::PIC_PARAMS_VER;
        pic.width = self.width;
        pic.height = self.height;
        pic.pitch = self.width;
        pic.frame_idx = self.frame_idx;
        pic.timestamp = pts_100ns as u64;
        pic.duration = (HNS_PER_SEC / self.fps.max(1) as i64) as u64;
        pic.input = mapped;
        pic.output = self.slots[slot].bitstream;
        pic.completion_event = self.slots[slot].event.0;
        pic.buffer_format = ffi::BUFFER_FORMAT_NV12;
        pic.picture_struct = ffi::PIC_STRUCT_FRAME;
        let status = unsafe { (self.api.encode_picture)(self.session, &mut pic) };
        if let Err(e) = check(status, "encode") {
            self.release_input(texture.as_raw());
            return Err(e);
        }
        self.frame_idx = self.frame_idx.wrapping_add(1);
        self.next_slot = (slot + 1) % self.slots.len();
        self.in_flight.push_back(Pending {
            slot,
            texture: texture.as_raw(),
        });
        Ok(produced)
    }

    /// Register (first use) and map `texture` for reading by the encoder.
    fn acquire_input(&mut self, texture: &ID3D11Texture2D) -> Result<Handle> {
        let raw = texture.as_raw();
        let idx = match self.inputs.iter().position(|i| i.texture.as_raw() == raw) {
            Some(idx) => idx,
            None => {
                if self.inputs.len() >= MAX_REGISTERED {
                    let (api, session) = (&self.api, self.session);
                    self.inputs.retain(|i| {
                        if i.users == 0 {
                            unsafe { (api.unregister_resource)(session, i.registered) };
                        }
                        i.users > 0
                    });
                }
                let mut reg = ffi::RegisterResource::zeroed();
                reg.version = ffi::REGISTER_RESOURCE_VER;
                reg.resource_type = ffi::RESOURCE_TYPE_DIRECTX;
                reg.width = self.width;
                reg.height = self.height;
                reg.resource = raw;
                reg.buffer_format = ffi::BUFFER_FORMAT_NV12;
                check(
                    unsafe { (self.api.register_resource)(self.session, &mut reg) },
                    "texture registration",
                )?;
                self.inputs.push(Input {
                    texture: texture.clone(),
                    registered: reg.registered,
                    mapped: std::ptr::null_mut(),
                    users: 0,
                });
                self.inputs.len() - 1
            }
        };
        let input = &mut self.inputs[idx];
        if input.users == 0 {
            let mut map = ffi::MapInputResource::zeroed();
            map.version = ffi::MAP_INPUT_RESOURCE_VER;
            map.registered = input.registered;
            check(
                unsafe { (self.api.map_input)(self.session, &mut map) },
                "texture mapping",
            )?;
            input.mapped = map.mapped;
        }
        input.users += 1;
        Ok(input.mapped)
    }

    fn release_input(&mut self, texture: *mut std::ffi::c_void) {
        if let Some(input) = self.inputs.iter_mut().find(|i| i.texture.as_raw() == texture) {
            input.users = input.users.saturating_sub(1);
            if input.users == 0 {
                unsafe { (self.api.unmap_input)(self.session, input.mapped) };
                input.mapped = std::ptr::null_mut();
            }
        }
    }
}

fn event_params(event: HANDLE) -> ffi::EventParams {
    let mut params = ffi::EventParams::zeroed();
    params.version = ffi::EVENT_PARAMS_VER;
    params.event = event.0;
    params
}

impl Drop for NvencEncoder {
    fn drop(&mut self) {
        if self.session.is_null() {
            return;
        }
        unsafe {
            // Let the hardware finish with the buffers before they are released.
            for frame in &self.in_flight {
                WaitForSingleObject(self.slots[frame.slot].event, 500);
            }
            for input in &self.inputs {
                if input.users > 0 {
                    (self.api.unmap_input)(self.session, input.mapped);
                }
                (self.api.unregister_resource)(self.session, input.registered);
            }
            for slot in &self.slots {
                if !slot.bitstream.is_null() {
                    (self.api.destroy_bitstream)(self.session, slot.bitstream);
                }
                (self.api.unregister_event)(self.session, &mut event_params(slot.event));
            }
            (self.api.destroy_encoder)(self.session);
            for slot in &self.slots {
                let _ = CloseHandle(slot.event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_gets_faster_as_the_pixel_rate_grows() {
        let preset = |w: u64, h: u64, fps: u64| preset_for(w * h * fps);
        assert_eq!(preset(1920, 1080, 60), 5);
        assert_eq!(preset(1920, 1080, 144), 4);
        assert_eq!(preset(2560, 1440, 144), 3);
        assert_eq!(preset(3840, 2160, 60), 3);
        assert_eq!(preset(3840, 2160, 120), 2);
        assert_eq!(preset(3840, 2160, 144), 1);
        assert_eq!(preset(7680, 4320, 240), 1);
    }
}
