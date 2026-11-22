use crate::MIX_SAMPLE_RATE;

/// Converts raw WASAPI audio buffer bytes into interleaved stereo `f32` frames at 48 kHz.
pub struct StereoResampler {
    src_rate: u32,
    src_channels: usize,
    phase: f64,
    prev_l: f32,
    prev_r: f32,
}

impl StereoResampler {
    pub fn new(src_rate: u32, src_channels: u16) -> Self {
        Self {
            src_rate: src_rate.max(8_000),
            src_channels: (src_channels as usize).max(1),
            phase: 0.0,
            prev_l: 0.0,
            prev_r: 0.0,
        }
    }

    pub fn push_f32(&mut self, interleaved: &[f32], out_stereo_48k: &mut Vec<f32>) {
        let frames = interleaved.len() / self.src_channels;
        if frames == 0 {
            return;
        }

        // Fast path: already 48 kHz stereo
        if self.src_rate == MIX_SAMPLE_RATE && self.src_channels == 2 {
            out_stereo_48k.extend_from_slice(&interleaved[..frames * 2]);
            self.prev_l = interleaved[(frames - 1) * 2];
            self.prev_r = interleaved[(frames - 1) * 2 + 1];
            return;
        }

        // Downmix / upmix to stereo at source rate
        let mut stereo = Vec::with_capacity(frames * 2);
        for f in 0..frames {
            let base = f * self.src_channels;
            let (l, r) = match self.src_channels {
                1 => {
                    let m = interleaved[base];
                    (m, m)
                }
                2 => (interleaved[base], interleaved[base + 1]),
                n => {
                    // Fold surround channels gently into L/R
                    let mut l = interleaved[base];
                    let mut r = interleaved[base + 1];
                    if n >= 3 {
                        let center = interleaved[base + 2] * 0.707;
                        l += center;
                        r += center;
                    }
                    if n >= 6 {
                        l += interleaved[base + 4] * 0.5;
                        r += interleaved[base + 5] * 0.5;
                    }
                    (l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0))
                }
            };
            stereo.push(l);
            stereo.push(r);
        }

        if self.src_rate == MIX_SAMPLE_RATE {
            out_stereo_48k.extend_from_slice(&stereo);
            self.prev_l = stereo[(frames - 1) * 2];
            self.prev_r = stereo[(frames - 1) * 2 + 1];
            return;
        }

        // Linear interpolation resampling to 48 kHz
        let step = (self.src_rate as f64) / (MIX_SAMPLE_RATE as f64);
        let mut pos = self.phase;
        let max_pos = frames as f64;

        while pos < max_pos {
            let idx = pos.floor() as isize;
            let frac = (pos - (idx as f64)) as f32;

            let (l0, r0) = if idx < 0 {
                (self.prev_l, self.prev_r)
            } else {
                let i = (idx as usize).min(frames - 1);
                (stereo[i * 2], stereo[i * 2 + 1])
            };
            let i1 = ((idx + 1).max(0) as usize).min(frames - 1);
            let (l1, r1) = (stereo[i1 * 2], stereo[i1 * 2 + 1]);

            out_stereo_48k.push(l0 + (l1 - l0) * frac);
            out_stereo_48k.push(r0 + (r1 - r0) * frac);
            pos += step;
        }

        self.phase = pos - max_pos;
        self.prev_l = stereo[(frames - 1) * 2];
        self.prev_r = stereo[(frames - 1) * 2 + 1];
    }

    pub fn push_i16(&mut self, interleaved: &[i16], out_stereo_48k: &mut Vec<f32>) {
        let converted: Vec<f32> = interleaved.iter().map(|&s| (s as f32) / 32768.0).collect();
        self.push_f32(&converted, out_stereo_48k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_44100_mono_to_48000_stereo() {
        let mut r = StereoResampler::new(44_100, 1);
        let input = vec![0.5f32; 4_410]; // 100ms @ 44.1kHz mono
        let mut out = Vec::new();
        r.push_f32(&input, &mut out);
        let out_frames = out.len() / 2;
        assert!((4795..=4805).contains(&out_frames), "got {out_frames} frames");
        assert!((out[10] - 0.5).abs() < 1e-4);
        assert!((out[11] - 0.5).abs() < 1e-4);
    }
}
