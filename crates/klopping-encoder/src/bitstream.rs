//! Codec bitstream helpers shared by the MP4/MOV and MKV muxers.
//!
//! The encoder and replay buffer carry H.264/HEVC as Annex-B (start codes) and AV1 as a
//! low-overhead OBU stream. Containers want H.264/HEVC as length-prefixed NAL units with
//! the parameter sets in the track header, and AV1 samples without temporal delimiters.
//! Sizes can be computed without converting, so muxers can lay out a whole file before
//! writing a single payload byte.

use crate::replay_buffer::ReplaySnapshot;
use klopping_core::config::VideoCodec;
use klopping_core::{KloppingError, Result};
use std::io::Write;

// ---------------------------------------------------------------------------------------
// Annex-B (H.264 / HEVC)
// ---------------------------------------------------------------------------------------

/// Iterate the NAL units of an Annex-B buffer (start codes removed). Data without any start
/// code is returned as a single unit.
pub fn split_annexb_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0usize;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if i + 3 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, 4usize));
                i += 4;
                continue;
            } else if data[i + 2] == 1 {
                starts.push((i, 3usize));
                i += 3;
                continue;
            }
        }
        i += 1;
    }

    if starts.is_empty() {
        return if data.is_empty() { Vec::new() } else { vec![data] };
    }

    let mut nals = Vec::with_capacity(starts.len());
    for idx in 0..starts.len() {
        let (pos, sc_len) = starts[idx];
        let start = pos + sc_len;
        let end = if idx + 1 < starts.len() {
            starts[idx + 1].0
        } else {
            data.len()
        };
        if start < end {
            nals.push(&data[start..end]);
        }
    }
    nals
}

/// NAL units that belong in the sample entry / CodecPrivate (or are pure framing) and are
/// dropped from samples: parameter sets and access unit delimiters.
fn is_out_of_band_nal(nal: &[u8], codec: VideoCodec) -> bool {
    match codec {
        VideoCodec::H264 => matches!(nal[0] & 0x1F, 7..=9),
        VideoCodec::Hevc => matches!((nal[0] >> 1) & 0x3F, 32..=35),
        VideoCodec::Av1 => false,
    }
}

// ---------------------------------------------------------------------------------------
// AV1 OBUs
// ---------------------------------------------------------------------------------------

const OBU_SEQUENCE_HEADER: u8 = 1;
const OBU_TEMPORAL_DELIMITER: u8 = 2;
const OBU_PADDING: u8 = 15;

struct Obu<'a> {
    obu_type: u8,
    /// The whole OBU including its header and size field.
    raw: &'a [u8],
    /// Header bytes (1 or 2) without the size field.
    header: &'a [u8],
    payload: &'a [u8],
    has_size_field: bool,
}

fn read_leb128(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for i in 0..8 {
        let byte = *data.get(i)?;
        value |= ((byte & 0x7F) as u64) << (i * 7);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

fn write_leb128(dst: &mut Vec<u8>, mut value: u64) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        dst.push(byte);
        if value == 0 {
            break;
        }
    }
}

/// Split a low-overhead AV1 bitstream into OBUs. Parsing stops at the first malformed OBU.
fn split_obus(data: &[u8]) -> Vec<Obu<'_>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let h = data[pos];
        let obu_type = (h >> 3) & 0x0F;
        let has_ext = h & 0x04 != 0;
        let has_size_field = h & 0x02 != 0;
        let header_len = if has_ext { 2 } else { 1 };
        if pos + header_len > data.len() {
            break;
        }
        let header = &data[pos..pos + header_len];
        let (payload_start, payload_len) = if has_size_field {
            let Some((size, n)) = read_leb128(&data[pos + header_len..]) else {
                break;
            };
            (pos + header_len + n, size as usize)
        } else {
            (pos + header_len, data.len() - pos - header_len)
        };
        let Some(end) = payload_start.checked_add(payload_len) else {
            break;
        };
        if end > data.len() {
            break;
        }
        out.push(Obu {
            obu_type,
            raw: &data[pos..end],
            header,
            payload: &data[payload_start..end],
            has_size_field,
        });
        pos = end;
    }
    out
}

fn av1_keeps_obu(obu: &Obu<'_>) -> bool {
    !matches!(obu.obu_type, OBU_TEMPORAL_DELIMITER | OBU_PADDING)
}

// ---------------------------------------------------------------------------------------
// Sample conversion
// ---------------------------------------------------------------------------------------

/// Size of `data` once converted to a container sample by [`write_video_sample`].
pub fn video_sample_len(data: &[u8], codec: VideoCodec) -> usize {
    match codec {
        VideoCodec::H264 | VideoCodec::Hevc => split_annexb_nals(data)
            .into_iter()
            .filter(|nal| !nal.is_empty() && !is_out_of_band_nal(nal, codec))
            .map(|nal| 4 + nal.len())
            .sum(),
        VideoCodec::Av1 => {
            let obus = split_obus(data);
            if obus.is_empty() {
                return data.len();
            }
            obus.iter().filter(|o| av1_keeps_obu(o)).map(|o| o.raw.len()).sum()
        }
    }
}

/// Write `data` as a container sample: 4-byte length-prefixed NAL units without parameter
/// sets for H.264/HEVC, or the OBUs without temporal delimiters for AV1.
pub fn write_video_sample<W: Write>(w: &mut W, data: &[u8], codec: VideoCodec) -> Result<()> {
    match codec {
        VideoCodec::H264 | VideoCodec::Hevc => {
            for nal in split_annexb_nals(data) {
                if nal.is_empty() || is_out_of_band_nal(nal, codec) {
                    continue;
                }
                w.write_all(&(nal.len() as u32).to_be_bytes())?;
                w.write_all(nal)?;
            }
        }
        VideoCodec::Av1 => {
            let obus = split_obus(data);
            if obus.is_empty() {
                w.write_all(data)?;
            }
            for obu in obus.iter().filter(|o| av1_keeps_obu(o)) {
                w.write_all(obu.raw)?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Decoder configuration records
// ---------------------------------------------------------------------------------------

/// Bytes the codec configuration may be found in: the encoder's sequence header, then the
/// first few packets (keyframes carry the parameter sets in-band).
fn config_sources(snapshot: &ReplaySnapshot) -> impl Iterator<Item = &[u8]> {
    std::iter::once(snapshot.header.video_seq_header.as_slice()).chain(
        snapshot
            .video_packets
            .iter()
            .take(5)
            .map(|p| p.data.as_ref()),
    )
}

/// The decoder configuration record for the snapshot's codec: `avcC`, `hvcC` or `av1C`
/// payload. MP4 stores it as a box body, Matroska as CodecPrivate.
pub fn build_codec_config(snapshot: &ReplaySnapshot) -> Result<Vec<u8>> {
    match snapshot.header.codec {
        VideoCodec::H264 => build_avcc(snapshot),
        VideoCodec::Hevc => build_hvcc(snapshot),
        VideoCodec::Av1 => build_av1c(snapshot),
    }
}

fn push_unique(list: &mut Vec<Vec<u8>>, nal: &[u8]) {
    if !list.iter().any(|x| x.as_slice() == nal) {
        list.push(nal.to_vec());
    }
}

fn build_avcc(snapshot: &ReplaySnapshot) -> Result<Vec<u8>> {
    let mut sps_list: Vec<Vec<u8>> = Vec::new();
    let mut pps_list: Vec<Vec<u8>> = Vec::new();
    for buf in config_sources(snapshot) {
        for nal in split_annexb_nals(buf) {
            match nal.first().map(|b| b & 0x1F) {
                Some(7) => push_unique(&mut sps_list, nal),
                Some(8) => push_unique(&mut pps_list, nal),
                _ => {}
            }
        }
        if !sps_list.is_empty() && !pps_list.is_empty() {
            break;
        }
    }

    let Some(sps) = sps_list.first() else {
        return Err(KloppingError::Encoder(
            "Cannot build the H.264 decoder configuration: missing SPS".into(),
        ));
    };
    if sps.len() < 4 {
        return Err(KloppingError::Encoder("Invalid H.264 SPS length".into()));
    }

    let mut avcc = Vec::with_capacity(64);
    avcc.push(1); // configurationVersion
    avcc.push(sps[1]); // AVCProfileIndication
    avcc.push(sps[2]); // profile_compatibility
    avcc.push(sps[3]); // AVCLevelIndication
    avcc.push(0xFF); // 4-byte lengthSizeMinusOne = 3
    avcc.push(0xE0 | (sps_list.len().min(31) as u8));
    for s in sps_list.iter().take(31) {
        avcc.extend_from_slice(&(s.len() as u16).to_be_bytes());
        avcc.extend_from_slice(s);
    }
    avcc.push(pps_list.len().min(255) as u8);
    for p in pps_list.iter().take(255) {
        avcc.extend_from_slice(&(p.len() as u16).to_be_bytes());
        avcc.extend_from_slice(p);
    }
    Ok(avcc)
}

/// Remove emulation-prevention bytes (`00 00 03` -> `00 00`) from a NAL unit.
fn unescape_rbsp(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

fn build_hvcc(snapshot: &ReplaySnapshot) -> Result<Vec<u8>> {
    let mut vps_list: Vec<Vec<u8>> = Vec::new();
    let mut sps_list: Vec<Vec<u8>> = Vec::new();
    let mut pps_list: Vec<Vec<u8>> = Vec::new();
    for buf in config_sources(snapshot) {
        for nal in split_annexb_nals(buf) {
            match nal.first().map(|b| (b >> 1) & 0x3F) {
                Some(32) => push_unique(&mut vps_list, nal),
                Some(33) => push_unique(&mut sps_list, nal),
                Some(34) => push_unique(&mut pps_list, nal),
                _ => {}
            }
        }
        if !vps_list.is_empty() && !sps_list.is_empty() && !pps_list.is_empty() {
            break;
        }
    }

    // Profile/tier/level straight from the SPS when it is there: after the 2-byte NAL
    // header and one byte of SPS ids comes profile_tier_level, whose first 12 bytes are
    // byte-aligned (profile space/tier/idc, 32 compatibility flags, 48 constraint flags,
    // level). Defaults describe Main profile, level 5.1.
    let mut ptl: [u8; 12] = [0x01, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 153];
    if let Some(sps) = sps_list.first() {
        let rbsp = unescape_rbsp(sps);
        if rbsp.len() >= 15 {
            ptl.copy_from_slice(&rbsp[3..15]);
        }
    }

    // HEVCDecoderConfigurationRecord (ISO/IEC 14496-15)
    let mut hvcc = Vec::with_capacity(128);
    hvcc.push(1); // configurationVersion
    hvcc.extend_from_slice(&ptl[..11]); // profile byte, compatibility flags, constraint flags
    hvcc.push(ptl[11]); // general_level_idc
    hvcc.extend_from_slice(&0xF000u16.to_be_bytes()); // min_spatial_segmentation_idc
    hvcc.push(0xFC); // parallelismType
    hvcc.push(0xFD); // chromaFormat = 1 (4:2:0)
    hvcc.push(0xF8); // bitDepthLumaMinus8 = 0
    hvcc.push(0xF8); // bitDepthChromaMinus8 = 0
    hvcc.extend_from_slice(&0u16.to_be_bytes()); // avgFrameRate
    hvcc.push(0x0F); // constantFrameRate=0, numTemporalLayers=1, temporalIdNested=1, lengthSizeMinusOne=3

    let arrays: &[(u8, &[Vec<u8>])] = &[(32, &vps_list), (33, &sps_list), (34, &pps_list)];
    let num_arrays = arrays.iter().filter(|(_, list)| !list.is_empty()).count() as u8;
    hvcc.push(num_arrays);
    for (nal_type, list) in arrays {
        if list.is_empty() {
            continue;
        }
        hvcc.push(0x80 | nal_type); // array_completeness = 1
        hvcc.extend_from_slice(&(list.len() as u16).to_be_bytes());
        for nal in *list {
            hvcc.extend_from_slice(&(nal.len() as u16).to_be_bytes());
            hvcc.extend_from_slice(nal);
        }
    }
    Ok(hvcc)
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.pos / 8)?;
        let b = (byte >> (7 - (self.pos % 8))) & 1;
        self.pos += 1;
        Some(b as u32)
    }
    fn bits(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = (v << 1) | self.bit()?;
        }
        Some(v)
    }
    fn uvlc(&mut self) -> Option<u32> {
        let mut leading = 0;
        while self.bit()? == 0 {
            leading += 1;
            if leading >= 32 {
                return None;
            }
        }
        Some(self.bits(leading)? + ((1u32 << leading) - 1))
    }
}

/// The fields of an AV1 sequence header that go into `av1C`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Av1SeqInfo {
    profile: u8,
    level: u8,
    tier: u8,
    high_bitdepth: u8,
    twelve_bit: u8,
    monochrome: u8,
    subsampling_x: u8,
    subsampling_y: u8,
    chroma_sample_position: u8,
}

impl Default for Av1SeqInfo {
    /// Main profile, 8-bit 4:2:0: what the NV12 encode path produces.
    fn default() -> Self {
        Self {
            profile: 0,
            level: 13, // 5.1
            tier: 0,
            high_bitdepth: 0,
            twelve_bit: 0,
            monochrome: 0,
            subsampling_x: 1,
            subsampling_y: 1,
            chroma_sample_position: 0,
        }
    }
}

/// Parse a sequence_header_obu payload (AV1 spec 5.5). Returns `None` if it is truncated.
fn parse_av1_sequence_header(payload: &[u8]) -> Option<Av1SeqInfo> {
    let mut r = BitReader::new(payload);
    let mut info = Av1SeqInfo {
        profile: r.bits(3)? as u8,
        ..Default::default()
    };
    let _still_picture = r.bit()?;
    let reduced = r.bit()? == 1;
    let mut decoder_model_info_present = false;
    let mut buffer_delay_length = 0;
    if reduced {
        info.level = r.bits(5)? as u8;
        info.tier = 0;
    } else {
        let timing_info_present = r.bit()? == 1;
        if timing_info_present {
            r.bits(32)?; // num_units_in_display_tick
            r.bits(32)?; // time_scale
            if r.bit()? == 1 {
                r.uvlc()?; // num_ticks_per_picture_minus_1
            }
            decoder_model_info_present = r.bit()? == 1;
            if decoder_model_info_present {
                buffer_delay_length = r.bits(5)? + 1;
                r.bits(32)?; // num_units_in_decoding_tick
                r.bits(5)?; // buffer_removal_time_length_minus_1
                r.bits(5)?; // frame_presentation_time_length_minus_1
            }
        }
        let initial_display_delay_present = r.bit()? == 1;
        let op_count = r.bits(5)? + 1;
        for i in 0..op_count {
            r.bits(12)?; // operating_point_idc
            let level = r.bits(5)? as u8;
            let tier = if level > 7 { r.bit()? as u8 } else { 0 };
            if i == 0 {
                info.level = level;
                info.tier = tier;
            }
            if decoder_model_info_present && r.bit()? == 1 {
                r.bits(buffer_delay_length)?; // decoder_buffer_delay
                r.bits(buffer_delay_length)?; // encoder_buffer_delay
                r.bit()?; // low_delay_mode_flag
            }
            if initial_display_delay_present && r.bit()? == 1 {
                r.bits(4)?;
            }
        }
    }
    let width_bits = r.bits(4)? + 1;
    let height_bits = r.bits(4)? + 1;
    r.bits(width_bits)?;
    r.bits(height_bits)?;
    if !reduced && r.bit()? == 1 {
        // frame_id_numbers_present_flag
        r.bits(4)?;
        r.bits(3)?;
    }
    r.bits(3)?; // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter
    if !reduced {
        r.bits(4)?; // interintra, masked compound, warped motion, dual filter
        let enable_order_hint = r.bit()? == 1;
        if enable_order_hint {
            r.bits(2)?; // jnt_comp, ref_frame_mvs
        }
        let force_screen_content_tools = if r.bit()? == 1 { 2 } else { r.bit()? };
        if force_screen_content_tools > 0 && r.bit()? == 0 {
            r.bit()?; // seq_force_integer_mv
        }
        if enable_order_hint {
            r.bits(3)?;
        }
    }
    r.bits(3)?; // superres, cdef, restoration

    // color_config()
    info.high_bitdepth = r.bit()? as u8;
    if info.profile == 2 && info.high_bitdepth == 1 {
        info.twelve_bit = r.bit()? as u8;
    }
    info.monochrome = if info.profile == 1 { 0 } else { r.bit()? as u8 };
    let (mut cp, mut tc, mut mc) = (2, 2, 2);
    if r.bit()? == 1 {
        cp = r.bits(8)?;
        tc = r.bits(8)?;
        mc = r.bits(8)?;
    }
    if info.monochrome == 1 {
        info.subsampling_x = 1;
        info.subsampling_y = 1;
        info.chroma_sample_position = 0;
        return Some(info);
    }
    if cp == 1 && tc == 13 && mc == 0 {
        info.subsampling_x = 0;
        info.subsampling_y = 0;
        return Some(info);
    }
    r.bit()?; // color_range
    match info.profile {
        0 => {
            info.subsampling_x = 1;
            info.subsampling_y = 1;
        }
        1 => {
            info.subsampling_x = 0;
            info.subsampling_y = 0;
        }
        _ => {
            if info.twelve_bit == 1 {
                info.subsampling_x = r.bit()? as u8;
                info.subsampling_y = if info.subsampling_x == 1 { r.bit()? as u8 } else { 0 };
            } else {
                info.subsampling_x = 1;
                info.subsampling_y = 0;
            }
        }
    }
    if info.subsampling_x == 1 && info.subsampling_y == 1 {
        info.chroma_sample_position = r.bits(2)? as u8;
    }
    Some(info)
}

/// Find the sequence header OBU and return it re-encoded with a size field.
fn find_av1_sequence_header(snapshot: &ReplaySnapshot) -> Option<(Vec<u8>, Av1SeqInfo)> {
    for buf in config_sources(snapshot) {
        // Some encoders hand out a whole AV1CodecConfigurationRecord as the sequence header:
        // its config OBUs start after the 4-byte record header.
        let buf = if buf.len() > 4 && buf[0] == 0x81 { &buf[4..] } else { buf };
        for obu in split_obus(buf) {
            if obu.obu_type != OBU_SEQUENCE_HEADER {
                continue;
            }
            let info = parse_av1_sequence_header(obu.payload).unwrap_or_default();
            let raw = if obu.has_size_field {
                obu.raw.to_vec()
            } else {
                let mut v = Vec::with_capacity(obu.raw.len() + 4);
                v.push(obu.header[0] | 0x02);
                v.extend_from_slice(&obu.header[1..]);
                write_leb128(&mut v, obu.payload.len() as u64);
                v.extend_from_slice(obu.payload);
                v
            };
            return Some((raw, info));
        }
    }
    None
}

fn build_av1c(snapshot: &ReplaySnapshot) -> Result<Vec<u8>> {
    let (seq_obu, info) = find_av1_sequence_header(snapshot).ok_or_else(|| {
        KloppingError::Encoder("Cannot build the AV1 decoder configuration: no sequence header".into())
    })?;
    // AV1CodecConfigurationRecord (AV1 ISOBMFF binding, section 2.3)
    let mut av1c = Vec::with_capacity(4 + seq_obu.len());
    av1c.push(0x81); // marker = 1, version = 1
    av1c.push((info.profile << 5) | (info.level & 0x1F));
    av1c.push(
        (info.tier << 7)
            | (info.high_bitdepth << 6)
            | (info.twelve_bit << 5)
            | (info.monochrome << 4)
            | (info.subsampling_x << 3)
            | (info.subsampling_y << 2)
            | (info.chroma_sample_position & 0x03),
    );
    av1c.push(0); // no initial_presentation_delay
    av1c.extend_from_slice(&seq_obu);
    Ok(av1c)
}

/// Parameter sets / sequence header of a keyframe in the replay buffer's own format, used
/// when a clip read back from disk has none in its track header.
pub fn extract_sequence_header(data: &[u8], codec: VideoCodec) -> Vec<u8> {
    match codec {
        VideoCodec::H264 | VideoCodec::Hevc => {
            let mut out = Vec::new();
            for nal in split_annexb_nals(data) {
                let Some(&first) = nal.first() else { continue };
                let is_param_set = match codec {
                    VideoCodec::H264 => matches!(first & 0x1F, 7 | 8),
                    _ => matches!((first >> 1) & 0x3F, 32..=34),
                };
                if is_param_set {
                    out.extend_from_slice(&[0, 0, 0, 1]);
                    out.extend_from_slice(nal);
                }
            }
            out
        }
        VideoCodec::Av1 => split_obus(data)
            .into_iter()
            .find(|o| o.obu_type == OBU_SEQUENCE_HEADER)
            .map(|o| o.raw.to_vec())
            .unwrap_or_default(),
    }
}

/// Is this AV1 temporal unit a key frame? Used when an encoder does not flag clean points:
/// a temporal unit carrying a sequence header is a random access point in practice.
pub fn av1_has_sequence_header(data: &[u8]) -> bool {
    split_obus(data)
        .iter()
        .any(|o| o.obu_type == OBU_SEQUENCE_HEADER)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A real 1920x1080 8-bit 4:2:0 Main-profile sequence header OBU (level 4.0).
    pub(crate) fn sample_av1_sequence_header() -> Vec<u8> {
        // seq_profile=0, still=0, reduced=0, timing=0, initial_display_delay=0,
        // op_count-1=0, idc=0, level=8 (4.0), tier=0, frame_width_bits-1=10,
        // frame_height_bits-1=10, max_w-1=1919, max_h-1=1079, ... (bit-packed below).
        let mut bits: Vec<u8> = Vec::new();
        let mut push = |v: u32, n: u32| {
            for i in (0..n).rev() {
                bits.push(((v >> i) & 1) as u8);
            }
        };
        push(0, 3); // seq_profile
        push(0, 1); // still_picture
        push(0, 1); // reduced_still_picture_header
        push(0, 1); // timing_info_present_flag
        push(0, 1); // initial_display_delay_present_flag
        push(0, 5); // operating_points_cnt_minus_1
        push(0, 12); // operating_point_idc
        push(8, 5); // seq_level_idx (4.0)
        push(0, 1); // seq_tier
        push(10, 4); // frame_width_bits_minus_1
        push(10, 4); // frame_height_bits_minus_1
        push(1919, 11);
        push(1079, 11);
        push(0, 1); // frame_id_numbers_present_flag
        push(0, 3); // 128x128 sb, filter intra, intra edge
        push(0, 4); // interintra, masked, warped, dual filter
        push(1, 1); // enable_order_hint
        push(0, 2); // jnt_comp, ref_frame_mvs
        push(1, 1); // seq_choose_screen_content_tools -> 2
        push(1, 1); // seq_choose_integer_mv
        push(6, 3); // order_hint_bits_minus_1
        push(0, 3); // superres, cdef, restoration
        push(0, 1); // high_bitdepth
        push(0, 1); // mono_chrome
        push(1, 1); // color_description_present_flag
        push(1, 8); // BT.709 primaries
        push(1, 8); // BT.709 transfer
        push(1, 8); // BT.709 matrix
        push(0, 1); // color_range
        push(0, 2); // chroma_sample_position
        push(0, 1); // separate_uv_delta_q
        push(1, 1); // film_grain_params_present... trailing bit pattern
        while !bits.len().is_multiple_of(8) {
            bits.push(0);
        }
        let payload: Vec<u8> = bits
            .chunks(8)
            .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b))
            .collect();
        let mut obu = vec![(OBU_SEQUENCE_HEADER << 3) | 0x02];
        write_leb128(&mut obu, payload.len() as u64);
        obu.extend_from_slice(&payload);
        obu
    }

    #[test]
    fn parses_av1_sequence_header_fields() {
        let obu = sample_av1_sequence_header();
        let parsed = split_obus(&obu);
        assert_eq!(parsed.len(), 1);
        let info = parse_av1_sequence_header(parsed[0].payload).expect("parses");
        assert_eq!(info.profile, 0);
        assert_eq!(info.level, 8);
        assert_eq!(info.tier, 0);
        assert_eq!((info.subsampling_x, info.subsampling_y), (1, 1));
        assert_eq!(info.high_bitdepth, 0);
    }

    #[test]
    fn av1_samples_drop_temporal_delimiters() {
        let seq = sample_av1_sequence_header();
        let mut tu = vec![(OBU_TEMPORAL_DELIMITER << 3) | 0x02, 0];
        tu.extend_from_slice(&seq);
        tu.extend_from_slice(&[(6 << 3) | 0x02, 3, 0xAA, 0xBB, 0xCC]); // OBU_FRAME
        let mut out = Vec::new();
        write_video_sample(&mut out, &tu, VideoCodec::Av1).unwrap();
        assert_eq!(out.len(), video_sample_len(&tu, VideoCodec::Av1));
        assert_eq!(out.len(), tu.len() - 2);
        assert_eq!(&out[..seq.len()], &seq[..]);
        assert!(av1_has_sequence_header(&tu));
        assert_eq!(extract_sequence_header(&tu, VideoCodec::Av1), seq);
    }

    #[test]
    fn h264_samples_become_length_prefixed_without_parameter_sets() {
        let frame = [
            0, 0, 0, 1, 0x09, 0xF0, // AUD
            0, 0, 0, 1, 0x67, 1, 2, // SPS
            0, 0, 1, 0x68, 3, // PPS (3-byte start code)
            0, 0, 0, 1, 0x65, 9, 9, 9, // IDR slice
        ];
        let mut out = Vec::new();
        write_video_sample(&mut out, &frame, VideoCodec::H264).unwrap();
        assert_eq!(out, vec![0, 0, 0, 4, 0x65, 9, 9, 9]);
        assert_eq!(video_sample_len(&frame, VideoCodec::H264), out.len());
    }

    #[test]
    fn unescapes_emulation_prevention_bytes() {
        assert_eq!(unescape_rbsp(&[0, 0, 3, 1, 0, 0, 3, 0]), vec![0, 0, 1, 0, 0, 0]);
    }
}
