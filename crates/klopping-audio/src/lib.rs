pub mod device_capture;
pub mod enumerator;
pub mod mixer;
pub mod monitor;
pub mod process_loopback;
pub mod resampler;

pub const MIX_SAMPLE_RATE: u32 = 48_000;
pub const MIX_CHANNELS: u16 = 2;
pub const MIX_CHUNK_FRAMES: usize = 480; // 10ms @ 48kHz
