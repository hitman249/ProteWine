//! Разбор H.264 Annex-B: SPS/PPS и заголовок slice.
//!
//! Нужен для передачи параметров системному VA-API декодеру (он не разбирает
//! поток за нас), а также для контроля профиля/разрешения. NVDEC разбирает
//! Annex-B сам, но получает те же проверенные Access Unit.

use crate::streaming::rtp::{h264_nal_type, split_annexb};

pub const NAL_SLICE: u8 = 1;
pub const NAL_IDR: u8 = 5;
pub const NAL_SEI: u8 = 6;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;
pub const NAL_AUD: u8 = 9;

/// SPS H.264 (8-bit 4:2:0 — обязательный базовый профиль стриминга).
#[derive(Debug, Clone)]
pub struct Sps {
    pub profile_idc: u8,
    pub constraint_flags: u8,
    pub level_idc: u8,
    pub sps_id: u32,
    pub chroma_format_idc: u32,
    pub separate_colour_plane: bool,
    pub bit_depth_luma_minus8: u32,
    pub bit_depth_chroma_minus8: u32,
    pub log2_max_frame_num_minus4: u32,
    pub pic_order_cnt_type: u32,
    pub log2_max_pic_order_cnt_lsb_minus4: u32,
    pub delta_pic_order_always_zero_flag: bool,
    pub max_num_ref_frames: u32,
    pub pic_width_in_mbs_minus1: u32,
    pub pic_height_in_map_units_minus1: u32,
    pub frame_mbs_only_flag: bool,
    pub mb_adaptive_frame_field_flag: bool,
    pub direct_8x8_inference_flag: bool,
    pub crop_left: u32,
    pub crop_right: u32,
    pub crop_top: u32,
    pub crop_bottom: u32,
    pub width: u32,
    pub height: u32,
    pub raw_annexb: Vec<u8>,
}

impl Sps {
    pub fn mb_width(&self) -> u32 {
        self.pic_width_in_mbs_minus1 + 1
    }

    pub fn mb_height(&self) -> u32 {
        (self.pic_height_in_map_units_minus1 + 1) * if self.frame_mbs_only_flag { 1 } else { 2 }
    }

    pub fn log2_max_frame_num(&self) -> u32 {
        self.log2_max_frame_num_minus4 + 4
    }

    pub fn log2_max_poc_lsb(&self) -> u32 {
        self.log2_max_pic_order_cnt_lsb_minus4 + 4
    }
}

#[derive(Debug, Clone)]
pub struct Pps {
    pub pps_id: u32,
    pub sps_id: u32,
    pub entropy_coding_mode_flag: bool,
    pub bottom_field_pic_order_in_frame_present_flag: bool,
    pub num_slice_groups_minus1: u32,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub weighted_pred_flag: bool,
    pub weighted_bipred_idc: u8,
    pub pic_init_qp_minus26: i8,
    pub pic_init_qs_minus26: i8,
    pub chroma_qp_index_offset: i8,
    pub deblocking_filter_control_present_flag: bool,
    pub constrained_intra_pred_flag: bool,
    pub redundant_pic_cnt_present_flag: bool,
    pub transform_8x8_mode_flag: bool,
    pub second_chroma_qp_index_offset: i8,
}

#[derive(Debug, Clone)]
pub struct SliceHeader {
    pub first_mb_in_slice: u32,
    pub slice_type: u8,
    pub pps_id: u32,
    pub frame_num: u16,
    pub field_pic_flag: bool,
    pub bottom_field_flag: bool,
    pub idr_pic_id: u16,
    pub pic_order_cnt_lsb: u16,
    pub delta_pic_order_cnt_bottom: i32,
    pub delta_pic_order_cnt: [i32; 2],
    pub direct_spatial_mv_pred_flag: bool,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub cabac_init_idc: u8,
    pub slice_qp_delta: i8,
    pub disable_deblocking_filter_idc: u8,
    pub slice_alpha_c0_offset_div2: i8,
    pub slice_beta_offset_div2: i8,
    pub luma_log2_weight_denom: u8,
    pub chroma_log2_weight_denom: u8,
    /// Позиция начала slice_data в битах от начала RBSP после NAL-заголовка.
    pub header_bits: u32,
}

#[derive(Debug, Clone)]
pub struct ParsedSlice {
    pub nal_ref_idc: u8,
    pub nal_type: u8,
    pub raw_nal: Vec<u8>,
    pub header: SliceHeader,
    pub poc: i32,
}

#[derive(Debug, Clone)]
pub struct ParsedAccessUnit {
    pub sps: Option<Sps>,
    pub pps: Option<Pps>,
    pub slices: Vec<ParsedSlice>,
    pub has_idr: bool,
}

impl ParsedAccessUnit {
    pub fn is_keyframe(&self) -> bool {
        self.has_idr
    }
}

struct BitReader {
    data: Vec<u8>,
    bit: usize,
}

impl BitReader {
    fn new(data: Vec<u8>) -> Self {
        Self { data, bit: 0 }
    }

    fn total_bits(&self) -> usize {
        self.data.len() * 8
    }

    fn read_bit(&mut self) -> Result<u32, String> {
        if self.bit >= self.total_bits() {
            return Err("H.264: bitstream truncated".to_string());
        }
        let byte = self.data[self.bit / 8];
        let shift = 7 - (self.bit % 8);
        let value = u32::from((byte >> shift) & 1);
        self.bit += 1;
        Ok(value)
    }

    fn read_bits(&mut self, count: u32) -> Result<u32, String> {
        if count == 0 {
            return Ok(0);
        }
        if count > 32 || self.bit + count as usize > self.total_bits() {
            return Err("H.264: read_bits past end of stream".to_string());
        }
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | self.read_bit()?;
        }
        Ok(value)
    }

    fn read_bool(&mut self) -> Result<bool, String> {
        Ok(self.read_bit()? != 0)
    }

    fn read_ue(&mut self) -> Result<u32, String> {
        let mut zeros = 0u32;
        loop {
            if zeros > 31 {
                return Err("H.264: Exp-Golomb code too long".to_string());
            }
            if self.read_bit()? == 1 {
                break;
            }
            zeros += 1;
        }
        let suffix = self.read_bits(zeros)?;
        Ok(((1u32 << zeros) - 1) + suffix)
    }

    fn read_se(&mut self) -> Result<i32, String> {
        let ue = self.read_ue()?;
        if ue == 0 {
            return Ok(0);
        }
        if ue & 1 == 1 {
            Ok(((ue + 1) / 2) as i32)
        } else {
            Ok(-((ue / 2) as i32))
        }
    }

    /// Есть ли данные до rbsp_trailing_bits (stop bit — младший единичный бит
    /// последнего ненулевого байта).
    fn more_rbsp_data(&self) -> bool {
        if self.bit >= self.total_bits() {
            return false;
        }
        let mut last_nonzero = None;
        for (index, byte) in self.data.iter().enumerate().rev() {
            if *byte != 0 {
                last_nonzero = Some(index);
                break;
            }
        }
        let Some(index) = last_nonzero else {
            return false;
        };
        let byte = self.data[index];
        // rbsp_stop_one_bit — младший единичный бит последнего ненулевого
        // байта; позиция считается от MSB, как и self.bit.
        let stop_bit_index = 7usize.saturating_sub(byte.trailing_zeros() as usize);
        let stop_pos = index * 8 + stop_bit_index;
        self.bit < stop_pos
    }
}

/// Удаление escape-байтов 00 00 03 из NAL payload (заголовок NAL сохраняется).
fn unescape_rbsp(nal: &[u8]) -> Vec<u8> {
    if nal.len() <= 1 {
        return nal.to_vec();
    }
    let mut out = Vec::with_capacity(nal.len());
    out.push(nal[0]);
    let payload = &nal[1..];
    let mut zeros = 0usize;
    let mut index = 0usize;
    while index < payload.len() {
        let byte = payload[index];
        if zeros == 2 && byte == 0x03 {
            // Следующий байт после 00 00 03 остаётся, сам 03 удаляется.
            zeros = 0;
            index += 1;
            continue;
        }
        out.push(byte);
        if byte == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
        index += 1;
    }
    out
}

fn bitreader_for_nal(nal: &[u8]) -> Result<BitReader, String> {
    if nal.len() < 2 {
        return Err("H.264: NAL too short".to_string());
    }
    let rbsp = unescape_rbsp(nal);
    // Заголовок NAL (1 байт) исключаем из RBSP-потока.
    let mut payload = Vec::with_capacity(rbsp.len().saturating_sub(1));
    payload.extend_from_slice(&rbsp[1..]);
    Ok(BitReader::new(payload))
}

fn skip_scaling_list(reader: &mut BitReader, size: usize) -> Result<(), String> {
    let mut last_scale = 8i32;
    let mut next_scale = 8i32;
    for _ in 0..size {
        if next_scale != 0 {
            let delta = reader.read_se()?;
            next_scale = (last_scale + delta + 256) % 256;
        }
        last_scale = if next_scale == 0 { last_scale } else { next_scale };
    }
    Ok(())
}

fn skip_scaling_matrices(reader: &mut BitReader, count: usize) -> Result<(), String> {
    for index in 0..count {
        if reader.read_bool()? {
            let size = if index < 6 { 16 } else { 64 };
            skip_scaling_list(reader, size)?;
        }
    }
    Ok(())
}

pub fn parse_sps(nal: &[u8]) -> Result<Sps, String> {
    let mut raw_annexb = Vec::with_capacity(nal.len() + 4);
    raw_annexb.extend_from_slice(&[0, 0, 0, 1]);
    raw_annexb.extend_from_slice(nal);
    let mut r = bitreader_for_nal(nal)?;
    let profile_idc = r.read_bits(8)? as u8;
    let constraint_flags = r.read_bits(8)? as u8;
    let level_idc = r.read_bits(8)? as u8;
    let sps_id = r.read_ue()?;
    let mut chroma_format_idc = 1u32;
    let mut separate_colour_plane = false;
    let mut bit_depth_luma_minus8 = 0u32;
    let mut bit_depth_chroma_minus8 = 0u32;
    let high_profile = matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    );
    if high_profile {
        chroma_format_idc = r.read_ue()?;
        if chroma_format_idc == 3 {
            separate_colour_plane = r.read_bool()?;
        }
        bit_depth_luma_minus8 = r.read_ue()?;
        bit_depth_chroma_minus8 = r.read_ue()?;
        if r.read_bool()? {
            // qpprime_y_zero_transform_bypass_flag
        }
        if r.read_bool()? {
            let count = if chroma_format_idc == 3 { 12 } else { 8 };
            skip_scaling_matrices(&mut r, count)?;
        }
    }
    let log2_max_frame_num_minus4 = r.read_ue()?;
    let pic_order_cnt_type = r.read_ue()?;
    let mut log2_max_pic_order_cnt_lsb_minus4 = 0u32;
    let mut delta_pic_order_always_zero_flag = false;
    if pic_order_cnt_type == 0 {
        log2_max_pic_order_cnt_lsb_minus4 = r.read_ue()?;
    } else if pic_order_cnt_type == 1 {
        delta_pic_order_always_zero_flag = r.read_bool()?;
        let _offset_non_ref = r.read_se()?;
        let _offset_top_bottom = r.read_se()?;
        let cycle = r.read_ue()?;
        for _ in 0..cycle.min(256) {
            let _ = r.read_se()?;
        }
    } else if pic_order_cnt_type != 2 {
        return Err(format!("H.264: unknown pic_order_cnt_type {pic_order_cnt_type}"));
    }
    let max_num_ref_frames = r.read_ue()?;
    if r.read_bool()? {
        // gaps_in_frame_num_value_allowed_flag
    }
    let pic_width_in_mbs_minus1 = r.read_ue()?;
    let pic_height_in_map_units_minus1 = r.read_ue()?;
    let frame_mbs_only_flag = r.read_bool()?;
    let mb_adaptive_frame_field_flag = if !frame_mbs_only_flag {
        r.read_bool()?
    } else {
        false
    };
    let direct_8x8_inference_flag = r.read_bool()?;
    let mut crop_left = 0u32;
    let mut crop_right = 0u32;
    let mut crop_top = 0u32;
    let mut crop_bottom = 0u32;
    if r.read_bool()? {
        crop_left = r.read_ue()?;
        crop_right = r.read_ue()?;
        crop_top = r.read_ue()?;
        crop_bottom = r.read_ue()?;
    }
    let _vui_present = r.read_bool()?;

    let sub_width_c = match chroma_format_idc {
        0 => 1u32,
        1 => 2,
        2 => 2,
        _ => 1,
    };
    let sub_height_c = match chroma_format_idc {
        0 => 1u32,
        1 => 2,
        3 => 1,
        _ => 1,
    };
    let crop_unit_x = sub_width_c;
    let crop_unit_y = sub_height_c * if frame_mbs_only_flag { 1 } else { 2 };
    let full_width = (pic_width_in_mbs_minus1 + 1) * 16;
    let full_height = (pic_height_in_map_units_minus1 + 1)
        * 16
        * if frame_mbs_only_flag { 1 } else { 2 };
    let width = full_width.saturating_sub((crop_left + crop_right) * crop_unit_x);
    let height = full_height.saturating_sub((crop_top + crop_bottom) * crop_unit_y);
    if width == 0 || height == 0 {
        return Err(format!("H.264 SPS: zero resolution {width}x{height}"));
    }

    Ok(Sps {
        profile_idc,
        constraint_flags,
        level_idc,
        sps_id,
        chroma_format_idc,
        separate_colour_plane,
        bit_depth_luma_minus8,
        bit_depth_chroma_minus8,
        log2_max_frame_num_minus4,
        pic_order_cnt_type,
        log2_max_pic_order_cnt_lsb_minus4,
        delta_pic_order_always_zero_flag,
        max_num_ref_frames,
        pic_width_in_mbs_minus1,
        pic_height_in_map_units_minus1,
        frame_mbs_only_flag,
        mb_adaptive_frame_field_flag,
        direct_8x8_inference_flag,
        crop_left,
        crop_right,
        crop_top,
        crop_bottom,
        width,
        height,
        raw_annexb,
    })
}

pub fn parse_pps(nal: &[u8]) -> Result<Pps, String> {
    let mut r = bitreader_for_nal(nal)?;
    let pps_id = r.read_ue()?;
    let sps_id = r.read_ue()?;
    let entropy_coding_mode_flag = r.read_bool()?;
    let bottom_field_pic_order_in_frame_present_flag = r.read_bool()?;
    let num_slice_groups_minus1 = r.read_ue()?;
    if num_slice_groups_minus1 > 0 {
        // FMO/ASO для стриминга не используется: разбирать карты групп не будем.
        return Err("H.264 PPS: slice groups (FMO) are not supported".to_string());
    }
    let l0 = r.read_ue()? as u8;
    let l1 = r.read_ue()? as u8;
    let weighted_pred_flag = r.read_bool()?;
    let weighted_bipred_idc = r.read_bits(2)? as u8;
    let pic_init_qp_minus26 = r.read_se()? as i8;
    let pic_init_qs_minus26 = r.read_se()? as i8;
    let chroma_qp_index_offset = r.read_se()? as i8;
    let deblocking_filter_control_present_flag = r.read_bool()?;
    let constrained_intra_pred_flag = r.read_bool()?;
    let redundant_pic_cnt_present_flag = r.read_bool()?;
    let mut transform_8x8_mode_flag = false;
    let mut second_chroma_qp_index_offset = 0i8;
    if r.more_rbsp_data() {
        transform_8x8_mode_flag = r.read_bool()?;
        if r.read_bool()? {
            skip_scaling_matrices(&mut r, 6)?;
        }
        second_chroma_qp_index_offset = r.read_se()? as i8;
    }
    Ok(Pps {
        pps_id,
        sps_id,
        entropy_coding_mode_flag,
        bottom_field_pic_order_in_frame_present_flag,
        num_slice_groups_minus1,
        num_ref_idx_l0_default_active_minus1: l0,
        num_ref_idx_l1_default_active_minus1: l1,
        weighted_pred_flag,
        weighted_bipred_idc,
        pic_init_qp_minus26,
        pic_init_qs_minus26,
        chroma_qp_index_offset,
        deblocking_filter_control_present_flag,
        constrained_intra_pred_flag,
        redundant_pic_cnt_present_flag,
        transform_8x8_mode_flag,
        second_chroma_qp_index_offset,
    })
}

fn skip_ref_pic_list_modification(r: &mut BitReader) -> Result<(), String> {
    if r.read_bool()? {
        loop {
            let idc = r.read_ue()?;
            match idc {
                0 | 1 => {
                    let _ = r.read_ue()?;
                }
                2 => {
                    let _ = r.read_ue()?;
                }
                3 => break,
                _ => return Err(format!("H.264: unknown modification_of_pic_nums_idc {idc}")),
            }
        }
    }
    Ok(())
}

fn skip_pred_weight_table(
    r: &mut BitReader,
    sps: &Sps,
    pps: &Pps,
    slice_type: u8,
    l0_count: usize,
    l1_count: usize,
) -> Result<(u8, u8), String> {
    let luma_denom = r.read_ue()? as u8;
    let chroma_denom = if sps.chroma_format_idc != 0 {
        r.read_ue()? as u8
    } else {
        0
    };
    let has_chroma = sps.chroma_format_idc != 0;
    let list = |count: usize, r: &mut BitReader| -> Result<(), String> {
        for _ in 0..count {
            if r.read_bool()? {
                let _ = r.read_se()?;
                let _ = r.read_se()?;
            }
            if has_chroma && r.read_bool()? {
                for _ in 0..2 {
                    let _ = r.read_se()?;
                    let _ = r.read_se()?;
                }
            }
        }
        Ok(())
    };
    list(l0_count, r)?;
    if slice_type == 1 {
        list(l1_count, r)?;
    }
    let _ = pps;
    Ok((luma_denom, chroma_denom))
}

fn skip_dec_ref_pic_marking(r: &mut BitReader, is_idr: bool) -> Result<(), String> {
    if is_idr {
        let _no_output = r.read_bool()?;
        let _long_term = r.read_bool()?;
        return Ok(());
    }
    if r.read_bool()? {
        loop {
            let op = r.read_ue()?;
            match op {
                0 => break,
                1 | 3 => {
                    let _ = r.read_ue()?;
                    if op == 3 {
                        let _ = r.read_ue()?;
                    }
                }
                2 => {
                    let _ = r.read_ue()?;
                }
                4 => {
                    let _ = r.read_ue()?;
                }
                5 => {}
                6 => {
                    let _ = r.read_ue()?;
                }
                _ => return Err(format!("H.264: unknown memory_management_control_operation {op}")),
            }
        }
    }
    Ok(())
}

pub fn parse_slice_header(
    nal: &[u8],
    sps: &Sps,
    pps: &Pps,
) -> Result<SliceHeader, String> {
    let nal_type = h264_nal_type(nal);
    let is_idr = nal_type == NAL_IDR;
    let mut r = bitreader_for_nal(nal)?;
    let first_mb_in_slice = r.read_ue()?;
    let raw_slice_type = r.read_ue()?;
    if raw_slice_type > 9 {
        return Err(format!("H.264 slice: invalid slice_type {raw_slice_type}"));
    }
    let slice_type = (raw_slice_type % 5) as u8;
    let pps_id = r.read_ue()?;
    if pps_id != pps.pps_id {
        return Err(format!(
            "H.264 slice: pps_id {pps_id} does not match active {}",
            pps.pps_id
        ));
    }
    if sps.separate_colour_plane {
        let _ = r.read_bits(2)?;
    }
    let frame_num = r.read_bits(sps.log2_max_frame_num())? as u16;
    let mut field_pic_flag = false;
    let mut bottom_field_flag = false;
    if !sps.frame_mbs_only_flag {
        field_pic_flag = r.read_bool()?;
        if field_pic_flag {
            bottom_field_flag = r.read_bool()?;
        }
    }
    let mut idr_pic_id = 0u16;
    if is_idr {
        idr_pic_id = r.read_ue()? as u16;
    }
    let mut pic_order_cnt_lsb = 0u16;
    let mut delta_pic_order_cnt_bottom = 0i32;
    let mut delta_pic_order_cnt = [0i32; 2];
    if sps.pic_order_cnt_type == 0 {
        pic_order_cnt_lsb = r.read_bits(sps.log2_max_poc_lsb())? as u16;
        if pps.bottom_field_pic_order_in_frame_present_flag && !field_pic_flag {
            delta_pic_order_cnt_bottom = r.read_se()?;
        }
    } else if sps.pic_order_cnt_type == 1 && !sps.delta_pic_order_always_zero_flag {
        delta_pic_order_cnt[0] = r.read_se()?;
        if pps.bottom_field_pic_order_in_frame_present_flag && !field_pic_flag {
            delta_pic_order_cnt[1] = r.read_se()?;
        }
    }
    if pps.redundant_pic_cnt_present_flag {
        let _ = r.read_ue()?;
    }
    let mut direct_spatial_mv_pred_flag = false;
    if slice_type == 1 {
        direct_spatial_mv_pred_flag = r.read_bool()?;
    }
    let mut num_ref_idx_l0_active_minus1 = pps.num_ref_idx_l0_default_active_minus1;
    let mut num_ref_idx_l1_active_minus1 = pps.num_ref_idx_l1_default_active_minus1;
    if slice_type == 0 || slice_type == 1 || slice_type == 3 {
        if r.read_bool()? {
            num_ref_idx_l0_active_minus1 = r.read_ue()? as u8;
            if slice_type == 1 {
                num_ref_idx_l1_active_minus1 = r.read_ue()? as u8;
            }
        }
    } else {
        /* I/SI-слайсы не содержат ref count override и не используют списки ссылок. */
        num_ref_idx_l0_active_minus1 = 0;
        num_ref_idx_l1_active_minus1 = 0;
    }
    if slice_type != 2 && slice_type != 4 {
        skip_ref_pic_list_modification(&mut r)?;
    }
    if slice_type == 1 {
        skip_ref_pic_list_modification(&mut r)?;
    }
    let mut luma_log2_weight_denom = 0u8;
    let mut chroma_log2_weight_denom = 0u8;
    if (pps.weighted_pred_flag && (slice_type == 0 || slice_type == 3))
        || (pps.weighted_bipred_idc == 1 && slice_type == 1)
    {
        let l0_count = usize::from(num_ref_idx_l0_active_minus1) + 1;
        let l1_count = usize::from(num_ref_idx_l1_active_minus1) + 1;
        let (luma, chroma) = skip_pred_weight_table(&mut r, sps, pps, slice_type, l0_count, l1_count)?;
        luma_log2_weight_denom = luma;
        chroma_log2_weight_denom = chroma;
    }
    let nal_ref_idc = (nal[0] >> 5) & 3;
    if nal_ref_idc != 0 {
        skip_dec_ref_pic_marking(&mut r, is_idr)?;
    }
    let mut cabac_init_idc = 0u8;
    if pps.entropy_coding_mode_flag && slice_type != 2 && slice_type != 4 {
        cabac_init_idc = r.read_ue()? as u8;
    }
    let slice_qp_delta = r.read_se()? as i8;
    if slice_type == 3 || slice_type == 4 {
        if slice_type == 3 {
            let _sp_for_switch_flag = r.read_bool()?;
        }
        let _slice_qs_delta = r.read_se()?;
    }
    let mut disable_deblocking_filter_idc = 0u8;
    let mut slice_alpha_c0_offset_div2 = 0i8;
    let mut slice_beta_offset_div2 = 0i8;
    if pps.deblocking_filter_control_present_flag {
        disable_deblocking_filter_idc = r.read_ue()? as u8;
        if disable_deblocking_filter_idc != 1 {
            slice_alpha_c0_offset_div2 = r.read_se()? as i8;
            slice_beta_offset_div2 = r.read_se()? as i8;
        }
    }
    /* cabac_alignment_one_bit относятся уже к slice_data(): по VA-API
     * slice_data_bit_offset считает только разобранные биты slice_header(). */
    let header_bits = r.bit as u32;
    Ok(SliceHeader {
        first_mb_in_slice,
        slice_type,
        pps_id,
        frame_num,
        field_pic_flag,
        bottom_field_flag,
        idr_pic_id,
        pic_order_cnt_lsb,
        delta_pic_order_cnt_bottom,
        delta_pic_order_cnt,
        direct_spatial_mv_pred_flag,
        num_ref_idx_l0_active_minus1,
        num_ref_idx_l1_active_minus1,
        cabac_init_idc,
        slice_qp_delta,
        disable_deblocking_filter_idc,
        slice_alpha_c0_offset_div2,
        slice_beta_offset_div2,
        luma_log2_weight_denom,
        chroma_log2_weight_denom,
        header_bits,
    })
}

/// Вычисление POC для последовательности без B-кадров (pic_order_cnt_type 0).
fn compute_poc(
    header: &SliceHeader,
    sps: &Sps,
    is_idr: bool,
    prev_poc: &mut Option<i32>,
) -> i32 {
    if is_idr {
        *prev_poc = Some(0);
        return 0;
    }
    if sps.pic_order_cnt_type == 0 {
        let max_lsb = 1i32 << sps.log2_max_poc_lsb();
        let lsb = i32::from(header.pic_order_cnt_lsb);
        let prev = (*prev_poc).unwrap_or(0);
        let prev_lsb = prev.rem_euclid(max_lsb);
        let mut poc = prev;
        if lsb < prev_lsb && (prev_lsb - lsb) >= max_lsb / 2 {
            poc += max_lsb;
        } else if prev_lsb < lsb && (lsb - prev_lsb) >= max_lsb / 2 {
            poc -= max_lsb;
        }
        poc = (poc - prev_lsb) + lsb;
        if poc < 0 {
            poc += max_lsb;
        }
        *prev_poc = Some(poc);
        poc
    } else if sps.pic_order_cnt_type == 2 {
        let poc = (*prev_poc).unwrap_or(0);
        let next = poc + 2;
        *prev_poc = Some(next);
        poc
    } else {
        *prev_poc = Some(header.pic_order_cnt_lsb as i32);
        header.pic_order_cnt_lsb as i32
    }
}

/// Разбор Access Unit (Annex-B): обновляет SPS/PPS и разбирает slice-заголовки.
pub fn parse_access_unit(
    annexb: &[u8],
    sps: &mut Option<Sps>,
    pps: &mut Option<Pps>,
    prev_poc: &mut Option<i32>,
) -> Result<ParsedAccessUnit, String> {
    let nals = split_annexb(annexb);
    let mut slices = Vec::new();
    let mut has_idr = false;
    let mut fresh_sps: Option<Sps> = None;
    let mut fresh_pps: Option<Pps> = None;
    for nal in nals {
        if nal.is_empty() {
            continue;
        }
        let nal_type = h264_nal_type(nal);
        match nal_type {
            NAL_SPS => {
                let parsed = parse_sps(nal)?;
                *sps = Some(parsed.clone());
                fresh_sps = Some(parsed);
            }
            NAL_PPS => {
                let parsed = parse_pps(nal)?;
                *pps = Some(parsed.clone());
                fresh_pps = Some(parsed);
            }
            NAL_IDR | NAL_SLICE => {
                let Some(active_sps) = sps.as_ref() else {
                    return Err("H.264: slice arrived before SPS".to_string());
                };
                let Some(active_pps) = pps.as_ref() else {
                    return Err("H.264: slice arrived before PPS".to_string());
                };
                if active_sps.chroma_format_idc != 1
                    || active_sps.bit_depth_luma_minus8 != 0
                    || active_sps.bit_depth_chroma_minus8 != 0
                {
                    return Err("H.264: only 8-bit 4:2:0 is supported".to_string());
                }
                let header = parse_slice_header(nal, active_sps, active_pps)?;
                if header.field_pic_flag {
                    return Err("H.264: interlaced/field coding is not supported".to_string());
                }
                let is_idr = nal_type == NAL_IDR;
                if is_idr {
                    has_idr = true;
                }
                let poc = compute_poc(&header, active_sps, is_idr, prev_poc);
                slices.push(ParsedSlice {
                    nal_ref_idc: (nal[0] >> 5) & 3,
                    nal_type,
                    raw_nal: nal.to_vec(),
                    header,
                    poc,
                });
            }
            NAL_SEI | NAL_AUD => {}
            _ => {}
        }
    }
    // Переданные в этом AU SPS/PPS: возвращаем их, даже если буферы уже были.
    let result_sps = fresh_sps.or_else(|| sps.clone());
    let result_pps = fresh_pps.or_else(|| pps.clone());
    Ok(ParsedAccessUnit {
        sps: result_sps,
        pps: result_pps,
        slices,
        has_idr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Минимальный SPS High profile 1920x1080 (mb 120x68), cropping 0.
    fn bit_writer_ue(out: &mut Vec<u8>, bitbuf: &mut u64, bitcount: &mut u32, value: u32) {
        let code = value + 1;
        let bits = 32 - code.leading_zeros();
        for _ in 0..bits - 1 {
            push_bit(out, bitbuf, bitcount, 0);
        }
        for shift in (0..bits).rev() {
            push_bit(out, bitbuf, bitcount, (code >> shift) & 1);
        }
    }

    fn push_bit(out: &mut Vec<u8>, bitbuf: &mut u64, bitcount: &mut u32, bit: u32) {
        *bitbuf = (*bitbuf << 1) | u64::from(bit);
        *bitcount += 1;
        if *bitcount == 8 {
            out.push(*bitbuf as u8);
            *bitbuf = 0;
            *bitcount = 0;
        }
    }

    fn flush(out: &mut Vec<u8>, bitbuf: &mut u64, bitcount: &mut u32) {
        if *bitcount > 0 {
            let pad = 8 - *bitcount;
            *bitbuf <<= pad;
            out.push(*bitbuf as u8);
            *bitbuf = 0;
            *bitcount = 0;
        }
    }

    fn make_sps() -> Vec<u8> {
        let mut bits = Vec::new();
        let mut buf = 0u64;
        let mut count = 0u32;
        // High profile 100, constraint 0, level 4.0 (40)
        for byte in [100u8, 0, 40] {
            for shift in (0..8).rev() {
                push_bit(&mut bits, &mut buf, &mut count, u32::from((byte >> shift) & 1));
            }
        }
        bit_writer_ue(&mut bits, &mut buf, &mut count, 0); // sps_id
        bit_writer_ue(&mut bits, &mut buf, &mut count, 1); // chroma 4:2:0
        bit_writer_ue(&mut bits, &mut buf, &mut count, 0); // bitdepth luma
        bit_writer_ue(&mut bits, &mut buf, &mut count, 0); // chroma
        push_bit(&mut bits, &mut buf, &mut count, 0); // bypass
        push_bit(&mut bits, &mut buf, &mut count, 0); // scaling present
        bit_writer_ue(&mut bits, &mut buf, &mut count, 4); // log2_max_frame_num_minus4
        bit_writer_ue(&mut bits, &mut buf, &mut count, 0); // poc type 0
        bit_writer_ue(&mut bits, &mut buf, &mut count, 4); // log2_max_poc_lsb_minus4
        bit_writer_ue(&mut bits, &mut buf, &mut count, 1); // max refs
        push_bit(&mut bits, &mut buf, &mut count, 0); // gaps
        bit_writer_ue(&mut bits, &mut buf, &mut count, 119); // width mbs -1 = 119 (1920)
        bit_writer_ue(&mut bits, &mut buf, &mut count, 67); // height map units -1 = 67 (1088)
        push_bit(&mut bits, &mut buf, &mut count, 1); // frame_mbs_only
        push_bit(&mut bits, &mut buf, &mut count, 1); // direct_8x8
        push_bit(&mut bits, &mut buf, &mut count, 1); // cropping
        bit_writer_ue(&mut bits, &mut buf, &mut count, 0);
        bit_writer_ue(&mut bits, &mut buf, &mut count, 0);
        bit_writer_ue(&mut bits, &mut buf, &mut count, 0);
        bit_writer_ue(&mut bits, &mut buf, &mut count, 4); // crop bottom 4*2=8 => 1080
        push_bit(&mut bits, &mut buf, &mut count, 0); // vui
        flush(&mut bits, &mut buf, &mut count);
        let mut nal = vec![0x67];
        nal.extend_from_slice(&bits);
        nal
    }

    #[test]
    fn parses_sps_cropping() {
        let nal = make_sps();
        let sps = parse_sps(&nal).unwrap();
        assert_eq!(sps.profile_idc, 100);
        assert_eq!(sps.width, 1920);
        assert_eq!(sps.height, 1080);
        assert_eq!(sps.mb_width(), 120);
        assert_eq!(sps.log2_max_poc_lsb(), 8);
    }

    #[test]
    fn unescape_removes_prevention_bytes() {
        let nal = [0x65, 0, 0, 3, 1, 0, 0, 3, 0];
        let out = unescape_rbsp(&nal);
        assert_eq!(out, vec![0x65, 0, 0, 1, 0, 0, 0]);
    }
}
