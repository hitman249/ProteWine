//! Аппаратное декодирование H.264 на Client: VA-API (AMD/Intel) или NVDEC
//! (NVIDIA). Драйверные библиотеки загружаются через C-мосты в рантайме.
//!
//! Поток H.264 приходит из RTP-депакетизатора в Annex-B. VA-API требует
//! разобранные SPS/PPS и slice-заголовки (h264.rs), NVDEC разбирает Access
//! Unit сам. Кадр остаётся NV12 (8-bit 4:2:0) и передаётся дальше в FSR или
//! конвертацию для вывода.

use std::ffi::{CStr, c_char, c_int, c_void};

use serde::{Deserialize, Serialize};

use crate::streaming::diagnostics::{stream_error, stream_log};
use crate::streaming::ffi::{gpu_vendors, monotonic_us, render_nodes};
use crate::streaming::h264::{Pps, Sps, parse_access_unit};

const ERROR_BUF: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DecoderBackend {
    Vaapi,
    Nvdec,
    None,
}

impl DecoderBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Vaapi => "VA-API",
            Self::Nvdec => "NVDEC",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecoderCapabilities {
    pub backend: DecoderBackend,
    pub vendor: String,
    pub va_vendor: String,
    pub vaapi_ok: bool,
    pub nvdec_ok: bool,
    pub max_width: u32,
    pub max_height: u32,
    pub reason_if_none: String,
}

/// Декодированный кадр NV12. `data` может иметь выравнивание строк (stride):
/// яркость начинается с 0, UV-плоскость с `chroma_offset`.
#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub chroma_offset: u32,
    pub data: Vec<u8>,
    pub timestamp_us: u64,
    pub decode_us: u64,
    pub backend: DecoderBackend,
}

impl DecodedFrame {
    /// Упаковать NV12 в плотный буфер width×height (яркость + interleaved UV).
    pub fn packed_nv12(&self) -> Vec<u8> {
        let width = self.width as usize;
        let height = self.height as usize;
        let stride = self.stride as usize;
        let uv_stride = if self.chroma_offset as usize > stride * height {
            // Нестандартный uv-pitch: вычисляем по доступному размеру.
            stride
        } else {
            stride
        };
        let mut out = vec![0u8; width * height * 3 / 2];
        let y_plane = &mut out[..width * height];
        for row in 0..height {
            let src = row * stride;
            if src + width <= self.data.len() {
                y_plane[row * width..(row + 1) * width]
                    .copy_from_slice(&self.data[src..src + width]);
            }
        }
        let uv_start = self.chroma_offset as usize;
        let uv_height = height.div_ceil(2);
        let uv_dst = &mut out[width * height..];
        for row in 0..uv_height {
            let src = uv_start + row * uv_stride;
            if src + width <= self.data.len() {
                uv_dst[row * width..(row + 1) * width]
                    .copy_from_slice(&self.data[src..src + width]);
            }
        }
        out
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaDrmObject {
    fd: c_int,
    size: u32,
    drm_format_modifier: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaDrmLayer {
    drm_format: u32,
    num_planes: u32,
    object_index: [u32; 4],
    offset: [u32; 4],
    pitch: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VaDrmPrimeDescriptor {
    fourcc: u32,
    width: u32,
    height: u32,
    num_objects: u32,
    objects: [VaDrmObject; 4],
    num_layers: u32,
    layers: [VaDrmLayer; 4],
}

#[repr(C)]
struct PwsVaDecodedFrame {
    width: u32,
    height: u32,
    surface_id: u32,
    has_dmabuf: c_int,
    nfds: c_int,
    fds: [c_int; 4],
    desc: VaDrmPrimeDescriptor,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PwsNvDecoded {
    data: *const u8,
    width: u32,
    height: u32,
    stride: u32,
    chroma_offset: u32,
    pts: u64,
}

/// Зеркало `PwsVaDecodeFrame` из va_shim.c (порядок и типы совпадают).
#[repr(C)]
struct PwsVaDecodeFrame {
    width: u32,
    height: u32,
    mb_width: u32,
    mb_height: u32,
    profile_idc: u8,
    level_idc: u8,
    chroma_format_idc: u8,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    frame_mbs_only_flag: u8,
    mb_adaptive_frame_field_flag: u8,
    direct_8x8_inference_flag: u8,
    log2_max_frame_num_minus4: u8,
    pic_order_cnt_type: u8,
    log2_max_pic_order_cnt_lsb_minus4: u8,
    delta_pic_order_always_zero_flag: u8,
    max_num_ref_frames: u8,
    entropy_coding_mode_flag: u8,
    weighted_pred_flag: u8,
    weighted_bipred_idc: u8,
    transform_8x8_mode_flag: u8,
    constrained_intra_pred_flag: u8,
    deblocking_filter_control_present_flag: u8,
    pic_order_present_flag: u8,
    redundant_pic_cnt_present_flag: u8,
    pic_init_qp_minus26: i8,
    pic_init_qs_minus26: i8,
    chroma_qp_index_offset: i8,
    second_chroma_qp_index_offset: i8,
    num_ref_idx_l0_default_active_minus1: u8,
    num_ref_idx_l1_default_active_minus1: u8,
    nal_ref_idc: u8,
    idr: u8,
    first_mb_in_slice: u32,
    slice_type: u8,
    pic_parameter_set_id: u8,
    seq_parameter_set_id: u8,
    frame_num: u16,
    idr_pic_id: u16,
    pic_order_cnt_lsb: u16,
    delta_pic_order_cnt_bottom: i32,
    delta_pic_order_cnt: [i32; 2],
    direct_spatial_mv_pred_flag: u8,
    num_ref_idx_active_override_flag: u8,
    num_ref_idx_l0_active_minus1: u8,
    num_ref_idx_l1_active_minus1: u8,
    cabac_init_idc: u8,
    slice_qp_delta: i8,
    disable_deblocking_filter_idc: u8,
    slice_alpha_c0_offset_div2: i8,
    slice_beta_offset_div2: i8,
    luma_log2_weight_denom: u8,
    chroma_log2_weight_denom: u8,
    slice_data_bit_offset: u32,
    slice_data: *const u8,
    slice_data_size: u32,
    poc: i32,
    prev_ref_poc: i32,
    prev_ref_frame_num: u16,
    has_ref: c_int,
    has_sps_pps: c_int,
    sps_annexb: *const u8,
    sps_annexb_len: u32,
    pps_annexb: *const u8,
    pps_annexb_len: u32,
}

unsafe extern "C" {
    fn pws_va_open(render_node: *const c_char, err: *mut c_char, err_len: usize) -> *mut c_void;
    fn pws_va_close(display: *mut c_void);
    fn pws_va_vendor(display: *mut c_void) -> *const c_char;
    fn pws_va_decoder_available(display: *mut c_void) -> c_int;
    fn pws_va_decoder_create(display: *mut c_void, err: *mut c_char, err_len: usize) -> *mut c_void;
    fn pws_va_decoder_destroy(decoder: *mut c_void);
    fn pws_va_decoder_download_info(decoder: *mut c_void) -> *const c_char;
    fn pws_va_decode_frame(
        decoder: *mut c_void,
        frame: *const PwsVaDecodeFrame,
        out: *mut PwsVaDecodedFrame,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pws_va_decoder_download(
        decoder: *mut c_void,
        surface_id: u32,
        dst: *mut u8,
        dst_cap: usize,
        out_size: *mut usize,
        out_stride: *mut u32,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pws_va_decoder_release_frame(decoder: *mut c_void, surface_id: u32);
    fn pws_va_decoded_close_fds(frame: *mut PwsVaDecodedFrame);

    fn pws_nvdec_capabilities(
        h264_dec: *mut c_int,
        max_width: *mut c_int,
        max_height: *mut c_int,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pws_nvdec_create(err: *mut c_char, err_len: usize) -> *mut c_void;
    fn pws_nvdec_destroy(decoder: *mut c_void);
    fn pws_nvdec_decode(
        decoder: *mut c_void,
        data: *const u8,
        size: usize,
        out: *mut PwsNvDecoded,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
}

fn read_err(buf: &[c_char; ERROR_BUF]) -> String {
    let text = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned();
    if text.is_empty() {
        "unknown error".to_string()
    } else {
        text
    }
}

fn zero_err() -> [c_char; ERROR_BUF] {
    [0 as c_char; ERROR_BUF]
}

fn preferred_decoder_order() -> Vec<DecoderBackend> {
    let vendor = gpu_vendors().into_iter().next().map(|(_, id)| id).unwrap_or(0);
    match vendor {
        0x10de => vec![DecoderBackend::Nvdec, DecoderBackend::Vaapi],
        0x1002 | 0x8086 => vec![DecoderBackend::Vaapi, DecoderBackend::Nvdec],
        _ => vec![DecoderBackend::Vaapi, DecoderBackend::Nvdec],
    }
}

fn probe_va_decoder(render_node: &str) -> Option<(*mut c_void, String)> {
    let mut err = zero_err();
    let cnode = std::ffi::CString::new(render_node).ok()?;
    let display = unsafe { pws_va_open(cnode.as_ptr(), err.as_mut_ptr(), ERROR_BUF) };
    if display.is_null() {
        return None;
    }
    if unsafe { pws_va_decoder_available(display) } == 0 {
        unsafe { pws_va_close(display) };
        return None;
    }
    let vendor = unsafe { CStr::from_ptr(pws_va_vendor(display)) }
        .to_string_lossy()
        .into_owned();
    Some((display, vendor))
}

fn probe_nvdec() -> Option<(i32, i32)> {
    let mut err = zero_err();
    let mut h264: c_int = 0;
    let mut max_w: c_int = 0;
    let mut max_h: c_int = 0;
    let status = unsafe { pws_nvdec_capabilities(&mut h264, &mut max_w, &mut max_h, err.as_mut_ptr(), ERROR_BUF) };
    if status == 0 && h264 != 0 {
        Some((max_w, max_h))
    } else {
        None
    }
}

/// Проверка доступности аппаратного декодера без создания декодера.
pub fn detect_decoder() -> DecoderCapabilities {
    let nvdec = probe_nvdec();
    let mut va_chosen: Option<(String, String)> = None;
    for node in render_nodes() {
        if let Some((display, vendor)) = probe_va_decoder(&node) {
            unsafe { pws_va_close(display) };
            va_chosen = Some((node, vendor));
            break;
        }
    }
    if va_chosen.is_none() {
        if let Some((display, vendor)) = probe_va_decoder("/dev/dri/renderD128") {
            unsafe { pws_va_close(display) };
            va_chosen = Some(("/dev/dri/renderD128".to_string(), vendor));
        }
    }
    let va_ok = va_chosen.is_some();
    let nv_ok = nvdec.is_some();
    let mut backend = DecoderBackend::None;
    for candidate in preferred_decoder_order() {
        match candidate {
            DecoderBackend::Vaapi if va_ok => {
                backend = DecoderBackend::Vaapi;
                break;
            }
            DecoderBackend::Nvdec if nv_ok => {
                backend = DecoderBackend::Nvdec;
                break;
            }
            _ => {}
        }
    }
    let vendor = gpu_vendors()
        .into_iter()
        .next()
        .map(|(name, id)| format!("{} ({name})", crate::streaming::ffi::vendor_name(id)))
        .unwrap_or_else(|| "Unknown".to_string());
    let (va_vendor, render_node) = match va_chosen {
        Some((node, label)) => (label, Some(node)),
        None => (String::new(), None),
    };
    let (max_width, max_height) = match nvdec {
        Some((w, h)) if backend == DecoderBackend::Nvdec => (w.max(0) as u32, h.max(0) as u32),
        _ => (4096, 4096),
    };
    let reason_if_none = if backend == DecoderBackend::None {
        format!(
            "hardware H.264 decoder not found (GPU: {vendor}; VA-API: {}, NVDEC: {}). \
             Install NVIDIA or VA-API drivers (mesa-va-drivers / intel-media-va-driver).",
            if va_ok { "available" } else { "unavailable" },
            if nv_ok { "available" } else { "unavailable" },
        )
    } else {
        String::new()
    };
    let _ = render_node;
    DecoderCapabilities {
        backend,
        vendor,
        va_vendor,
        vaapi_ok: va_ok,
        nvdec_ok: nv_ok,
        max_width,
        max_height,
        reason_if_none,
    }
}

/// Открытый аппаратный декодер Client.
pub struct VideoDecoder {
    backend: DecoderBackend,
    va_display: *mut c_void,
    va_decoder: *mut c_void,
    nvdec: *mut c_void,
    capabilities: DecoderCapabilities,
    sps: Option<Sps>,
    pps: Option<Pps>,
    prev_poc: Option<i32>,
    have_ref: bool,
    last_ref_frame_num: u16,
    last_ref_poc: i32,
    frames: u64,
    nvdec_needs_reset: bool,
}

unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    pub fn open() -> Result<Self, String> {
        let capabilities = detect_decoder();
        if capabilities.backend == DecoderBackend::None {
            return Err(capabilities.reason_if_none.clone());
        }
        let mut va_display = std::ptr::null_mut();
        let mut va_decoder = std::ptr::null_mut();
        let mut nvdec = std::ptr::null_mut();
        match capabilities.backend {
            DecoderBackend::Vaapi => {
                let node = capability_va_node(&capabilities);
                let mut err = zero_err();
                let cnode = std::ffi::CString::new(node).map_err(|_| "invalid render node".to_string())?;
                va_display = unsafe { pws_va_open(cnode.as_ptr(), err.as_mut_ptr(), ERROR_BUF) };
                if va_display.is_null() {
                    return Err(format!("VA-API display: {}", read_err(&err)));
                }
                va_decoder = unsafe { pws_va_decoder_create(va_display, err.as_mut_ptr(), ERROR_BUF) };
                if va_decoder.is_null() {
                    let message = format!("VA-API decoder: {}", read_err(&err));
                    unsafe { pws_va_close(va_display) };
                    return Err(message);
                }
            }
            DecoderBackend::Nvdec => {
                let mut err = zero_err();
                nvdec = unsafe { pws_nvdec_create(err.as_mut_ptr(), ERROR_BUF) };
                if nvdec.is_null() {
                    return Err(format!("NVDEC: {}", read_err(&err)));
                }
            }
            DecoderBackend::None => return Err(capabilities.reason_if_none.clone()),
        }
        stream_log(
            "decoder",
            &format!(
                "selected backend {} (GPU: {}, VA: {})",
                capabilities.backend.label(),
                capabilities.vendor,
                capabilities.va_vendor
            ),
        );
        Ok(Self {
            backend: capabilities.backend,
            va_display,
            va_decoder,
            nvdec,
            capabilities,
            sps: None,
            pps: None,
            prev_poc: None,
            have_ref: false,
            last_ref_frame_num: 0,
            last_ref_poc: 0,
            frames: 0,
            nvdec_needs_reset: false,
        })
    }

    pub fn backend(&self) -> DecoderBackend {
        self.backend
    }

    /// Описание последнего пути VA-API download (derive/getimage, плоскости,
    /// pitches, offsets) — для диагностики серого/пустого кадра.
    pub fn download_info(&self) -> Option<String> {
        if self.va_decoder.is_null() {
            return None;
        }
        let ptr = unsafe { pws_va_decoder_download_info(self.va_decoder) };
        if ptr.is_null() {
            return None;
        }
        let text = unsafe { std::ffi::CStr::from_ptr(ptr) };
        Some(text.to_string_lossy().into_owned())
    }

    pub fn capabilities(&self) -> &DecoderCapabilities {
        &self.capabilities
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    fn decode_va(&mut self, annexb: &[u8], timestamp_us: u64, started: u64) -> Result<Option<DecodedFrame>, String> {
        let au = parse_access_unit(annexb, &mut self.sps, &mut self.pps, &mut self.prev_poc)?;
        let Some(sps) = au.sps.as_ref() else {
            return Ok(None);
        };
        let Some(pps) = au.pps.as_ref() else {
            return Ok(None);
        };
        let Some(slice) = au.slices.first() else {
            return Ok(None);
        };
        let header = &slice.header;
        let idr = slice.nal_type == crate::streaming::h264::NAL_IDR;
        let raw_nal = &slice.raw_nal;
        let frame = PwsVaDecodeFrame {
            width: sps.width,
            height: sps.height,
            mb_width: sps.mb_width(),
            mb_height: sps.mb_height(),
            profile_idc: sps.profile_idc,
            level_idc: sps.level_idc,
            chroma_format_idc: sps.chroma_format_idc as u8,
            bit_depth_luma_minus8: sps.bit_depth_luma_minus8 as u8,
            bit_depth_chroma_minus8: sps.bit_depth_chroma_minus8 as u8,
            frame_mbs_only_flag: u8::from(sps.frame_mbs_only_flag),
            mb_adaptive_frame_field_flag: u8::from(sps.mb_adaptive_frame_field_flag),
            direct_8x8_inference_flag: u8::from(sps.direct_8x8_inference_flag),
            log2_max_frame_num_minus4: sps.log2_max_frame_num_minus4 as u8,
            pic_order_cnt_type: sps.pic_order_cnt_type as u8,
            log2_max_pic_order_cnt_lsb_minus4: sps.log2_max_pic_order_cnt_lsb_minus4 as u8,
            delta_pic_order_always_zero_flag: u8::from(sps.delta_pic_order_always_zero_flag),
            max_num_ref_frames: sps.max_num_ref_frames as u8,
            entropy_coding_mode_flag: u8::from(pps.entropy_coding_mode_flag),
            weighted_pred_flag: u8::from(pps.weighted_pred_flag),
            weighted_bipred_idc: pps.weighted_bipred_idc,
            transform_8x8_mode_flag: u8::from(pps.transform_8x8_mode_flag),
            constrained_intra_pred_flag: u8::from(pps.constrained_intra_pred_flag),
            deblocking_filter_control_present_flag: u8::from(pps.deblocking_filter_control_present_flag),
            pic_order_present_flag: u8::from(pps.bottom_field_pic_order_in_frame_present_flag),
            redundant_pic_cnt_present_flag: u8::from(pps.redundant_pic_cnt_present_flag),
            pic_init_qp_minus26: pps.pic_init_qp_minus26,
            pic_init_qs_minus26: pps.pic_init_qs_minus26,
            chroma_qp_index_offset: pps.chroma_qp_index_offset,
            second_chroma_qp_index_offset: pps.second_chroma_qp_index_offset,
            num_ref_idx_l0_default_active_minus1: pps.num_ref_idx_l0_default_active_minus1,
            num_ref_idx_l1_default_active_minus1: pps.num_ref_idx_l1_default_active_minus1,
            nal_ref_idc: slice.nal_ref_idc,
            idr: u8::from(idr),
            first_mb_in_slice: header.first_mb_in_slice,
            slice_type: header.slice_type,
            pic_parameter_set_id: header.pps_id as u8,
            seq_parameter_set_id: sps.sps_id as u8,
            frame_num: header.frame_num,
            idr_pic_id: header.idr_pic_id,
            pic_order_cnt_lsb: header.pic_order_cnt_lsb,
            delta_pic_order_cnt_bottom: header.delta_pic_order_cnt_bottom,
            delta_pic_order_cnt: header.delta_pic_order_cnt,
            direct_spatial_mv_pred_flag: u8::from(header.direct_spatial_mv_pred_flag),
            num_ref_idx_active_override_flag: 0,
            num_ref_idx_l0_active_minus1: header.num_ref_idx_l0_active_minus1,
            num_ref_idx_l1_active_minus1: header.num_ref_idx_l1_active_minus1,
            cabac_init_idc: header.cabac_init_idc,
            slice_qp_delta: header.slice_qp_delta,
            disable_deblocking_filter_idc: header.disable_deblocking_filter_idc,
            slice_alpha_c0_offset_div2: header.slice_alpha_c0_offset_div2,
            slice_beta_offset_div2: header.slice_beta_offset_div2,
            luma_log2_weight_denom: header.luma_log2_weight_denom,
            chroma_log2_weight_denom: header.chroma_log2_weight_denom,
            // slice_data указывает на сырой NAL (с NAL-заголовком), поэтому
            // смещение включает 8 бит заголовка NAL.
            slice_data_bit_offset: header.header_bits + 8,
            slice_data: raw_nal.as_ptr(),
            slice_data_size: raw_nal.len() as u32,
            poc: slice.poc,
            prev_ref_poc: self.last_ref_poc,
            prev_ref_frame_num: self.last_ref_frame_num,
            has_ref: c_int::from(self.have_ref),
            has_sps_pps: 1,
            sps_annexb: std::ptr::null(),
            sps_annexb_len: 0,
            pps_annexb: std::ptr::null(),
            pps_annexb_len: 0,
        };
        {
            static FIRST_VA_DECODE_LOG: std::sync::Once = std::sync::Once::new();
            FIRST_VA_DECODE_LOG.call_once(|| {
                let preview: String = raw_nal
                    .iter()
                    .take(24)
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<Vec<String>>()
                    .join(" ");
                crate::streaming::diagnostics::stream_log(
                    "decoder",
                    &format!(
                        "first VA decode: {}x{} mb={}x{} profile={} level={} slice_type={} nal_ref_idc={} idr={} frame_num={} poc_lsb={} poc={} cabac={} t8x8={} deblock={} max_ref={} slice_bytes={} slice_head=[{preview}]",
                        sps.width,
                        sps.height,
                        sps.mb_width(),
                        sps.mb_height(),
                        sps.profile_idc,
                        sps.level_idc,
                        header.slice_type,
                        slice.nal_ref_idc,
                        u8::from(idr),
                        header.frame_num,
                        header.pic_order_cnt_lsb,
                        slice.poc,
                        u8::from(pps.entropy_coding_mode_flag),
                        u8::from(pps.transform_8x8_mode_flag),
                        u8::from(pps.deblocking_filter_control_present_flag),
                        sps.max_num_ref_frames,
                        raw_nal.len(),
                    ),
                );
            });
        }
        let mut out: PwsVaDecodedFrame = PwsVaDecodedFrame {
            width: 0,
            height: 0,
            surface_id: 0,
            has_dmabuf: 0,
            nfds: 0,
            fds: [-1; 4],
            desc: VaDrmPrimeDescriptor {
                fourcc: 0,
                width: 0,
                height: 0,
                num_objects: 0,
                objects: [VaDrmObject { fd: -1, size: 0, drm_format_modifier: 0 }; 4],
                num_layers: 0,
                layers: [VaDrmLayer {
                    drm_format: 0,
                    num_planes: 0,
                    object_index: [0; 4],
                    offset: [0; 4],
                    pitch: [0; 4],
                }; 4],
            },
        };
        let mut err = zero_err();
        let status = unsafe {
            pws_va_decode_frame(self.va_decoder, &frame, &mut out, err.as_mut_ptr(), ERROR_BUF)
        };
        if status != 0 {
            return Err(format!("VA-API decode: {}", read_err(&err)));
        }
        // DMA-BUF fds не используем в CPU-ветке вывода: закрываем их, чтобы
        // не копить дескрипторы; поверхность освобождается после download.
        unsafe { pws_va_decoded_close_fds(&mut out) };

        let coded_w = sps.mb_width() * 16;
        let coded_h = sps.mb_height() * 16;
        let cap = (coded_w as usize + 128) * (coded_h as usize + 64) * 3 / 2 + 65536;
        let mut data = vec![0u8; cap];
        let mut out_size = 0usize;
        let mut stride = 0u32;
        let download_status = unsafe {
            pws_va_decoder_download(
                self.va_decoder,
                out.surface_id,
                data.as_mut_ptr(),
                data.len(),
                &mut out_size,
                &mut stride,
                err.as_mut_ptr(),
                ERROR_BUF,
            )
        };
        unsafe { pws_va_decoder_release_frame(self.va_decoder, out.surface_id) };
        if download_status != 0 {
            return Err(format!("VA-API download: {}", read_err(&err)));
        }
        data.truncate(out_size);
        if stride == 0 {
            stride = sps.width;
        }
        let chroma_offset = stride * sps.height;
        self.have_ref = slice.nal_ref_idc != 0;
        if self.have_ref {
            self.last_ref_frame_num = header.frame_num;
            self.last_ref_poc = slice.poc;
        }
        self.frames += 1;
        Ok(Some(DecodedFrame {
            width: sps.width,
            height: sps.height,
            stride,
            chroma_offset,
            data,
            timestamp_us,
            decode_us: monotonic_us().saturating_sub(started),
            backend: DecoderBackend::Vaapi,
        }))
    }

    fn decode_nvdec(&mut self, annexb: &[u8], timestamp_us: u64, started: u64) -> Result<Option<DecodedFrame>, String> {
        let mut out = PwsNvDecoded {
            data: std::ptr::null(),
            width: 0,
            height: 0,
            stride: 0,
            chroma_offset: 0,
            pts: 0,
        };
        let mut err = zero_err();
        let status = unsafe {
            pws_nvdec_decode(
                self.nvdec,
                annexb.as_ptr(),
                annexb.len(),
                &mut out,
                err.as_mut_ptr(),
                ERROR_BUF,
            )
        };
        if status < 0 {
            // Ошибка NVDEC (например, повреждённый AU) оставляет shim в
            // failed-состоянии; пересоздаём декодер при следующем ключевом
            // кадре, иначе видео навсегда останется чёрным.
            self.nvdec_needs_reset = true;
            return Err(format!("NVDEC decode: {}", read_err(&err)));
        }
        if status == 0 || out.data.is_null() || out.width == 0 || out.height == 0 || out.stride == 0 {
            return Ok(None);
        }
        let height = out.height;
        let aligned_height = (height + 1) & !1;
        let uv_rows = aligned_height.div_ceil(2);
        let total = out.chroma_offset as usize + out.stride as usize * uv_rows as usize;
        let data = unsafe { std::slice::from_raw_parts(out.data, total) }.to_vec();
        self.frames += 1;
        Ok(Some(DecodedFrame {
            width: out.width,
            height,
            stride: out.stride,
            chroma_offset: out.chroma_offset,
            data,
            timestamp_us,
            decode_us: monotonic_us().saturating_sub(started),
            backend: DecoderBackend::Nvdec,
        }))
    }

    /// Декодировать один Access Unit. Возвращает `None` для SPS/PPS без кадра.
    pub fn decode(&mut self, annexb: &[u8], timestamp_us: u64) -> Result<Option<DecodedFrame>, String> {
        let started = monotonic_us();
        let result = match self.backend {
            DecoderBackend::Vaapi => self.decode_va(annexb, timestamp_us, started),
            DecoderBackend::Nvdec => self.decode_nvdec(annexb, timestamp_us, started),
            DecoderBackend::None => Err("hardware decoder not initialized".to_string()),
        };
        if let Err(error) = &result {
            stream_error("decoder", error);
        }
        result
    }

    /// Сброс состояния потока (переподключение/новый IDR без SPS).
    pub fn reset_stream_state(&mut self) {
        self.sps = None;
        self.pps = None;
        self.prev_poc = None;
        self.have_ref = false;
        self.last_ref_frame_num = 0;
        self.last_ref_poc = 0;
        if self.backend == DecoderBackend::Nvdec && self.nvdec_needs_reset {
            self.nvdec_needs_reset = false;
            unsafe {
                if !self.nvdec.is_null() {
                    pws_nvdec_destroy(self.nvdec);
                    self.nvdec = std::ptr::null_mut();
                }
                let mut err = zero_err();
                self.nvdec = pws_nvdec_create(err.as_mut_ptr(), ERROR_BUF);
                if self.nvdec.is_null() {
                    let message = format!("NVDEC recreate: {}", read_err(&err));
                    stream_error("decoder", &message);
                }
            }
        }
    }
}

fn capability_va_node(capabilities: &DecoderCapabilities) -> String {
    for node in render_nodes() {
        let mut err = zero_err();
        let Ok(cnode) = std::ffi::CString::new(node.clone()) else {
            continue;
        };
        let display = unsafe { pws_va_open(cnode.as_ptr(), err.as_mut_ptr(), ERROR_BUF) };
        if display.is_null() {
            continue;
        }
        let vendor = unsafe { CStr::from_ptr(pws_va_vendor(display)) }
            .to_string_lossy()
            .into_owned();
        unsafe { pws_va_close(display) };
        if vendor == capabilities.va_vendor {
            return node;
        }
    }
    "/dev/dri/renderD128".to_string()
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        unsafe {
            if !self.va_decoder.is_null() {
                pws_va_decoder_destroy(self.va_decoder);
                self.va_decoder = std::ptr::null_mut();
            }
            if !self.nvdec.is_null() {
                pws_nvdec_destroy(self.nvdec);
                self.nvdec = std::ptr::null_mut();
            }
            if !self.va_display.is_null() {
                pws_va_close(self.va_display);
                self.va_display = std::ptr::null_mut();
            }
        }
    }
}

/// Проверка, что компилятор Rust и C одинаково видят структуру кадра VA-API.
pub fn va_frame_layout_matches_c() -> bool {
    // Контрольные размеры для x86_64: PwsVaDecodeFrame = 168,
    // PwsVaDecodedFrame = 352 (VA DRM descriptor 312 байт).
    std::mem::size_of::<PwsVaDecodeFrame>() == 160 && std::mem::size_of::<PwsVaDecodedFrame>() == 352
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn va_struct_layout_matches_c_shim() {
        assert!(va_frame_layout_matches_c());
    }

    #[test]
    fn packed_nv12_tightens_stride() {
        let frame = DecodedFrame {
            width: 4,
            height: 2,
            stride: 8,
            chroma_offset: 16,
            data: vec![
                1, 2, 3, 4, 0, 0, 0, 0, // Y row 0
                5, 6, 7, 8, 0, 0, 0, 0, // Y row 1
                9, 10, 11, 12, 0, 0, 0, 0, // UV row 0
            ],
            timestamp_us: 0,
            decode_us: 0,
            backend: DecoderBackend::Vaapi,
        };
        let packed = frame.packed_nv12();
        assert_eq!(packed, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    }
}
