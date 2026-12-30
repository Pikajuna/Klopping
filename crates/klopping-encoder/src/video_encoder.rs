//! The video encoder used for recording: NVIDIA's API directly where possible, otherwise the
//! hardware encoder Windows offers through Media Foundation (AMD, Intel, AV1, old drivers).

use crate::mf_encoder::HardwareVideoEncoder;
use crate::nvenc::NvencEncoder;
use crate::replay_buffer::EncodedVideoPacket;
use klopping_core::config::VideoCodec;
use klopping_core::Result;
use std::time::Duration;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};

#[derive(Debug, Clone, Copy)]
pub struct VideoEncoderSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_bps: u32,
    pub codec: VideoCodec,
    pub keyframe_interval_secs: u32,
}

pub enum VideoEncoder {
    Nvenc(NvencEncoder),
    MediaFoundation(HardwareVideoEncoder),
}

impl VideoEncoder {
    /// The best encoder for `settings`: direct NVENC, or Media Foundation when that is not
    /// available for any reason.
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        settings: &VideoEncoderSettings,
    ) -> Result<Self> {
        let s = settings;
        match NvencEncoder::new(
            device,
            s.width,
            s.height,
            s.fps,
            s.bitrate_bps,
            s.codec,
            s.keyframe_interval_secs,
        ) {
            Ok(enc) => Ok(Self::Nvenc(enc)),
            Err(e) => {
                tracing::info!("Direct NVIDIA encoding not used ({e}); using Media Foundation");
                Self::media_foundation(device, context, settings)
            }
        }
    }

    pub fn media_foundation(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        settings: &VideoEncoderSettings,
    ) -> Result<Self> {
        let s = settings;
        HardwareVideoEncoder::new(
            device,
            context,
            s.width,
            s.height,
            s.fps,
            s.bitrate_bps,
            s.codec,
            s.keyframe_interval_secs,
        )
        .map(Self::MediaFoundation)
    }

    /// A new encoder after `self` kept failing. A failing direct encoder is replaced by Media
    /// Foundation, so a driver problem cannot stop recording for good.
    pub fn replacement(
        &self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        settings: &VideoEncoderSettings,
    ) -> Result<Self> {
        match self {
            Self::Nvenc(_) => Self::media_foundation(device, context, settings),
            Self::MediaFoundation(_) => Self::new(device, context, settings),
        }
    }

    pub fn encoder_name(&self) -> &str {
        match self {
            Self::Nvenc(e) => e.name(),
            Self::MediaFoundation(e) => e.encoder_name(),
        }
    }

    pub fn seq_header(&self) -> &[u8] {
        match self {
            Self::Nvenc(e) => e.seq_header(),
            Self::MediaFoundation(e) => e.seq_header(),
        }
    }

    /// Whether another frame can be handed over, waiting at most `max_wait` for a free slot.
    /// Finished packets are appended to `produced` either way. Live capture skips the frame
    /// on `false` instead of stalling, so an overloaded encoder costs single frames rather
    /// than long freezes.
    pub fn poll_ready(
        &mut self,
        max_wait: Duration,
        produced: &mut Vec<EncodedVideoPacket>,
    ) -> Result<bool> {
        match self {
            Self::Nvenc(e) => e.poll_ready(max_wait, produced),
            Self::MediaFoundation(e) => e.poll_ready(max_wait, produced),
        }
    }

    pub fn encode_nv12_frame(
        &mut self,
        texture: &ID3D11Texture2D,
        pts_100ns: i64,
    ) -> Result<Vec<EncodedVideoPacket>> {
        match self {
            Self::Nvenc(e) => e.encode_nv12_frame(texture, pts_100ns),
            Self::MediaFoundation(e) => e.encode_nv12_frame(texture, pts_100ns),
        }
    }
}
