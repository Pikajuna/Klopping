pub mod bitstream;
pub mod clip_reader;
pub mod live_audio;
pub mod mf_encoder;
pub mod mkv_writer;
pub mod mp4_writer;
pub mod nvenc;
mod nvenc_ffi;
pub mod replay_buffer;
pub mod share_export;
pub mod spill;
pub mod thumbnail;
pub mod video_encoder;

#[cfg(test)]
mod gpu_roundtrip_tests;

pub const HNS_PER_SEC: i64 = 10_000_000;

use klopping_core::config::VideoContainer;
use klopping_core::Result;
use replay_buffer::ReplaySnapshot;
use std::path::Path;

/// Write a GOP-aligned replay snapshot into the selected video container (MP4, MKV, or MOV)
/// with zero re-encoding, in a single pass.
pub fn write_replay_clip(
    snapshot: &ReplaySnapshot,
    output_path: &Path,
    container: VideoContainer,
) -> Result<()> {
    match container {
        VideoContainer::Mp4 => mp4_writer::write_replay_mp4(snapshot, output_path),
        VideoContainer::Mkv => mkv_writer::write_replay_mkv(snapshot, output_path),
        VideoContainer::Mov => mp4_writer::write_replay_mov(snapshot, output_path),
    }
}
