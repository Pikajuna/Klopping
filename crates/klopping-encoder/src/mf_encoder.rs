use crate::replay_buffer::{EncodedAudioPacket, EncodedVideoPacket};
use crate::HNS_PER_SEC;
use bytes::Bytes;
use klopping_core::config::VideoCodec;
use klopping_core::{KloppingError, Result};
use windows::core::{Interface, GUID, VARIANT};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Media::MediaFoundation::{
    ICodecAPI, IMFActivate, IMFAttributes, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaEventGenerator,
    IMFMediaType, IMFSample, IMFTransform, MFAudioFormat_AAC, MFAudioFormat_PCM,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFStartup, MFTEnum2, MFTEnumEx, MEError, MFT_ENUM_ADAPTER_LUID,
    MFT_ENUM_FLAG, MF_EVENT_FLAG_NO_WAIT, MF_E_NO_EVENTS_AVAILABLE, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
    MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, MFNominalRange_16_235,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, MF_MT_AAC_PAYLOAD_TYPE,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_MPEG_SEQUENCE_HEADER,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_USER_DATA,
    MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
    MF_VERSION, MFSampleExtension_CleanPoint, MFMediaType_Audio, MFMediaType_Video,
    MFSTARTUP_FULL, MFT_CATEGORY_AUDIO_ENCODER, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_ENUM_FLAG_SYNCMFT, MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, METransformHaveOutput,
    METransformNeedInput,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

const CODECAPI_AVENC_COMMON_RATE_CONTROL_MODE: GUID =
    GUID::from_u128(0x1c0608e9_370c_4710_8a58_cb6181c42423);
const CODECAPI_AVENC_COMMON_MEAN_BITRATE: GUID =
    GUID::from_u128(0xf7222374_2144_4815_b550_a37f8e12ee52);
const CODECAPI_AVENC_COMMON_MAX_BITRATE: GUID =
    GUID::from_u128(0x9651eae4_39b9_4ebf_85ef_d7f444ec7465);
const CODECAPI_AVENC_COMMON_QUALITY: GUID =
    GUID::from_u128(0xfcbf57a3_7ea5_4b0c_9644_69b40c39c391);
const CODECAPI_AVENC_COMMON_QUALITY_VS_SPEED: GUID =
    GUID::from_u128(0x98332df8_03cd_476b_89fa_3f9e442dec9f);
const CODECAPI_AVENC_MPV_GOP_SIZE: GUID = GUID::from_u128(0x95f31b26_95a4_41aa_9303_246a7fc6eef1);
const CODECAPI_AVENC_MPV_DEFAULT_BPICTURE_COUNT: GUID =
    GUID::from_u128(0x8d390aac_dc5c_4200_b57f_814d04babab2);
const CODECAPI_AVENC_H264_CABAC_ENABLE: GUID =
    GUID::from_u128(0xee6cad62_d305_4248_a50e_e1b255f7caf8);
const CODECAPI_AV_LOW_LATENCY_MODE: GUID = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);

const E_AVENC_COMMON_RATE_CONTROL_PEAK_CONSTRAINED_VBR: u32 = 1;
const E_AVENC_H264_PROFILE_HIGH: u32 = 100;
const E_AVENC_HEVC_PROFILE_MAIN: u32 = 1;

pub fn init_media_foundation() -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)
            .map_err(|e| KloppingError::Encoder(format!("MFStartup failed: {e}")))?;
    }
    Ok(())
}

pub(crate) fn pack_u64(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

/// Media Foundation output subtype for `codec`.
fn codec_subtype(codec: VideoCodec) -> GUID {
    match codec {
        VideoCodec::H264 => MFVideoFormat_H264,
        VideoCodec::Hevc => MFVideoFormat_HEVC,
        VideoCodec::Av1 => MFVideoFormat_AV1,
    }
}

/// Whether a hardware encoder for `codec` is installed (any GPU). AV1 in particular needs a
/// recent GPU (NVIDIA RTX 40+, AMD RX 7000+, Intel Arc).
pub fn hardware_encoder_available(codec: VideoCodec) -> bool {
    if init_media_foundation().is_err() {
        return false;
    }
    let out_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: codec_subtype(codec),
    };
    let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER;
    let ok = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags,
            None,
            Some(&out_info),
            &mut activates_ptr,
            &mut count,
        )
    }
    .is_ok();
    if !activates_ptr.is_null() {
        unsafe {
            // Release every IMFActivate, then the array.
            let slice = std::slice::from_raw_parts_mut(activates_ptr, count as usize);
            for act in slice.iter_mut() {
                drop(act.take());
            }
            CoTaskMemFree(Some(activates_ptr as *const core::ffi::c_void));
        }
    }
    ok && count > 0
}

pub struct HardwareVideoEncoder {
    mft: IMFTransform,
    event_gen: Option<IMFMediaEventGenerator>,
    is_async: bool,
    uses_dxgi: bool,
    _dxgi_mgr: Option<IMFDXGIDeviceManager>,
    cpu_staging: Option<ID3D11Texture2D>,
    d3d_device: ID3D11Device,
    d3d_context: ID3D11DeviceContext,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_bps: u32,
    codec: VideoCodec,
    encoder_name: String,
    provides_samples: bool,
    output_buf_size: u32,
    seq_header: Vec<u8>,
    /// Async MFTs only: METransformNeedInput events received but not yet answered with
    /// ProcessInput. Each one is a slot the encoder has free for another frame.
    input_credits: u32,
    /// When `poll_ready` first found no free input slot, to tell a busy encoder from a dead one.
    starved_since: Option<std::time::Instant>,
}

unsafe impl Send for HardwareVideoEncoder {}

/// How long `encode_nv12_frame` waits for a backpressured async encoder to accept a frame
/// before reporting an error (which eventually triggers an encoder rebuild).
const ASYNC_INPUT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// LUID of the GPU that owns `device`, so the encoder can be picked from the same GPU.
fn adapter_luid(device: &ID3D11Device) -> Option<LUID> {
    unsafe {
        let dxgi: IDXGIDevice = device.cast().ok()?;
        let adapter = dxgi.GetAdapter().ok()?;
        adapter.GetDesc().ok().map(|d| d.AdapterLuid)
    }
}

impl HardwareVideoEncoder {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        d3d_device: &ID3D11Device,
        d3d_context: &ID3D11DeviceContext,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        codec: VideoCodec,
        keyframe_interval_secs: u32,
    ) -> Result<Self> {
        init_media_foundation()?;

        let subtype = codec_subtype(codec);

        let (mft, encoder_name, is_async) =
            Self::activate_encoder(subtype, codec, adapter_luid(d3d_device))?;

        let mut event_gen = None;
        if is_async {
            unsafe {
                let attrs = mft
                    .GetAttributes()
                    .map_err(|e| KloppingError::Encoder(format!("MFT GetAttributes: {e}")))?;
                let _ = attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
                let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
                event_gen = mft.cast::<IMFMediaEventGenerator>().ok();
            }
        }

        // Try binding DXGI Device Manager for zero-copy GPU NVENC encoding
        let mut dxgi_mgr = None;
        let mut uses_dxgi = false;
        unsafe {
            let mut token = 0u32;
            let mut mgr: Option<IMFDXGIDeviceManager> = None;
            if MFCreateDXGIDeviceManager(&mut token, &mut mgr).is_ok() {
                if let Some(m) = mgr {
                    if m.ResetDevice(d3d_device, token).is_ok() {
                        let ptr = m.as_raw() as usize;
                        if mft
                            .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, ptr)
                            .is_ok()
                        {
                            uses_dxgi = true;
                            dxgi_mgr = Some(m);
                        }
                    }
                }
            }
        }

        // Configure output compressed media type
        unsafe {
            let out_type: IMFMediaType = MFCreateMediaType()
                .map_err(|e| KloppingError::Encoder(format!("MFCreateMediaType out: {e}")))?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(map_mf)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &subtype).map_err(map_mf)?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps).map_err(map_mf)?;
            out_type
                .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(map_mf)?;
            out_type
                .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))
                .map_err(map_mf)?;
            out_type
                .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))
                .map_err(map_mf)?;
            out_type
                .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
                .map_err(map_mf)?;
            // AV1 encoders pick Main (8-bit 4:2:0) from the NV12 input on their own.
            let profile = match codec {
                VideoCodec::H264 => Some(E_AVENC_H264_PROFILE_HIGH),
                VideoCodec::Hevc => Some(E_AVENC_HEVC_PROFILE_MAIN),
                VideoCodec::Av1 => None,
            };
            if let Some(profile) = profile {
                let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, profile);
            }
            let _ = out_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
            let _ = out_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
            let _ = out_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
            let _ = out_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
            mft.SetOutputType(0, &out_type, 0)
                .map_err(|e| KloppingError::Encoder(format!("MFT SetOutputType failed: {e}")))?;

            // Configure input NV12 type with explicit BT.709 colorimetry
            let in_type: IMFMediaType = MFCreateMediaType()
                .map_err(|e| KloppingError::Encoder(format!("MFCreateMediaType in: {e}")))?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(map_mf)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(map_mf)?;
            in_type
                .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(map_mf)?;
            in_type
                .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))
                .map_err(map_mf)?;
            in_type
                .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))
                .map_err(map_mf)?;
            in_type
                .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
                .map_err(map_mf)?;
            let _ = in_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
            let _ = in_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
            let _ = in_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
            let _ = in_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
            mft.SetInputType(0, &in_type, 0)
                .map_err(|e| KloppingError::Encoder(format!("MFT SetInputType NV12 failed: {e}")))?;

            // Configure high-quality Peak-Constrained VBR so 2K/4K presets hold crisp detail
            if let Ok(codec_api) = mft.cast::<ICodecAPI>() {
                let gop_v = VARIANT::from(fps.max(15) * keyframe_interval_secs.clamp(1, 2));
                let _ = codec_api.SetValue(&CODECAPI_AVENC_MPV_GOP_SIZE, &gop_v);
                let rc_v = VARIANT::from(E_AVENC_COMMON_RATE_CONTROL_PEAK_CONSTRAINED_VBR);
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_RATE_CONTROL_MODE, &rc_v);
                let mean_br = VARIANT::from(bitrate_bps);
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_MEAN_BITRATE, &mean_br);
                let max_br = VARIANT::from(
                    ((bitrate_bps as u64) * 3 / 2).min(u32::MAX as u64) as u32,
                );
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_MAX_BITRATE, &max_br);
                let quality = VARIANT::from(90u32);
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_QUALITY, &quality);
                // Balanced preset. The slow presets (> 66) cost noticeably more encoder time
                // and, on Intel/AMD, run partly on the shader cores the game is using.
                let q_vs_s = VARIANT::from(50u32);
                let _ = codec_api.SetValue(&CODECAPI_AVENC_COMMON_QUALITY_VS_SPEED, &q_vs_s);
                let b_frames = VARIANT::from(0u32);
                let _ = codec_api.SetValue(&CODECAPI_AVENC_MPV_DEFAULT_BPICTURE_COUNT, &b_frames);
                if codec == VideoCodec::H264 {
                    let cabac = VARIANT::from(true);
                    let _ = codec_api.SetValue(&CODECAPI_AVENC_H264_CABAC_ENABLE, &cabac);
                }
                let low_lat = VARIANT::from(false);
                let _ = codec_api.SetValue(&CODECAPI_AV_LOW_LATENCY_MODE, &low_lat);
            }

            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        }

        let (provides_samples, output_buf_size) = unsafe {
            let info = mft.GetOutputStreamInfo(0).unwrap_or_default();
            let provides = (info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32)) != 0;
            (provides, info.cbSize.max(512 * 1024))
        };

        let seq_header = Self::read_seq_header(&mft);

        let cpu_staging = if !uses_dxgi {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut tex = None;
            unsafe {
                d3d_device
                    .CreateTexture2D(&desc, None, Some(&mut tex))
                    .map_err(|e| KloppingError::Encoder(format!("NV12 staging texture: {e}")))?;
            }
            tex
        } else {
            None
        };

        tracing::info!(
            "Initialized video encoder: {encoder_name} ({width}x{height}@{fps}, dxgi_zero_copy={uses_dxgi}, async={is_async})"
        );

        Ok(Self {
            mft,
            event_gen,
            is_async,
            uses_dxgi,
            _dxgi_mgr: dxgi_mgr,
            cpu_staging,
            d3d_device: d3d_device.clone(),
            d3d_context: d3d_context.clone(),
            width,
            height,
            fps,
            bitrate_bps,
            codec,
            encoder_name,
            provides_samples,
            output_buf_size,
            seq_header,
            input_credits: 0,
            starved_since: None,
        })
    }

    pub fn encoder_name(&self) -> &str {
        &self.encoder_name
    }

    pub fn seq_header(&self) -> &[u8] {
        &self.seq_header
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn codec(&self) -> VideoCodec {
        self.codec
    }

    fn activate_encoder(
        subtype: GUID,
        codec: VideoCodec,
        luid: Option<LUID>,
    ) -> Result<(IMFTransform, String, bool)> {
        let out_info = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: subtype,
        };
        let hw_flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER;

        // 1. A hardware encoder on the same GPU as the capture device. On laptops / multi-GPU
        //    systems the first hardware encoder can belong to the other GPU, which forces every
        //    frame across the PCIe bus (or onto the CPU path) and slows the game down.
        if let Some(luid) = luid {
            let attrs = unsafe {
                let mut attrs: Option<IMFAttributes> = None;
                MFCreateAttributes(&mut attrs, 1).ok().and(attrs)
            };
            if let Some(attrs) = attrs {
                let mut blob = [0u8; 8];
                blob[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
                blob[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
                if unsafe { attrs.SetBlob(&MFT_ENUM_ADAPTER_LUID, &blob) }.is_ok() {
                    if let Some(found) = Self::enum_and_activate(
                        hw_flags,
                        &out_info,
                        Some(&attrs),
                        "Hardware GPU encoder",
                    ) {
                        return Ok(found);
                    }
                }
            }
        }

        // 2. Any hardware encoder, then 3. the software encoder.
        let passes = [
            (hw_flags, "Hardware NVENC/GPU MFT"),
            (
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                "Windows Media Foundation Software MFT",
            ),
        ];
        for (flags, label) in passes {
            if let Some(found) = Self::enum_and_activate(flags, &out_info, None, label) {
                if flags == passes[1].0 {
                    tracing::warn!(
                        "No hardware video encoder available; using the CPU software encoder, which can slow games down"
                    );
                }
                return Ok(found);
            }
        }

        Err(KloppingError::Encoder(match codec {
            VideoCodec::Av1 => "No AV1 hardware encoder found. AV1 needs an NVIDIA RTX 40, AMD RX 7000 or Intel Arc GPU (or newer) with current drivers; pick H.264 or HEVC instead.".into(),
            _ => format!("No compatible Windows Media Foundation {} encoder found", codec.label()),
        }))
    }

    /// Enumerate encoders matching `flags` (and `attrs`, through MFTEnum2) and activate the
    /// first one that works.
    fn enum_and_activate(
        flags: MFT_ENUM_FLAG,
        out_info: &MFT_REGISTER_TYPE_INFO,
        attrs: Option<&IMFAttributes>,
        label: &str,
    ) -> Option<(IMFTransform, String, bool)> {
        let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        let enum_res = unsafe {
            match attrs {
                Some(a) => MFTEnum2(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    flags,
                    None,
                    Some(out_info),
                    a,
                    &mut activates_ptr,
                    &mut count,
                ),
                None => MFTEnumEx(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    flags,
                    None,
                    Some(out_info),
                    &mut activates_ptr,
                    &mut count,
                ),
            }
        };
        if enum_res.is_err() || activates_ptr.is_null() {
            return None;
        }

        let mut found = None;
        if count > 0 {
            // Take ownership of every entry so each IMFActivate is released.
            let slice = unsafe { std::slice::from_raw_parts_mut(activates_ptr, count as usize) };
            for act_opt in slice.iter_mut() {
                let Some(act) = act_opt.take() else { continue };
                if found.is_some() {
                    continue;
                }
                let Ok(mft) = (unsafe { act.ActivateObject::<IMFTransform>() }) else {
                    continue;
                };
                let friendly = unsafe {
                    act.GetStringLength(&MFT_FRIENDLY_NAME_Attribute)
                        .ok()
                        .and_then(|len| {
                            let mut buf = vec![0u16; (len as usize) + 1];
                            act.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut buf, None)
                                .ok()
                                .map(|_| {
                                    let nul =
                                        buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                                    String::from_utf16_lossy(&buf[..nul])
                                })
                        })
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| label.to_string())
                };
                let is_async = unsafe {
                    mft.GetAttributes()
                        .ok()
                        .and_then(|a| a.GetUINT32(&MF_TRANSFORM_ASYNC).ok())
                        .unwrap_or(0)
                        != 0
                };
                found = Some((mft, friendly, is_async));
            }
        }
        unsafe {
            CoTaskMemFree(Some(activates_ptr as *const core::ffi::c_void));
        }
        found
    }

    fn read_seq_header(mft: &IMFTransform) -> Vec<u8> {
        unsafe {
            if let Ok(ct) = mft.GetOutputCurrentType(0) {
                if let Ok(len) = ct.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                    if len > 0 {
                        let mut buf = vec![0u8; len as usize];
                        if ct.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut buf, None).is_ok() {
                            return buf;
                        }
                    }
                }
            }
        }
        Vec::new()
    }

    /// Whether the encoder can take another frame, waiting at most `max_wait` for a free slot.
    /// Finished packets are appended to `produced` either way. Live capture skips the frame on
    /// `false` instead of stalling, so an overloaded encoder costs single frames rather than
    /// long freezes. Errors when the encoder has accepted nothing for `ASYNC_INPUT_TIMEOUT`.
    pub fn poll_ready(
        &mut self,
        max_wait: std::time::Duration,
        produced: &mut Vec<EncodedVideoPacket>,
    ) -> Result<bool> {
        if !self.is_async {
            return Ok(true);
        }
        let Some(gen) = self.event_gen.clone() else {
            return Err(KloppingError::Encoder("Async MFT missing event generator".into()));
        };
        let frame_dur = HNS_PER_SEC / (self.fps.max(1) as i64);
        let started = std::time::Instant::now();
        loop {
            self.pump_async_events(&gen, frame_dur, produced)?;
            if self.input_credits > 0 {
                self.starved_since = None;
                return Ok(true);
            }
            let left = max_wait.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(std::time::Duration::from_millis(1)));
        }
        let since = *self.starved_since.get_or_insert(started);
        if since.elapsed() >= ASYNC_INPUT_TIMEOUT {
            self.starved_since = None;
            return Err(KloppingError::Encoder(
                "Hardware encoder stopped accepting frames".into(),
            ));
        }
        Ok(false)
    }

    pub fn encode_nv12_frame(
        &mut self,
        nv12_texture: &ID3D11Texture2D,
        pts_100ns: i64,
    ) -> Result<Vec<EncodedVideoPacket>> {
        let frame_dur = HNS_PER_SEC / (self.fps.max(1) as i64);
        let sample = self.build_input_sample(nv12_texture, pts_100ns, frame_dur)?;
        let mut produced = Vec::new();

        if self.is_async {
            let Some(gen) = self.event_gen.clone() else {
                return Err(KloppingError::Encoder("Async MFT missing event generator".into()));
            };
            // Pipelined: collect whatever finished since the last frame, hand this frame over
            // as soon as the encoder has a free input slot, and return without waiting for it
            // to be encoded. Its packet is collected on a later call. Waiting for every frame
            // to finish (the old behavior) stalled capture whenever the GPU was busy with a game.
            self.pump_async_events(&gen, frame_dur, &mut produced)?;
            if self.input_credits == 0 {
                let deadline = std::time::Instant::now() + ASYNC_INPUT_TIMEOUT;
                while self.input_credits == 0 {
                    if std::time::Instant::now() >= deadline {
                        return Err(KloppingError::Encoder(
                            "Hardware encoder stopped accepting frames".into(),
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    self.pump_async_events(&gen, frame_dur, &mut produced)?;
                }
            }
            unsafe {
                self.mft
                    .ProcessInput(0, &sample, 0)
                    .map_err(|e| KloppingError::Encoder(format!("Async ProcessInput: {e}")))?;
            }
            self.input_credits -= 1;
            self.pump_async_events(&gen, frame_dur, &mut produced)?;
        } else {
            unsafe {
                self.mft
                    .ProcessInput(0, &sample, 0)
                    .map_err(|e| KloppingError::Encoder(format!("Sync ProcessInput: {e}")))?;
            }
            while let Some(pkt) = self.pull_one_output(frame_dur)? {
                produced.push(pkt);
            }
        }

        if self.seq_header.is_empty() {
            self.seq_header = Self::read_seq_header(&self.mft);
        }

        Ok(produced)
    }

    /// Handle every event the async MFT has queued, without blocking: count input requests
    /// and pull finished packets.
    fn pump_async_events(
        &mut self,
        gen: &IMFMediaEventGenerator,
        frame_dur: i64,
        produced: &mut Vec<EncodedVideoPacket>,
    ) -> Result<()> {
        loop {
            let evt = match unsafe { gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(evt) => evt,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(KloppingError::Encoder(format!("Encoder GetEvent: {e}"))),
            };
            let evt_type = unsafe { evt.GetType().unwrap_or(0) };
            if evt_type == METransformNeedInput.0 as u32 {
                self.input_credits += 1;
            } else if evt_type == METransformHaveOutput.0 as u32 {
                if let Some(pkt) = self.pull_one_output(frame_dur)? {
                    produced.push(pkt);
                }
            } else if evt_type == MEError.0 as u32 {
                let status = unsafe { evt.GetStatus() }.unwrap_or_default();
                return Err(KloppingError::Encoder(format!(
                    "Hardware encoder reported an error: {status:?}"
                )));
            }
        }
    }

    fn build_input_sample(
        &self,
        nv12_texture: &ID3D11Texture2D,
        pts_100ns: i64,
        dur_100ns: i64,
    ) -> Result<IMFSample> {
        unsafe {
            let sample = MFCreateSample().map_err(map_mf)?;
            let buffer: IMFMediaBuffer = if self.uses_dxgi {
                MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, nv12_texture, 0, false)
                    .map_err(map_mf)?
            } else {
                let staging = self
                    .cpu_staging
                    .as_ref()
                    .ok_or_else(|| KloppingError::Encoder("Missing NV12 CPU staging".into()))?;
                self.d3d_context.CopyResource(staging, nv12_texture);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.d3d_context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .map_err(|e| KloppingError::Encoder(format!("Map NV12 staging: {e}")))?;

                let y_size = (self.width * self.height) as usize;
                let uv_size = y_size / 2;
                let total = y_size + uv_size;
                let buf = MFCreateMemoryBuffer(total as u32).map_err(map_mf)?;
                let mut dst_ptr = std::ptr::null_mut();
                buf.Lock(&mut dst_ptr, None, None).map_err(map_mf)?;

                let row_pitch = mapped.RowPitch as usize;
                let w = self.width as usize;
                let h = self.height as usize;
                let src_base = mapped.pData as *const u8;
                for row in 0..h {
                    std::ptr::copy_nonoverlapping(
                        src_base.add(row * row_pitch),
                        dst_ptr.add(row * w),
                        w,
                    );
                }
                let src_uv = src_base.add(h * row_pitch);
                let dst_uv = dst_ptr.add(y_size);
                for row in 0..(h / 2) {
                    std::ptr::copy_nonoverlapping(
                        src_uv.add(row * row_pitch),
                        dst_uv.add(row * w),
                        w,
                    );
                }

                buf.Unlock().map_err(map_mf)?;
                buf.SetCurrentLength(total as u32).map_err(map_mf)?;
                self.d3d_context.Unmap(staging, 0);
                buf
            };

            sample.AddBuffer(&buffer).map_err(map_mf)?;
            sample.SetSampleTime(pts_100ns).map_err(map_mf)?;
            sample.SetSampleDuration(dur_100ns).map_err(map_mf)?;
            let _ = &self.d3d_device;
            Ok(sample)
        }
    }

    fn pull_one_output(&mut self, fallback_dur: i64) -> Result<Option<EncodedVideoPacket>> {
        unsafe {
            let mut out_sample = None;
            if !self.provides_samples {
                let s = MFCreateSample().map_err(map_mf)?;
                let b = MFCreateMemoryBuffer(self.output_buf_size).map_err(map_mf)?;
                s.AddBuffer(&b).map_err(map_mf)?;
                out_sample = Some(s);
            }

            let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(out_sample),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0u32;

            let res = self.mft.ProcessOutput(0, &mut out_buf, &mut status);
            match res {
                Ok(()) => {
                    let sample_opt = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                    let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                    if let Some(sample) = sample_opt {
                        let pts = sample.GetSampleTime().unwrap_or(0);
                        let dur = sample.GetSampleDuration().unwrap_or(fallback_dur);
                        let mut is_keyframe = sample
                            .GetUINT32(&MFSampleExtension_CleanPoint)
                            .unwrap_or(0)
                            != 0;
                        let buf = sample.ConvertToContiguousBuffer().map_err(map_mf)?;
                        let mut ptr = std::ptr::null_mut();
                        let mut cur_len = 0u32;
                        buf.Lock(&mut ptr, None, Some(&mut cur_len)).map_err(map_mf)?;
                        let bytes = Bytes::copy_from_slice(std::slice::from_raw_parts(
                            ptr,
                            cur_len as usize,
                        ));
                        let _ = buf.Unlock();
                        // Some AV1 encoders leave clean points unflagged; a temporal unit that
                        // carries a sequence header is where they start a new key frame.
                        if !is_keyframe
                            && self.codec == VideoCodec::Av1
                            && crate::bitstream::av1_has_sequence_header(&bytes)
                        {
                            is_keyframe = true;
                        }
                        return Ok(Some(EncodedVideoPacket {
                            pts_100ns: pts,
                            duration_100ns: dur,
                            is_keyframe,
                            data: bytes,
                        }));
                    }
                    Ok(None)
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                    let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                    let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                    Ok(None)
                }
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                    let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                    if let Ok(new_type) = self.mft.GetOutputAvailableType(0, 0) {
                        let _ = new_type.SetUINT32(&MF_MT_AVG_BITRATE, self.bitrate_bps);
                        let _ = new_type
                            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(self.width, self.height));
                        let _ = new_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(self.fps, 1));
                        let _ = new_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1));
                        let _ = new_type
                            .SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
                        let _ = new_type
                            .SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
                        let _ = new_type
                            .SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
                        let _ = new_type
                            .SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
                        let _ = self.mft.SetOutputType(0, &new_type, 0);
                    }
                    self.seq_header = Self::read_seq_header(&self.mft);
                    Ok(None)
                }
                Err(e) => {
                    let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                    let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                    Err(KloppingError::Encoder(format!("Video ProcessOutput: {e}")))
                }
            }
        }
    }
}

impl Drop for HardwareVideoEncoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
    }
}

/// Windows Media Foundation AAC Audio Encoder (48 kHz Stereo -> 192 kbps AAC).
pub struct AacAudioEncoder {
    mft: IMFTransform,
    user_data: Vec<u8>,
    avg_bytes_per_sec: u32,
}

unsafe impl Send for AacAudioEncoder {}

impl AacAudioEncoder {
    pub fn new() -> Result<Self> {
        init_media_foundation()?;

        let out_info = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Audio,
            guidSubtype: MFAudioFormat_AAC,
        };
        let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;

        unsafe {
            MFTEnumEx(
                MFT_CATEGORY_AUDIO_ENCODER,
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                None,
                Some(&out_info),
                &mut activates_ptr,
                &mut count,
            )
            .map_err(|e| KloppingError::Encoder(format!("MFTEnumEx AAC failed: {e}")))?;

            if count == 0 || activates_ptr.is_null() {
                return Err(KloppingError::Encoder("Windows AAC encoder not found".into()));
            }
            let slice = std::slice::from_raw_parts(activates_ptr, count as usize);
            let mft = slice[0]
                .as_ref()
                .ok_or_else(|| KloppingError::Encoder("AAC activate None".into()))?
                .ActivateObject::<IMFTransform>()
                .map_err(map_mf)?;
            CoTaskMemFree(Some(activates_ptr as *const core::ffi::c_void));

            let avg_bytes_per_sec = 24_000u32; // 192 kbps

            // Input: 48kHz Stereo 16-bit PCM
            let in_type = MFCreateMediaType().map_err(map_mf)?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(map_mf)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).map_err(map_mf)?;
            in_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(map_mf)?;
            in_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000).map_err(map_mf)?;
            in_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2).map_err(map_mf)?;
            mft.SetInputType(0, &in_type, 0).map_err(map_mf)?;

            // Output: Raw AAC-LC frames
            let out_type = MFCreateMediaType().map_err(map_mf)?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(map_mf)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).map_err(map_mf)?;
            out_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(map_mf)?;
            out_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000).map_err(map_mf)?;
            out_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2).map_err(map_mf)?;
            out_type
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, avg_bytes_per_sec)
                .map_err(map_mf)?;
            out_type.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).map_err(map_mf)?;
            out_type
                .SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)
                .map_err(map_mf)?;
            mft.SetOutputType(0, &out_type, 0).map_err(map_mf)?;

            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);

            let mut user_data = Vec::new();
            if let Ok(ct) = mft.GetOutputCurrentType(0) {
                if let Ok(len) = ct.GetBlobSize(&MF_MT_USER_DATA) {
                    if len > 0 {
                        let mut buf = vec![0u8; len as usize];
                        if ct.GetBlob(&MF_MT_USER_DATA, &mut buf, None).is_ok() {
                            user_data = buf;
                        }
                    }
                }
            }

            Ok(Self {
                mft,
                user_data,
                avg_bytes_per_sec,
            })
        }
    }

    pub fn user_data(&self) -> &[u8] {
        &self.user_data
    }

    pub fn avg_bytes_per_sec(&self) -> u32 {
        self.avg_bytes_per_sec
    }

    pub fn encode_pcm_i16(
        &mut self,
        pcm_interleaved: &[i16],
        pts_100ns: i64,
    ) -> Result<Vec<EncodedAudioPacket>> {
        let frames = pcm_interleaved.len() / 2;
        if frames == 0 {
            return Ok(Vec::new());
        }
        let dur_100ns = ((frames as i64) * HNS_PER_SEC) / 48_000;
        let byte_len = pcm_interleaved.len() * 2;

        unsafe {
            let sample = MFCreateSample().map_err(map_mf)?;
            let buf = MFCreateMemoryBuffer(byte_len as u32).map_err(map_mf)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None).map_err(map_mf)?;
            std::ptr::copy_nonoverlapping(
                pcm_interleaved.as_ptr() as *const u8,
                ptr,
                byte_len,
            );
            buf.Unlock().map_err(map_mf)?;
            buf.SetCurrentLength(byte_len as u32).map_err(map_mf)?;
            sample.AddBuffer(&buf).map_err(map_mf)?;
            sample.SetSampleTime(pts_100ns).map_err(map_mf)?;
            sample.SetSampleDuration(dur_100ns).map_err(map_mf)?;

            self.mft.ProcessInput(0, &sample, 0).map_err(map_mf)?;

            let mut packets = Vec::new();
            loop {
                let out_s = MFCreateSample().map_err(map_mf)?;
                let out_b = MFCreateMemoryBuffer(8192).map_err(map_mf)?;
                out_s.AddBuffer(&out_b).map_err(map_mf)?;

                let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(Some(out_s)),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                }];
                let mut status = 0u32;

                match self.mft.ProcessOutput(0, &mut out_buf, &mut status) {
                    Ok(()) => {
                        let s_opt = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                        if let Some(s) = s_opt {
                            let p = s.GetSampleTime().unwrap_or(pts_100ns);
                            let d = s.GetSampleDuration().unwrap_or(213_333);
                            let cb = s.ConvertToContiguousBuffer().map_err(map_mf)?;
                            let mut dptr = std::ptr::null_mut();
                            let mut dlen = 0u32;
                            cb.Lock(&mut dptr, None, Some(&mut dlen)).map_err(map_mf)?;
                            let data = Bytes::copy_from_slice(std::slice::from_raw_parts(
                                dptr,
                                dlen as usize,
                            ));
                            let _ = cb.Unlock();
                            packets.push(EncodedAudioPacket {
                                track_index: 0,
                                pts_100ns: p,
                                duration_100ns: d,
                                data,
                            });
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                        break;
                    }
                    Err(e) => {
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                        return Err(KloppingError::Encoder(format!("AAC ProcessOutput: {e}")));
                    }
                }
            }
            Ok(packets)
        }
    }

    /// Flush any buffered PCM frames from the AAC encoder at end of stream.
    pub fn drain(&mut self) -> Result<Vec<EncodedAudioPacket>> {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);

            let mut packets = Vec::new();
            loop {
                let out_s = MFCreateSample().map_err(map_mf)?;
                let out_b = MFCreateMemoryBuffer(8192).map_err(map_mf)?;
                out_s.AddBuffer(&out_b).map_err(map_mf)?;

                let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(Some(out_s)),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                }];
                let mut status = 0u32;

                match self.mft.ProcessOutput(0, &mut out_buf, &mut status) {
                    Ok(()) => {
                        let s_opt = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                        if let Some(s) = s_opt {
                            let p = s.GetSampleTime().unwrap_or(0);
                            let d = s.GetSampleDuration().unwrap_or(213_333);
                            let cb = s.ConvertToContiguousBuffer().map_err(map_mf)?;
                            let mut dptr = std::ptr::null_mut();
                            let mut dlen = 0u32;
                            cb.Lock(&mut dptr, None, Some(&mut dlen)).map_err(map_mf)?;
                            let data = Bytes::copy_from_slice(std::slice::from_raw_parts(
                                dptr,
                                dlen as usize,
                            ));
                            let _ = cb.Unlock();
                            if !data.is_empty() {
                                packets.push(EncodedAudioPacket {
                                    track_index: 0,
                                    pts_100ns: p,
                                    duration_100ns: d,
                                    data,
                                });
                            }
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                        break;
                    }
                    Err(e) => {
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pSample);
                        let _ = std::mem::ManuallyDrop::take(&mut out_buf[0].pEvents);
                        return Err(KloppingError::Encoder(format!("AAC Drain ProcessOutput: {e}")));
                    }
                }
            }
            Ok(packets)
        }
    }
}

fn map_mf(e: windows::core::Error) -> KloppingError {
    KloppingError::Encoder(format!("Media Foundation error: {e}"))
}
