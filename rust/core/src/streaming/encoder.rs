//! Кодирование видео на Host: системный VA-API (AMD/Intel) или NVENC (NVIDIA).
//!
//! C-мосты (`va_shim.c`, `nvenc_shim.c`) загружают драйверные библиотеки через
//! `dlopen`; в дистрибутив они не входят. Кодировщики переиспользуются в общем
//! пуле по ключу (разрешение, FPS, битрейт): клиенты с одинаковыми параметрами
//! получают один поток, разные — независимые экземпляры в пределах лимита
//! сессий GPU. B-frames=0, lookahead=0, CBR, SPS/PPS повторяются перед IDR.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

use crate::streaming::diagnostics::{stream_error, stream_log};
use crate::streaming::ffi::{gpu_vendors, monotonic_us, render_nodes, vendor_name};

const ERROR_BUF: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EncoderBackend {
    Vaapi,
    Nvenc,
    None,
}

impl EncoderBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Vaapi => "VA-API",
            Self::Nvenc => "NVENC",
            Self::None => "none",
        }
    }
}

/// Ключ общего потока кодирования.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamKey {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

impl StreamKey {
    pub fn new(width: u32, height: u32, fps: u32, bitrate_kbps: u32) -> Self {
        Self {
            width: (width + 1) & !1,
            height: (height + 1) & !1,
            fps: fps.max(1),
            bitrate_kbps: bitrate_kbps.max(300),
        }
    }

    pub fn bitrate_bps(&self) -> u32 {
        self.bitrate_kbps.saturating_mul(1000)
    }

    /// Управляемый интервал ключевых кадров: ~2 секунды, чтобы клиент мог
    /// восстановиться после потерь без частого роста битрейта.
    pub fn intra_period(&self) -> u32 {
        (self.fps * 2).max(1)
    }
}

/// Готовый закодированный кадр (Annex-B H.264, пригоден для RTP-пакетизации).
#[derive(Debug, Clone)]
pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub timestamp_us: u64,
    pub encode_us: u64,
}

unsafe extern "C" {
    fn pws_va_open(render_node: *const c_char, err: *mut c_char, err_len: usize) -> *mut c_void;
    fn pws_va_close(display: *mut c_void);
    fn pws_va_capabilities(
        display: *mut c_void,
        h264_enc: *mut c_int,
        h264_dec: *mut c_int,
        hevc_enc: *mut c_int,
        hevc_dec: *mut c_int,
        av1_enc: *mut c_int,
        av1_dec: *mut c_int,
    );
    fn pws_va_vendor(display: *mut c_void) -> *const c_char;
    fn pws_va_encoder_create(
        display: *mut c_void,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        intra_period: u32,
        err: *mut c_char,
        err_len: usize,
    ) -> *mut c_void;
    fn pws_va_encoder_destroy(encoder: *mut c_void);
    fn pws_va_encoder_set_bitrate(encoder: *mut c_void, bitrate_bps: u32);
    fn pws_va_encoder_request_keyframe(encoder: *mut c_void);
    fn pws_va_encode(
        encoder: *mut c_void,
        nv12: *const u8,
        nv12_size: usize,
        out_data: *mut *mut u8,
        out_size: *mut usize,
        out_keyframe: *mut c_int,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pws_free(pointer: *mut c_void);

    fn pws_nvenc_capabilities(h264_enc: *mut c_int, err: *mut c_char, err_len: usize) -> c_int;
    fn pws_nvenc_create(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        intra_period: u32,
        out: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pws_nvenc_destroy(encoder: *mut c_void);
    fn pws_nvenc_set_bitrate(encoder: *mut c_void, bitrate_bps: u32);
    fn pws_nvenc_request_keyframe(encoder: *mut c_void);
    fn pws_nvenc_encode(
        encoder: *mut c_void,
        nv12: *const u8,
        nv12_size: usize,
        out_data: *mut *mut u8,
        out_size: *mut usize,
        out_keyframe: *mut c_int,
        out_width: *mut u32,
        out_height: *mut u32,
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

/// Возможности и выбранный backend, полученные при зондировании системы.
#[derive(Debug, Clone)]
pub struct EncoderCapabilities {
    pub backend: EncoderBackend,
    pub vendor: String,
    pub va_vendor: String,
    pub nvenc_ok: bool,
    pub vaapi_ok: bool,
    pub reason_if_none: String,
    pub render_node: Option<String>,
}

fn preferred_order() -> Vec<EncoderBackend> {
    let vendor = gpu_vendors().into_iter().next().map(|(_, id)| id).unwrap_or(0);
    match vendor {
        0x10de => vec![EncoderBackend::Nvenc, EncoderBackend::Vaapi],
        0x1002 | 0x8086 => vec![EncoderBackend::Vaapi, EncoderBackend::Nvenc],
        _ => vec![EncoderBackend::Vaapi, EncoderBackend::Nvenc],
    }
}

fn probe_va(render_node: &str) -> Option<(*mut c_void, String)> {
    let mut err = zero_err();
    let cnode = std::ffi::CString::new(render_node).ok()?;
    let display = unsafe { pws_va_open(cnode.as_ptr(), err.as_mut_ptr(), ERROR_BUF) };
    if display.is_null() {
        return None;
    }
    let mut h264_enc: c_int = 0;
    let mut h264_dec: c_int = 0;
    let mut hevc_enc: c_int = 0;
    let mut hevc_dec: c_int = 0;
    let mut av1_enc: c_int = 0;
    let mut av1_dec: c_int = 0;
    unsafe {
        pws_va_capabilities(
            display,
            &mut h264_enc,
            &mut h264_dec,
            &mut hevc_enc,
            &mut hevc_dec,
            &mut av1_enc,
            &mut av1_dec,
        );
    }
    if h264_enc == 0 {
        unsafe { pws_va_close(display) };
        return None;
    }
    let vendor = unsafe { CStr::from_ptr(pws_va_vendor(display)) }
        .to_string_lossy()
        .into_owned();
    Some((display, vendor))
}

fn probe_nvenc() -> bool {
    let mut err = zero_err();
    let mut h264_enc: c_int = 0;
    let ok = unsafe { pws_nvenc_capabilities(&mut h264_enc, err.as_mut_ptr(), ERROR_BUF) } == 0;
    ok && h264_enc != 0
}

/// Проверка доступности аппаратного кодировщика без создания сессии.
pub fn detect_encoder() -> EncoderCapabilities {
    let nvenc_ok = probe_nvenc();
    let mut chosen_va: Option<(String, String)> = None;
    for node in render_nodes() {
        if let Some((display, vendor)) = probe_va(&node) {
            unsafe { pws_va_close(display) };
            chosen_va = Some((node, vendor));
            break;
        }
    }
    if chosen_va.is_none() {
        if let Some((display, vendor)) = probe_va("/dev/dri/renderD128") {
            unsafe { pws_va_close(display) };
            chosen_va = Some(("/dev/dri/renderD128".to_string(), vendor));
        }
    }
    let vaapi_ok = chosen_va.is_some();
    let mut backend = EncoderBackend::None;
    for candidate in preferred_order() {
        match candidate {
            EncoderBackend::Nvenc if nvenc_ok => {
                backend = EncoderBackend::Nvenc;
                break;
            }
            EncoderBackend::Vaapi if vaapi_ok => {
                backend = EncoderBackend::Vaapi;
                break;
            }
            _ => {}
        }
    }
    let vendor = gpu_vendors()
        .into_iter()
        .next()
        .map(|(name, id)| format!("{} ({name})", vendor_name(id)))
        .unwrap_or_else(|| "Unknown".to_string());
    let (va_vendor, render_node) = match chosen_va {
        Some((node, label)) => (label, Some(node)),
        None => (String::new(), None),
    };
    let reason_if_none = if backend == EncoderBackend::None {
        format!(
            "hardware H.264 encoder not found (GPU: {vendor}; NVENC: {}, VA-API: {}). \
             Install NVIDIA or VA-API drivers (mesa-va-drivers / intel-media-va-driver).",
            if nvenc_ok { "available" } else { "unavailable" },
            if vaapi_ok { "available" } else { "unavailable" },
        )
    } else {
        String::new()
    };
    EncoderCapabilities {
        backend,
        vendor,
        va_vendor,
        nvenc_ok,
        vaapi_ok,
        reason_if_none,
        render_node,
    }
}

/// Открытая backend-сессия кодирования (владеет VA display либо CUDA).
pub struct EncoderEngine {
    backend: EncoderBackend,
    va_display: *mut c_void,
    capabilities: EncoderCapabilities,
    max_sessions: usize,
}

// Указатель VA display используется только под внешней синхронизацией пула.
unsafe impl Send for EncoderEngine {}

impl EncoderEngine {
    pub fn open() -> Result<Self, String> {
        let capabilities = detect_encoder();
        if capabilities.backend == EncoderBackend::None {
            return Err(capabilities.reason_if_none.clone());
        }
        let mut va_display = std::ptr::null_mut();
        if capabilities.backend == EncoderBackend::Vaapi {
            if let Some(node) = capabilities.render_node.as_deref() {
                let mut err = zero_err();
                let cnode = std::ffi::CString::new(node)
                    .map_err(|_| "invalid DRM render node path".to_string())?;
                va_display = unsafe { pws_va_open(cnode.as_ptr(), err.as_mut_ptr(), ERROR_BUF) };
                if va_display.is_null() {
                    return Err(format!("VA-API: {}", read_err(&err)));
                }
            } else {
                return Err("VA-API: GPU render node not found".to_string());
            }
        }
        let max_sessions = match capabilities.backend {
            EncoderBackend::Nvenc => 4,
            EncoderBackend::Vaapi => 4,
            EncoderBackend::None => 0,
        };
        stream_log(
            "encoder",
            &format!(
                "selected backend {} (GPU: {}, VA: {}, up to {max_sessions} sessions)",
                capabilities.backend.label(),
                capabilities.vendor,
                capabilities.va_vendor
            ),
        );
        Ok(Self {
            backend: capabilities.backend,
            va_display,
            capabilities,
            max_sessions,
        })
    }

    pub fn capabilities(&self) -> &EncoderCapabilities {
        &self.capabilities
    }

    pub fn backend(&self) -> EncoderBackend {
        self.backend
    }

    pub fn vendor(&self) -> &str {
        &self.capabilities.vendor
    }

    pub fn max_sessions(&self) -> usize {
        self.max_sessions
    }

    /// Создать экземпляр кодировщика под ключ потока.
    fn create(&self, key: StreamKey, err: &mut [c_char; ERROR_BUF]) -> *mut c_void {
        match self.backend {
            EncoderBackend::Vaapi => unsafe {
                pws_va_encoder_create(
                    self.va_display,
                    key.width,
                    key.height,
                    key.fps,
                    key.bitrate_bps(),
                    key.intra_period(),
                    err.as_mut_ptr(),
                    ERROR_BUF,
                )
            },
            EncoderBackend::Nvenc => {
                let mut out: *mut c_void = std::ptr::null_mut();
                let status = unsafe {
                    pws_nvenc_create(
                        key.width,
                        key.height,
                        key.fps,
                        key.bitrate_bps(),
                        key.intra_period(),
                        &mut out,
                        err.as_mut_ptr(),
                        ERROR_BUF,
                    )
                };
                if status == 0 { out } else { std::ptr::null_mut() }
            }
            EncoderBackend::None => std::ptr::null_mut(),
        }
    }

    fn destroy(&self, encoder: *mut c_void) {
        if encoder.is_null() {
            return;
        }
        unsafe {
            match self.backend {
                EncoderBackend::Vaapi => pws_va_encoder_destroy(encoder),
                EncoderBackend::Nvenc => pws_nvenc_destroy(encoder),
                EncoderBackend::None => {}
            }
        }
    }

    fn set_bitrate(&self, encoder: *mut c_void, bitrate_bps: u32) {
        unsafe {
            match self.backend {
                EncoderBackend::Vaapi => pws_va_encoder_set_bitrate(encoder, bitrate_bps),
                EncoderBackend::Nvenc => pws_nvenc_set_bitrate(encoder, bitrate_bps),
                EncoderBackend::None => {}
            }
        }
    }

    fn request_keyframe(&self, encoder: *mut c_void) {
        unsafe {
            match self.backend {
                EncoderBackend::Vaapi => pws_va_encoder_request_keyframe(encoder),
                EncoderBackend::Nvenc => pws_nvenc_request_keyframe(encoder),
                EncoderBackend::None => {}
            }
        }
    }

    fn encode(
        &self,
        encoder: *mut c_void,
        key: StreamKey,
        nv12: &[u8],
    ) -> Result<(Vec<u8>, bool), String> {
        let mut err = zero_err();
        let mut out_data: *mut u8 = std::ptr::null_mut();
        let mut out_size: usize = 0;
        let mut keyframe: c_int = 0;
        let status = unsafe {
            match self.backend {
                EncoderBackend::Vaapi => pws_va_encode(
                    encoder,
                    nv12.as_ptr(),
                    nv12.len(),
                    &mut out_data,
                    &mut out_size,
                    &mut keyframe,
                    err.as_mut_ptr(),
                    ERROR_BUF,
                ),
                EncoderBackend::Nvenc => {
                    let mut out_w: u32 = 0;
                    let mut out_h: u32 = 0;
                    pws_nvenc_encode(
                        encoder,
                        nv12.as_ptr(),
                        nv12.len(),
                        &mut out_data,
                        &mut out_size,
                        &mut keyframe,
                        &mut out_w,
                        &mut out_h,
                        err.as_mut_ptr(),
                        ERROR_BUF,
                    )
                }
                EncoderBackend::None => -1,
            }
        };
        if status != 0 || out_data.is_null() {
            return Err(format!(
                "{} encode {}x{}: {}",
                self.backend.label(),
                key.width,
                key.height,
                read_err(&err)
            ));
        }
        let data = unsafe { std::slice::from_raw_parts(out_data, out_size) }.to_vec();
        unsafe { pws_free(out_data as *mut c_void) };
        Ok((data, keyframe != 0))
    }
}

impl Drop for EncoderEngine {
    fn drop(&mut self) {
        if !self.va_display.is_null() {
            unsafe { pws_va_close(self.va_display) };
            self.va_display = std::ptr::null_mut();
        }
    }
}

struct PoolStream {
    encoder: *mut c_void,
    refs: AtomicU32,
    key: StreamKey,
}

/// Общий пул кодировщиков Host.
pub struct EncoderPool {
    engine: EncoderEngine,
    streams: HashMap<StreamKey, PoolStream>,
    active_sessions: usize,
}

unsafe impl Send for EncoderPool {}

impl EncoderPool {
    pub fn open() -> Result<Self, String> {
        let engine = EncoderEngine::open()?;
        Ok(Self {
            engine,
            streams: HashMap::new(),
            active_sessions: 0,
        })
    }

    pub fn backend(&self) -> EncoderBackend {
        self.engine.backend()
    }

    pub fn capabilities(&self) -> &EncoderCapabilities {
        self.engine.capabilities()
    }

    pub fn stream_count(&self) -> usize {
        self.streams.len()
    }

    /// Занять/переиспользовать поток. Возвращает ключ для последующего release.
    pub fn acquire(&mut self, key: StreamKey) -> Result<StreamKey, String> {
        if let Some(stream) = self.streams.get(&key) {
            stream.refs.fetch_add(1, Ordering::AcqRel);
            return Ok(key);
        }
        if self.streams.len() >= self.engine.max_sessions() {
            return Err(format!(
                "hardware encoder session limit {}: {} streams already active",
                self.engine.backend().label(),
                self.streams.len()
            ));
        }
        let mut err = zero_err();
        let encoder = self.engine.create(key, &mut err);
        if encoder.is_null() {
            let message = format!(
                "{}: failed to create encoder {}x{}@{} ({} kbps): {}",
                self.engine.backend().label(),
                key.width,
                key.height,
                key.fps,
                key.bitrate_kbps,
                read_err(&err)
            );
            stream_error("encoder", &message);
            return Err(message);
        }
        stream_log(
            "encoder",
            &format!(
                "created stream {}x{}@{} ({} kbps), keyframe every {} frames",
                key.width,
                key.height,
                key.fps,
                key.bitrate_kbps,
                key.intra_period()
            ),
        );
        self.streams.insert(
            key,
            PoolStream {
                encoder,
                refs: AtomicU32::new(1),
                key,
            },
        );
        self.active_sessions += 1;
        Ok(key)
    }

    /// Сменить параметры потока без пересоздания, если он используется только
    /// этим клиентом; иначе создаётся/переиспользуется другой поток.
    pub fn rekey(&mut self, old_key: StreamKey, new_key: StreamKey) -> Result<StreamKey, String> {
        if old_key == new_key {
            return Ok(new_key);
        }
        if self.streams.contains_key(&new_key) {
            // Уже есть подходящий общий поток: переносим ссылку клиента на
            // него. Старую ссылку снимаем ровно один раз.
            self.release_internal(old_key);
            if let Some(existing) = self.streams.get(&new_key) {
                existing.refs.fetch_add(1, Ordering::AcqRel);
                return Ok(new_key);
            }
            return self.acquire(new_key);
        }
        let same_geometry = old_key.width == new_key.width
            && old_key.height == new_key.height
            && old_key.fps == new_key.fps;
        let solo = self
            .streams
            .get(&old_key)
            .map(|stream| stream.refs.load(Ordering::Acquire) == 1)
            .unwrap_or(false);
        // Менять битрейт на лету можно только у одиночного потока с теми же
        // разрешением и FPS; смена геометрии требует пересоздания кодировщика.
        if solo && same_geometry {
            let Some(mut stream) = self.streams.remove(&old_key) else {
                return Err("encoder stream disappeared while reconfiguring".to_string());
            };
            self.engine
                .set_bitrate(stream.encoder, new_key.bitrate_bps());
            stream.key = new_key;
            stream.refs.store(1, Ordering::Release);
            self.engine.request_keyframe(stream.encoder);
            self.streams.insert(new_key, stream);
            stream_log(
                "encoder",
                &format!(
                    "stream reconfigured to {}x{}@{} ({} kbps) without recreation",
                    new_key.width,
                    new_key.height,
                    new_key.fps,
                    new_key.bitrate_kbps
                ),
            );
            return Ok(new_key);
        }
        // Поток общий: снимаем одну ссылку и занимаем/создаём новый.
        self.release_internal(old_key);
        match self.acquire(new_key) {
            Ok(actual) => Ok(actual),
            Err(error) => {
                // Возвращаем старую ссылку, чтобы HostVideoPeer.key остался
                // валидным и клиент не потерял кодировщик из-за неудачной смены.
                let _ = self.acquire(old_key);
                Err(error)
            }
        }
    }

    /// Освободить ссылку на поток; при нуле ссылок кодировщик закрывается.
    pub fn release(&mut self, key: StreamKey) {
        self.release_internal(key);
    }

    fn release_internal(&mut self, key: StreamKey) -> bool {
        let remove = match self.streams.get(&key) {
            Some(stream) => {
                let previous = stream.refs.fetch_sub(1, Ordering::AcqRel);
                previous <= 1
            }
            None => false,
        };
        if remove {
            if let Some(stream) = self.streams.remove(&key) {
                self.engine.destroy(stream.encoder);
                self.active_sessions = self.active_sessions.saturating_sub(1);
                stream_log("encoder", &format!("stream {}x{}@{} closed", key.width, key.height, key.fps));
                return true;
            }
        }
        false
    }

    /// Принудительный ключевой кадр (PLI/FIR от клиента).
    pub fn request_keyframe(&mut self, key: StreamKey) {
        if let Some(stream) = self.streams.get(&key) {
            self.engine.request_keyframe(stream.encoder);
        }
    }

    /// Закодировать один NV12-кадр размера key.width×key.height.
    pub fn encode(&mut self, key: StreamKey, nv12: &[u8], timestamp_us: u64) -> Result<EncodedFrame, String> {
        let Some(stream) = self.streams.get(&key) else {
            return Err(format!(
                "stream {}x{}@{} is not leased in the encoder pool",
                key.width, key.height, key.fps
            ));
        };
        let expected = (key.width as usize) * (key.height as usize) * 3 / 2;
        if nv12.len() < expected {
            return Err(format!(
                "NV12 frame too short: {} < {expected} for {}x{}",
                nv12.len(),
                key.width,
                key.height
            ));
        }
        let started = monotonic_us();
        let (data, keyframe) = self.engine.encode(stream.encoder, key, nv12)?;
        let elapsed = monotonic_us().saturating_sub(started);
        Ok(EncodedFrame {
            data,
            keyframe,
            width: key.width,
            height: key.height,
            fps: key.fps,
            timestamp_us,
            encode_us: elapsed,
        })
    }
}

impl Drop for EncoderPool {
    fn drop(&mut self) {
        let keys: Vec<StreamKey> = self.streams.keys().copied().collect();
        for key in keys {
            if let Some(stream) = self.streams.remove(&key) {
                self.engine.destroy(stream.encoder);
            }
        }
        self.active_sessions = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_key_normalizes_and_derives_params() {
        let key = StreamKey::new(1281, 721, 60, 6000);
        assert_eq!(key.width, 1282);
        assert_eq!(key.height, 722);
        assert_eq!(key.bitrate_bps(), 6_000_000);
        assert_eq!(key.intra_period(), 120);
        assert_eq!(key, StreamKey::new(1282, 722, 60, 6000));
    }

    #[test]
    fn backend_order_prefers_vendor() {
        let order = preferred_order();
        assert_eq!(order.len(), 2);
        assert!(order.contains(&EncoderBackend::Vaapi));
        assert!(order.contains(&EncoderBackend::Nvenc));
    }
}
