//! AAC encoding for live recording that costs almost nothing while a track is silent.
//!
//! Every enabled device gets its own track, and most of them are silent most of the time.
//! Once the encoder has settled on silence it returns the same packet over and over, so that
//! packet is repeated here instead of running the encoder again.

use crate::mf_encoder::AacAudioEncoder;
use crate::replay_buffer::EncodedAudioPacket;
use crate::HNS_PER_SEC;
use bytes::Bytes;
use klopping_core::Result;
use std::collections::VecDeque;

/// Samples per channel in one AAC frame. Feeding the encoder whole frames keeps its internal
/// state on a frame boundary, so leaving frames out does not shift anything after them.
const FRAME_SAMPLES: usize = 1024;
const CHANNELS: usize = 2;
const SAMPLE_RATE: i64 = 48_000;
/// Silent frames the encoder must have seen before its output is repeated. Covers the frames
/// it still holds back and the overlap with the sound before the silence.
const SETTLE_FRAMES: u32 = 8;

pub struct LiveAacEncoder {
    encoder: AacAudioEncoder,
    /// Samples waiting for a whole frame.
    pending: Vec<i16>,
    /// Start times of frames whose packet has not come out yet.
    frame_pts: VecDeque<i64>,
    silent_frames: u32,
    last_packet: Bytes,
    /// The last two packets were identical.
    steady: bool,
    encoded_frames: u64,
}

impl LiveAacEncoder {
    pub fn new() -> Result<Self> {
        Ok(Self {
            encoder: AacAudioEncoder::new()?,
            pending: Vec::with_capacity(FRAME_SAMPLES * CHANNELS * 2),
            frame_pts: VecDeque::new(),
            silent_frames: 0,
            last_packet: Bytes::new(),
            steady: false,
            encoded_frames: 0,
        })
    }

    pub fn user_data(&self) -> &[u8] {
        self.encoder.user_data()
    }

    pub fn avg_bytes_per_sec(&self) -> u32 {
        self.encoder.avg_bytes_per_sec()
    }

    /// Frames that went through the real encoder, as opposed to repeated silence.
    pub fn encoded_frames(&self) -> u64 {
        self.encoded_frames
    }

    /// Add interleaved stereo samples starting at `pts_100ns`; returns the finished packets.
    pub fn encode_pcm_i16(&mut self, pcm: &[i16], pts_100ns: i64) -> Result<Vec<EncodedAudioPacket>> {
        let waiting = (self.pending.len() / CHANNELS) as i64;
        let first_pts = pts_100ns - waiting * HNS_PER_SEC / SAMPLE_RATE;
        self.pending.extend_from_slice(pcm);

        let mut packets = Vec::new();
        let mut done = 0;
        while self.pending.len() - done >= FRAME_SAMPLES * CHANNELS {
            let frame = done..done + FRAME_SAMPLES * CHANNELS;
            let pts = first_pts + (done / CHANNELS) as i64 * HNS_PER_SEC / SAMPLE_RATE;
            done = frame.end;
            if let Err(e) = self.encode_frame(frame, pts, &mut packets) {
                self.pending.drain(..done);
                return Err(e);
            }
        }
        self.pending.drain(..done);
        Ok(packets)
    }

    fn encode_frame(
        &mut self,
        frame: std::ops::Range<usize>,
        pts: i64,
        packets: &mut Vec<EncodedAudioPacket>,
    ) -> Result<()> {
        let pcm = &self.pending[frame];
        if pcm.iter().all(|s| *s == 0) {
            self.silent_frames = self.silent_frames.saturating_add(1);
        } else {
            self.silent_frames = 0;
        }

        if self.silent_frames > SETTLE_FRAMES && self.steady {
            self.frame_pts.push_back(pts);
            self.emit(self.last_packet.clone(), packets);
            return Ok(());
        }

        let encoded = self.encoder.encode_pcm_i16(pcm, pts)?;
        self.frame_pts.push_back(pts);
        self.encoded_frames += 1;
        for packet in encoded {
            self.steady = !packet.data.is_empty() && packet.data == self.last_packet;
            self.last_packet = packet.data.clone();
            self.emit(packet.data, packets);
        }
        Ok(())
    }

    /// Packets come out in the order their frames went in.
    fn emit(&mut self, data: Bytes, packets: &mut Vec<EncodedAudioPacket>) {
        if let Some(pts_100ns) = self.frame_pts.pop_front() {
            packets.push(EncodedAudioPacket {
                track_index: 0,
                pts_100ns,
                duration_100ns: FRAME_SAMPLES as i64 * HNS_PER_SEC / SAMPLE_RATE,
                data,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip_reader::{open_reader, sample_bytes};
    use windows::Win32::Media::MediaFoundation::{
        MFAudioFormat_PCM, MFCreateMediaType, MFMediaType_Audio, MF_MT_AUDIO_BITS_PER_SAMPLE,
        MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READERF_ENDOFSTREAM,
        MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    };

    const CHUNK: usize = 480;

    /// 1 s tone, 3 s silence, 1 s tone, in the 10 ms chunks the pipeline uses.
    fn chunks() -> Vec<Vec<i16>> {
        (0..500)
            .map(|c| {
                (0..CHUNK * CHANNELS)
                    .map(|i| {
                        let t = (c * CHUNK + i / CHANNELS) as f32;
                        let loud = !(100..400).contains(&c);
                        if loud { ((t * 0.06).sin() * 9_000.0) as i16 } else { 0 }
                    })
                    .collect()
            })
            .collect()
    }

    /// Decode packets with Windows' own AAC decoder, through a raw `.aac` (ADTS) file.
    fn decode(packets: &[EncodedAudioPacket], name: &str) -> Vec<i16> {
        let path = std::env::temp_dir().join(format!("klopping-aac-{}-{name}.aac", std::process::id()));
        let mut file = Vec::new();
        for p in packets {
            let len = p.data.len() + 7;
            // AAC-LC, 48 kHz, stereo, no checksum.
            file.extend([
                0xFF,
                0xF1,
                0x4C,
                0x80 | (len >> 11) as u8,
                (len >> 3) as u8,
                ((len & 7) << 5) as u8 | 0x1F,
                0xFC,
            ]);
            file.extend_from_slice(&p.data);
        }
        std::fs::write(&path, file).unwrap();

        let mut pcm = Vec::new();
        unsafe {
            let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            let reader = open_reader(&path).unwrap();
            let format = MFCreateMediaType().unwrap();
            format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
            format.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).unwrap();
            format.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).unwrap();
            reader.SetCurrentMediaType(stream, None, &format).unwrap();
            loop {
                let (mut flags, mut sample) = (0u32, None);
                reader
                    .ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))
                    .unwrap();
                if let Some(sample) = sample {
                    let bytes = sample_bytes(&sample).unwrap();
                    pcm.extend(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
            }
        }
        std::fs::remove_file(&path).ok();
        pcm
    }

    #[test]
    fn matches_the_plain_encoder_but_skips_silence() {
        let (Ok(mut plain), Ok(mut live)) = (AacAudioEncoder::new(), LiveAacEncoder::new()) else {
            return; // No AAC encoder on this machine.
        };
        let (mut want, mut got) = (Vec::new(), Vec::new());
        for (i, pcm) in chunks().iter().enumerate() {
            let pts = i as i64 * 100_000;
            want.extend(plain.encode_pcm_i16(pcm, pts).unwrap());
            got.extend(live.encode_pcm_i16(pcm, pts).unwrap());
        }

        assert!(want.len().abs_diff(got.len()) <= 1, "{} vs {}", want.len(), got.len());
        for (n, (w, g)) in want.iter().zip(&got).enumerate() {
            assert!((w.pts_100ns - g.pts_100ns).abs() <= 2, "packet {n}: {} vs {}", w.pts_100ns, g.pts_100ns);
            assert!((w.duration_100ns - g.duration_100ns).abs() <= 2, "packet {n} duration");
        }
        // Packets may differ in unused padding, so compare what a player would hear.
        let (want, got) = (decode(&want, "plain"), decode(&got, "live"));
        let samples = want.len().min(got.len());
        assert!(samples > 4 * 48_000 * CHANNELS, "decoded {samples} samples");
        let silence = 48_000 * CHANNELS * 3 / 2..48_000 * CHANNELS * 7 / 2;
        assert!(got[silence].iter().all(|s| s.abs() <= 1), "silence stays silent");
        let worst = (0..samples).map(|i| (want[i] as i32 - got[i] as i32).abs()).max().unwrap();
        assert!(worst <= 90, "differs by up to {worst} (the tone peaks at 9000)");
        // 3 s of silence is about 140 of the 234 frames.
        assert!(live.encoded_frames() < 115, "encoded {} frames", live.encoded_frames());
    }

    #[test]
    fn follows_a_jump_in_the_timeline() {
        let Ok(mut live) = LiveAacEncoder::new() else {
            return;
        };
        let silence = vec![0i16; CHUNK * CHANNELS];
        let mut last = i64::MIN;
        for i in 0..600i64 {
            let jump = if i >= 300 { 50_000_000 } else { 0 };
            for p in live.encode_pcm_i16(&silence, i * 100_000 + jump).unwrap() {
                assert!(p.pts_100ns > last, "timestamps keep increasing");
                last = p.pts_100ns;
            }
        }
        assert!((last - (599 * 100_000 + 50_000_000)).abs() < 1_000_000, "{last}");
    }
}
