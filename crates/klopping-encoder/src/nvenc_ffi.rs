//! The small part of NVIDIA's NVENC API (`nvEncodeAPI.h`, version 12.0) that Klopping uses,
//! loaded at run time from the graphics driver so the app still starts on other GPUs.
//!
//! Only the fields Klopping reads or writes are named; the rest of each struct is reserved
//! space that must be zero. Sizes are checked at compile time against the C header.
//!
//! Derived from nvEncodeAPI.h:
//!
//! Copyright (c) 2010-2022 NVIDIA Corporation
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy of this
//! software and associated documentation files (the "Software"), to deal in the Software
//! without restriction, including without limitation the rights to use, copy, modify, merge,
//! publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons
//! to whom the software is furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all copies or
//! substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
//! INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
//! PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE
//! FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
//! OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
//! DEALINGS IN THE SOFTWARE.

use klopping_core::{KloppingError, Result};
use std::ffi::c_void;
use std::sync::OnceLock;
use windows::core::{s, w, GUID};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

pub type Status = i32;
pub type Handle = *mut c_void;

const API_MAJOR: u32 = 12;
const API_MINOR: u32 = 0;
pub const API_VERSION: u32 = API_MAJOR | (API_MINOR << 24);

const fn struct_version(ver: u32) -> u32 {
    API_VERSION | (ver << 16) | (0x7 << 28)
}
const EXTENDED: u32 = 1 << 31;

pub const CAPS_PARAM_VER: u32 = struct_version(1);
pub const CREATE_BITSTREAM_BUFFER_VER: u32 = struct_version(1);
pub const RC_PARAMS_VER: u32 = struct_version(1);
pub const CONFIG_VER: u32 = struct_version(8) | EXTENDED;
pub const INITIALIZE_PARAMS_VER: u32 = struct_version(5) | EXTENDED;
pub const PRESET_CONFIG_VER: u32 = struct_version(4) | EXTENDED;
pub const PIC_PARAMS_VER: u32 = struct_version(6) | EXTENDED;
pub const LOCK_BITSTREAM_VER: u32 = struct_version(2);
pub const MAP_INPUT_RESOURCE_VER: u32 = struct_version(4);
pub const REGISTER_RESOURCE_VER: u32 = struct_version(4);
pub const SEQUENCE_PARAM_PAYLOAD_VER: u32 = struct_version(1);
pub const EVENT_PARAMS_VER: u32 = struct_version(1);
pub const OPEN_SESSION_EX_PARAMS_VER: u32 = struct_version(1);
const FUNCTION_LIST_VER: u32 = struct_version(2);

pub const RC_VBR: u32 = 1;
pub const TUNING_HIGH_QUALITY: u32 = 1;
pub const BUFFER_FORMAT_NV12: u32 = 1;
pub const DEVICE_TYPE_DIRECTX: u32 = 0;
pub const RESOURCE_TYPE_DIRECTX: u32 = 0;
pub const PIC_STRUCT_FRAME: u32 = 1;
pub const PIC_TYPE_IDR: u32 = 3;
pub const CAPS_WIDTH_MAX: u32 = 16;
pub const CAPS_HEIGHT_MAX: u32 = 17;
pub const CAPS_ASYNC_ENCODE_SUPPORT: u32 = 30;

pub const CODEC_H264: GUID = GUID::from_u128(0x6bc82762_4e63_4ca4_aa85_1e50f321f6bf);
pub const CODEC_HEVC: GUID = GUID::from_u128(0x790cdc88_4522_4d7b_9425_bda9975f7603);
pub const H264_PROFILE_HIGH: GUID = GUID::from_u128(0xe7cbc309_4f7a_4b89_af2a_d537c92be310);
pub const HEVC_PROFILE_MAIN: GUID = GUID::from_u128(0xb514c39a_b55b_40fa_878f_f1253b4dfdec);

/// Presets P1 (fastest) to P7 (slowest, best quality).
pub const PRESETS: [GUID; 7] = [
    GUID::from_u128(0xfc0a8d3e_45f8_4cf8_80c7_298871590ebf),
    GUID::from_u128(0xf581cfb8_88d6_4381_93f0_df13f9c27dab),
    GUID::from_u128(0x36850110_3a07_441f_94d5_3670631f91f6),
    GUID::from_u128(0x90a7b826_df06_4862_b9d2_cd6d73a08681),
    GUID::from_u128(0x21c6e6b4_297a_4cba_998f_b6cbde72ade3),
    GUID::from_u128(0x8e75c279_6299_4ab6_8302_0b215a335cf5),
    GUID::from_u128(0x84848c12_6f71_4c13_931b_53e283f57974),
];

/// Declares API structs with their C size, and lets them be created zeroed.
macro_rules! api_structs {
    ($($(#[$meta:meta])* struct $name:ident [$size:literal] { $($field:ident: $ty:ty,)* })*) => {$(
        $(#[$meta])*
        #[repr(C, align(8))]
        #[derive(Clone, Copy)]
        pub struct $name { $(pub $field: $ty,)* }
        const _: () = assert!(std::mem::size_of::<$name>() == $size);
        impl $name {
            #[allow(dead_code)]
            pub fn zeroed() -> Self {
                // SAFETY: only integers, GUIDs and raw pointers, all valid when zero.
                unsafe { std::mem::zeroed() }
            }
        }
    )*};
}

/// NV_ENC_RC_PARAMS. Embedded in `Config`, so it keeps its natural 4-byte alignment.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RcParams {
    pub version: u32,
    pub mode: u32,
    pub const_qp: [u32; 3],
    pub average_bitrate: u32,
    pub max_bitrate: u32,
    pub vbv_buffer_size: u32,
    pub vbv_initial_delay: u32,
    pub flags: u32,
    pub qp_limits: [u32; 9],
    pub layers: [u32; 5],
    pub qp_map_mode: u32,
    pub multi_pass: u32,
    pub reserved: [u32; 6],
}
const _: () = assert!(std::mem::size_of::<RcParams>() == 128);
const _: () = assert!(std::mem::offset_of!(RcParams, multi_pass) == 100);

pub const RC_FLAG_AQ: u32 = 1 << 3;
pub const RC_FLAG_LOOKAHEAD: u32 = 1 << 5;
pub const RC_FLAG_TEMPORAL_AQ: u32 = 1 << 8;

/// Word offsets inside `Config::codec` (NV_ENC_CONFIG_H264 / NV_ENC_CONFIG_HEVC).
pub struct CodecLayout {
    pub flags: usize,
    pub repeat_headers_bit: u32,
    pub idr_period: usize,
    pub vui: usize,
}
pub const H264_LAYOUT: CodecLayout = CodecLayout {
    flags: 0,
    repeat_headers_bit: 12,
    idr_period: 2,
    vui: 18,
};
pub const HEVC_LAYOUT: CodecLayout = CodecLayout {
    flags: 4,
    repeat_headers_bit: 7,
    idr_period: 5,
    vui: 16,
};

api_structs! {
    /// NV_ENC_CAPS_PARAM
    struct CapsParam [256] {
        version: u32,
        caps: u32,
        reserved: [u32; 62],
    }
    /// NV_ENC_CREATE_BITSTREAM_BUFFER
    struct CreateBitstreamBuffer [776] {
        version: u32,
        size: u32,
        memory_heap: u32,
        reserved: u32,
        bitstream_buffer: Handle,
        reserved1: [u64; 94],
    }
    /// NV_ENC_CONFIG
    struct Config [3584] {
        version: u32,
        profile: GUID,
        gop_length: u32,
        frame_interval_p: i32,
        mono_chrome: u32,
        frame_field_mode: u32,
        mv_precision: u32,
        rc: RcParams,
        codec: [u32; 448],
        reserved: [u64; 203],
    }
    /// NV_ENC_PRESET_CONFIG
    struct PresetConfig [5128] {
        version: u32,
        config: Config,
        reserved: [u64; 192],
    }
    /// NV_ENC_INITIALIZE_PARAMS
    struct InitializeParams [1808] {
        version: u32,
        codec: GUID,
        preset: GUID,
        width: u32,
        height: u32,
        dar_width: u32,
        dar_height: u32,
        frame_rate_num: u32,
        frame_rate_den: u32,
        enable_async: u32,
        enable_ptd: u32,
        flags: u32,
        private_size: u32,
        private_data: Handle,
        config: *mut Config,
        max_width: u32,
        max_height: u32,
        me_hints: [u32; 8],
        tuning: u32,
        buffer_format: u32,
        reserved: [u64; 208],
    }
    /// NV_ENC_PIC_PARAMS
    struct PicParams [3360] {
        version: u32,
        width: u32,
        height: u32,
        pitch: u32,
        flags: u32,
        frame_idx: u32,
        timestamp: u64,
        duration: u64,
        input: Handle,
        output: Handle,
        completion_event: Handle,
        buffer_format: u32,
        picture_struct: u32,
        picture_type: u32,
        codec_params: [u64; 194],
        reserved: [u64; 216],
    }
    /// NV_ENC_LOCK_BITSTREAM
    struct LockBitstream [1544] {
        version: u32,
        flags: u32,
        output: Handle,
        slice_offsets: *mut u32,
        frame_idx: u32,
        hw_status: u32,
        num_slices: u32,
        size: u32,
        timestamp: u64,
        duration: u64,
        data: *const u8,
        picture_type: u32,
        reserved: [u32; 369],
    }
    /// NV_ENC_MAP_INPUT_RESOURCE
    struct MapInputResource [1544] {
        version: u32,
        sub_resource: u32,
        input_resource: Handle,
        registered: Handle,
        mapped: Handle,
        mapped_format: u32,
        reserved: [u32; 377],
    }
    /// NV_ENC_REGISTER_RESOURCE
    struct RegisterResource [1536] {
        version: u32,
        resource_type: u32,
        width: u32,
        height: u32,
        pitch: u32,
        sub_resource: u32,
        resource: Handle,
        registered: Handle,
        buffer_format: u32,
        buffer_usage: u32,
        reserved: [u64; 186],
    }
    /// NV_ENC_SEQUENCE_PARAM_PAYLOAD
    struct SequenceParamPayload [1544] {
        version: u32,
        buffer_size: u32,
        sps_id: u32,
        pps_id: u32,
        buffer: Handle,
        written: *mut u32,
        reserved: [u64; 189],
    }
    /// NV_ENC_EVENT_PARAMS
    struct EventParams [1544] {
        version: u32,
        reserved: u32,
        event: Handle,
        reserved1: [u64; 191],
    }
    /// NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS
    struct OpenSessionExParams [1552] {
        version: u32,
        device_type: u32,
        device: Handle,
        reserved: Handle,
        api_version: u32,
        reserved1: [u32; 381],
    }
}

const _: () = {
    use std::mem::offset_of;
    assert!(offset_of!(Config, rc) == 40);
    assert!(offset_of!(Config, codec) == 168);
    assert!(offset_of!(PresetConfig, config) == 8);
    assert!(offset_of!(InitializeParams, enable_ptd) == 64);
    assert!(offset_of!(InitializeParams, config) == 88);
    assert!(offset_of!(InitializeParams, tuning) == 136);
    assert!(offset_of!(PicParams, timestamp) == 24);
    assert!(offset_of!(PicParams, input) == 40);
    assert!(offset_of!(PicParams, buffer_format) == 64);
    assert!(offset_of!(PicParams, codec_params) == 80);
    assert!(offset_of!(LockBitstream, size) == 36);
    assert!(offset_of!(LockBitstream, data) == 56);
    assert!(offset_of!(LockBitstream, picture_type) == 64);
    assert!(offset_of!(MapInputResource, mapped) == 24);
    assert!(offset_of!(RegisterResource, registered) == 32);
    assert!(offset_of!(OpenSessionExParams, api_version) == 24);
};

/// NV_ENCODE_API_FUNCTION_LIST: a table of function pointers in header order.
#[repr(C)]
struct FunctionList {
    version: u32,
    reserved: u32,
    table: [*const c_void; 318],
}
const _: () = assert!(std::mem::size_of::<FunctionList>() == 2552);

type WithHandle = unsafe extern "system" fn(Handle, Handle) -> Status;

/// The driver's encoder functions.
pub struct Api {
    pub get_caps: unsafe extern "system" fn(Handle, GUID, *mut CapsParam, *mut i32) -> Status,
    pub initialize: unsafe extern "system" fn(Handle, *mut InitializeParams) -> Status,
    pub create_bitstream: unsafe extern "system" fn(Handle, *mut CreateBitstreamBuffer) -> Status,
    pub destroy_bitstream: WithHandle,
    pub encode_picture: unsafe extern "system" fn(Handle, *mut PicParams) -> Status,
    pub lock_bitstream: unsafe extern "system" fn(Handle, *mut LockBitstream) -> Status,
    pub unlock_bitstream: WithHandle,
    pub get_sequence_params:
        unsafe extern "system" fn(Handle, *mut SequenceParamPayload) -> Status,
    pub register_event: unsafe extern "system" fn(Handle, *mut EventParams) -> Status,
    pub unregister_event: unsafe extern "system" fn(Handle, *mut EventParams) -> Status,
    pub map_input: unsafe extern "system" fn(Handle, *mut MapInputResource) -> Status,
    pub unmap_input: WithHandle,
    pub destroy_encoder: unsafe extern "system" fn(Handle) -> Status,
    pub open_session: unsafe extern "system" fn(*mut OpenSessionExParams, *mut Handle) -> Status,
    pub register_resource: unsafe extern "system" fn(Handle, *mut RegisterResource) -> Status,
    pub unregister_resource: WithHandle,
    pub get_preset_config:
        unsafe extern "system" fn(Handle, GUID, GUID, u32, *mut PresetConfig) -> Status,
}

type CreateInstance = unsafe extern "system" fn(*mut FunctionList) -> Status;

/// The driver library's entry point, or why it is unavailable. Loaded once per process.
fn create_instance() -> Result<CreateInstance> {
    static ENTRY: OnceLock<std::result::Result<CreateInstance, String>> = OnceLock::new();
    ENTRY
        .get_or_init(load)
        .clone()
        .map_err(KloppingError::Encoder)
}

fn load() -> std::result::Result<CreateInstance, String> {
    unsafe {
        // System32 only, so a DLL planted next to the app is never picked up.
        let lib = LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .map_err(|e| format!("NVIDIA encoder driver not found: {e}"))?;

        let max_version = GetProcAddress(lib, s!("NvEncodeAPIGetMaxSupportedVersion"))
            .ok_or("NVIDIA driver has no NvEncodeAPIGetMaxSupportedVersion")?;
        let max_version: unsafe extern "system" fn(*mut u32) -> Status =
            std::mem::transmute(max_version);
        // Reported as (major << 4) | minor.
        let mut supported = 0u32;
        let status = max_version(&mut supported);
        if status != 0 || supported < (API_MAJOR << 4 | API_MINOR) {
            return Err(format!(
                "NVIDIA driver is too old for direct encoding (supports API {}.{}, needs {API_MAJOR}.{API_MINOR})",
                supported >> 4,
                supported & 0xF
            ));
        }

        let create = GetProcAddress(lib, s!("NvEncodeAPICreateInstance"))
            .ok_or("NVIDIA driver has no NvEncodeAPICreateInstance")?;
        Ok(std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateInstance>(create))
    }
}

impl Api {
    /// A fresh API instance. Create one right before opening each session: the driver
    /// remembers the API version of the latest instance in the process, and rejects new
    /// sessions from ours once Media Foundation's NVIDIA encoder has made its own.
    #[allow(clippy::missing_transmute_annotations)] // the target type is the field's type
    pub fn new() -> Result<Self> {
        let create = create_instance()?;
        let missing = |i: usize| {
            KloppingError::Encoder(format!("NVIDIA encoder function {i} is missing"))
        };
        let mut list = FunctionList {
            version: FUNCTION_LIST_VER,
            reserved: 0,
            table: [std::ptr::null(); 318],
        };
        let status = unsafe { create(&mut list) };
        if status != 0 {
            return Err(KloppingError::Encoder(format!(
                "NvEncodeAPICreateInstance failed ({status})"
            )));
        }

        /// Entry `i` of the function table as the function type the field expects.
        macro_rules! entry {
            ($i:literal) => {{
                let ptr = list.table[$i];
                if ptr.is_null() {
                    return Err(missing($i));
                }
                // SAFETY: slot order and signatures follow the C header.
                unsafe { std::mem::transmute::<*const c_void, _>(ptr) }
            }};
        }
        Ok(Api {
            get_caps: entry!(7),
            initialize: entry!(11),
            create_bitstream: entry!(14),
            destroy_bitstream: entry!(15),
            encode_picture: entry!(16),
            lock_bitstream: entry!(17),
            unlock_bitstream: entry!(18),
            get_sequence_params: entry!(22),
            register_event: entry!(23),
            unregister_event: entry!(24),
            map_input: entry!(25),
            unmap_input: entry!(26),
            destroy_encoder: entry!(27),
            open_session: entry!(29),
            register_resource: entry!(30),
            unregister_resource: entry!(31),
            get_preset_config: entry!(39),
        })
    }
}
