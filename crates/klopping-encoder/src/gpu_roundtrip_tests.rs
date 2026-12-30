//! End-to-end check on real hardware: GPU scale + hardware encode (H.264, HEVC, AV1 where
//! the machine has an encoder) -> replay buffer spilled to disk -> every container ->
//! Media Foundation decode. The decoded colour proves the muxed bitstream and its decoder
//! configuration are valid, not just the box layout.
//!
//! Skips itself (passing) on machines without a GPU or hardware encoder, such as CI.

use crate::mf_encoder::{hardware_encoder_available, AacAudioEncoder};
use crate::nvenc::{is_nvidia, NvencEncoder};
use crate::replay_buffer::{AudioTrackInfo, ReplayBuffer, StreamHeaderInfo};
use crate::video_encoder::{VideoEncoder, VideoEncoderSettings};
use crate::{clip_reader, thumbnail, write_replay_clip, HNS_PER_SEC};
use klopping_capture::d3d::{D3DContext, GpuScalerNv12};
use klopping_core::config::{VideoCodec, VideoContainer};

const W: u32 = 640;
const H: u32 = 360;
const FPS: u32 = 30;
/// Solid test colour, BGRA.
const COLOR: [u8; 4] = [40, 160, 220, 255];

#[test]
fn hardware_encode_mux_and_decode_roundtrip() {
    let Ok(d3d) = D3DContext::new() else {
        eprintln!("no D3D11 hardware device; skipping");
        return;
    };
    let tex = d3d.create_bgra_texture(W, H).expect("BGRA texture");
    let pixels: Vec<u8> = COLOR.iter().copied().cycle().take((W * H * 4) as usize).collect();
    unsafe {
        d3d.context
            .UpdateSubresource(&tex, 0, None, pixels.as_ptr() as *const _, W * 4, 0);
    }

    let root = std::env::temp_dir().join(format!("klopping-gpu-roundtrip-{}", std::process::id()));
    let mut tested = 0;

    // Direct NVENC (NVIDIA GPUs) and Media Foundation must both produce valid clips.
    for (direct, codec) in [
        (true, VideoCodec::H264),
        (true, VideoCodec::Hevc),
        (false, VideoCodec::H264),
        (false, VideoCodec::Hevc),
        (false, VideoCodec::Av1),
        // Again after Media Foundation used the driver, which must not lock this path out.
        (true, VideoCodec::H264),
    ] {
        if !hardware_encoder_available(codec) {
            eprintln!("{codec:?}: no hardware encoder; skipping");
            continue;
        }
        let mut scaler = GpuScalerNv12::new(&d3d, W, H, W, H, FPS).expect("scaler");
        let settings = VideoEncoderSettings {
            width: W,
            height: H,
            fps: FPS,
            bitrate_bps: 3_000_000,
            codec,
            keyframe_interval_secs: 1,
        };
        let mut enc = if direct {
            match NvencEncoder::new(&d3d.device, W, H, FPS, 3_000_000, codec, 1) {
                Ok(enc) => VideoEncoder::Nvenc(enc),
                Err(e) => {
                    assert!(!is_nvidia(&d3d.device), "{codec:?} direct NVENC: {e}");
                    eprintln!("{codec:?}: no direct NVENC ({e}); skipping");
                    continue;
                }
            }
        } else {
            VideoEncoder::media_foundation(&d3d.device, &d3d.context, &settings)
                .unwrap_or_else(|e| panic!("{codec:?} encoder: {e}"))
        };
        let dir = root.join(if direct { "nvenc" } else { "mf" });
        std::fs::create_dir_all(&dir).unwrap();
        let mut aac = AacAudioEncoder::new().expect("AAC");

        let rb = ReplayBuffer::new(30);
        rb.set_spill_dir(Some(dir.join("spill")));
        rb.configure(
            StreamHeaderInfo {
                width: W,
                height: H,
                fps: FPS,
                bitrate_bps: 3_000_000,
                codec,
                video_seq_header: enc.seq_header().to_vec(),
                audio_tracks: vec![AudioTrackInfo {
                    id: "master".into(),
                    name: "Mix".into(),
                    user_data: aac.user_data().to_vec(),
                    sample_rate: 48_000,
                    channels: 2,
                    avg_bytes_per_sec: aac.avg_bytes_per_sec(),
                }],
            },
            30,
        );

        let frame_dur = HNS_PER_SEC / FPS as i64;
        let silence = vec![0i16; 480 * 2];
        let mut audio_pts = 0i64;
        let mut last_nv12 = None;
        for i in 0..(FPS as i64 * 3) {
            // Same order as the live pipeline: wait for a free slot, then convert and encode.
            let mut ready_packets = Vec::new();
            let ready = enc
                .poll_ready(std::time::Duration::from_secs(1), &mut ready_packets)
                .expect("poll_ready");
            assert!(ready, "{codec:?}: no free encoder slot within a second");
            for pkt in ready_packets {
                rb.update_video_seq_header(enc.seq_header());
                rb.push_video(pkt);
            }
            // Every fourth frame repeats the previous texture, like a static screen does.
            let nv12 = match last_nv12.take() {
                Some(previous) if i % 4 == 3 => previous,
                _ => scaler.convert(&tex).expect("convert"),
            };
            last_nv12 = Some(nv12.clone());
            for pkt in enc.encode_nv12_frame(&nv12, i * frame_dur).expect("encode") {
                rb.update_video_seq_header(enc.seq_header());
                rb.push_video(pkt);
            }
            while audio_pts <= i * frame_dur {
                for pkt in aac.encode_pcm_i16(&silence, audio_pts).unwrap() {
                    rb.push_audio(pkt);
                }
                audio_pts += 100_000;
            }
            // Pace like the real pipeline so the async encoder keeps up.
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        let snap = rb.snapshot(Some(30)).expect("snapshot");
        assert!(snap.video_packets[0].is_keyframe, "{codec:?}: snapshot starts on a keyframe");
        assert!(snap.video_packets.len() > 30, "{codec:?}: got {} packets", snap.video_packets.len());
        if direct {
            assert!(!enc.seq_header().is_empty(), "{codec:?}: parameter sets known up front");
            for (n, pkt) in snap.video_packets.iter().enumerate() {
                assert_eq!(pkt.pts_100ns, n as i64 * frame_dur, "{codec:?}: every frame, in order");
                assert_eq!(pkt.is_keyframe, n % FPS as usize == 0, "{codec:?}: keyframe {n}");
            }
        }

        for container in [VideoContainer::Mp4, VideoContainer::Mkv, VideoContainer::Mov] {
            let path = dir.join(format!("{codec:?}.{}", container.extension()));
            write_replay_clip(&snap, &path, container)
                .unwrap_or_else(|e| panic!("{codec:?} {container:?} write: {e}"));
            let dur = clip_reader::probe_duration_secs(&path)
                .unwrap_or_else(|e| panic!("{codec:?} {container:?} probe: {e}"));
            assert!((1.5..=3.5).contains(&dur), "{codec:?} {container:?} duration {dur}");

            match thumbnail::decode_frame(&path, 0.5) {
                Ok(frame) => {
                    let center = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
                    let px = &frame.bgra[center..center + 3];
                    for (got, want) in px.iter().zip(COLOR) {
                        assert!(
                            (*got as i32 - want as i32).abs() <= 16,
                            "{codec:?} {container:?}: decoded {px:?}, expected {:?}",
                            &COLOR[..3]
                        );
                    }
                    let jpg = dir.join(format!("{codec:?}-{}.jpg", container.extension()));
                    thumbnail::generate_thumbnail(&path, &jpg, 320).expect("thumbnail");
                    assert!(std::fs::metadata(&jpg).unwrap().len() > 100);
                }
                // Decoding AV1 needs the "AV1 Video Extension" from the Microsoft Store; the
                // container checks above still ran.
                Err(e) if codec == VideoCodec::Av1 => {
                    eprintln!("AV1 decode unavailable on this machine ({e}); container checks only")
                }
                Err(e) => panic!("{codec:?} {container:?} decode: {e}"),
            }
        }

        let trimmed = dir.join(format!("{codec:?}-trim.mp4"));
        let mp4 = dir.join(format!("{codec:?}.mp4"));
        let written = clip_reader::trim_clip(&mp4, &trimmed, 1.0, 2.5, VideoContainer::Mp4)
            .unwrap_or_else(|e| panic!("{codec:?} trim: {e}"));
        assert!(written > 0.5, "{codec:?} trimmed {written}s");

        if codec == VideoCodec::H264 {
            // A 2-second part of the clip must fit 300 KB and still decode to the same colour.
            let shared = dir.join("shared.mp4");
            let limit = 300 * 1024;
            let mut last = 0.0;
            crate::share_export::export_for_sharing(&mp4, &shared, 0.5, 2.5, limit, &mut |p| last = p)
                .expect("share export");
            assert!(std::fs::metadata(&shared).unwrap().len() <= limit);
            assert_eq!(last, 1.0);
            let dur = clip_reader::probe_duration_secs(&shared).expect("probe shared");
            assert!((1.6..=2.4).contains(&dur), "shared duration {dur}");
            let frame = thumbnail::decode_frame(&shared, 0.5).expect("decode shared");
            let center = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
            for (got, want) in frame.bgra[center..center + 3].iter().zip(COLOR) {
                assert!((*got as i32 - want as i32).abs() <= 20, "shared colour {got} vs {want}");
            }
        }
        tested += 1;
    }

    std::fs::remove_dir_all(&root).ok();
    eprintln!("hardware round trip covered {tested} encoder(s)");
}
