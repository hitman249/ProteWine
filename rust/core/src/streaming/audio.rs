//! Аудиостриминг: захват системного звука PipeWire, кодирование и декодирование
//! Opus (48 кГц, стерео, low-delay) и вывод звука на клиенте.
//!
//! libopus, libpipewire, libpulse-simple и libasound подключаются через `dlopen`
//! и не входят в дистрибутив. Один закодированный Opus-поток на Host
//! транслируется всем клиентам с одинаковыми аудионастройками.

use std::collections::VecDeque;
use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use crate::streaming::diagnostics::{stream_error, stream_log};
use crate::streaming::ffi::{DynamicLibrary, system_library};

pub const AUDIO_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u32 = 2;
/// 20 мс — стандартный кадр Opus, минимальная задержка при хорошей компрессии.
pub const OPUS_FRAME_SAMPLES: usize = 960;
pub const OPUS_FRAME_MS: u32 = 20;
/// 128 кбит/с CBR stereo — резерв полосы уже учтён Quality Controller.
pub const DEFAULT_OPUS_BITRATE: i32 = 128_000;

const OPUS_APPLICATION_RESTRICTED_LOWDELAY: c_int = 2051;
const OPUS_SET_BITRATE_REQUEST: c_int = 4002;
const OPUS_SET_VBR_REQUEST: c_int = 4006;
const OPUS_SET_COMPLEXITY_REQUEST: c_int = 4010;
const OPUS_SET_INBAND_FEC_REQUEST: c_int = 4012;
const OPUS_SET_PACKET_LOSS_PERC_REQUEST: c_int = 4014;
const OPUS_SET_SIGNAL_REQUEST: c_int = 4024;
const OPUS_SIGNAL_MUSIC: c_int = 3002;

type OpusEncoderCreateFn =
    unsafe extern "C" fn(c_int, c_int, c_int, *mut c_int) -> *mut c_void;
type OpusDecoderCreateFn =
    unsafe extern "C" fn(c_int, c_int, *mut c_int) -> *mut c_void;
type OpusEncodeFloatFn = unsafe extern "C" fn(
    *mut c_void,
    *const f32,
    c_int,
    *mut u8,
    c_int,
) -> c_int;
type OpusDecodeFloatFn = unsafe extern "C" fn(
    *mut c_void,
    *const u8,
    c_int,
    *mut f32,
    c_int,
    c_int,
) -> c_int;
type OpusCtlFn = unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int;
type OpusDestroyFn = unsafe extern "C" fn(*mut c_void);
type OpusPacketSamplesFn = unsafe extern "C" fn(*const u8, c_int, c_int) -> c_int;

#[derive(Clone, Copy)]
struct OpusApi {
    encoder_create: OpusEncoderCreateFn,
    decoder_create: OpusDecoderCreateFn,
    encode_float: OpusEncodeFloatFn,
    decode_float: OpusDecodeFloatFn,
    encoder_ctl: OpusCtlFn,
    encoder_destroy: OpusDestroyFn,
    decoder_destroy: OpusDestroyFn,
    packet_get_nb_samples: OpusPacketSamplesFn,
}

fn opus_api() -> Result<&'static OpusApi, String> {
    static API: std::sync::OnceLock<Result<OpusApi, String>> = std::sync::OnceLock::new();
    let result = API.get_or_init(|| {
        let library = system_library("opus", &["libopus.so.0", "libopus.so"])
            .map_err(|error| format!("libopus: {error}"))?;
        let api = unsafe {
            OpusApi {
                encoder_create: library
                    .function::<OpusEncoderCreateFn>("opus_encoder_create")
                    .map_err(|error| format!("libopus: {error}"))?,
                decoder_create: library
                    .function::<OpusDecoderCreateFn>("opus_decoder_create")
                    .map_err(|error| format!("libopus: {error}"))?,
                encode_float: library
                    .function::<OpusEncodeFloatFn>("opus_encode_float")
                    .map_err(|error| format!("libopus: {error}"))?,
                decode_float: library
                    .function::<OpusDecodeFloatFn>("opus_decode_float")
                    .map_err(|error| format!("libopus: {error}"))?,
                encoder_ctl: library
                    .function::<OpusCtlFn>("opus_encoder_ctl")
                    .map_err(|error| format!("libopus: {error}"))?,
                encoder_destroy: library
                    .function::<OpusDestroyFn>("opus_encoder_destroy")
                    .map_err(|error| format!("libopus: {error}"))?,
                decoder_destroy: library
                    .function::<OpusDestroyFn>("opus_decoder_destroy")
                    .map_err(|error| format!("libopus: {error}"))?,
                packet_get_nb_samples: library
                    .function::<OpusPacketSamplesFn>("opus_packet_get_nb_samples")
                    .map_err(|error| format!("libopus: {error}"))?,
            }
        };
        Ok(api)
    });
    result.as_ref().map_err(|error| error.clone())
}

/// Кодировщик Opus (low-delay, CBR, 48 кГц стерео).
pub struct OpusEncoder {
    api: &'static OpusApi,
    encoder: *mut c_void,
}

unsafe impl Send for OpusEncoder {}

impl OpusEncoder {
    pub fn new(bitrate_bps: i32) -> Result<Self, String> {
        let api = opus_api()?;
        let mut error: c_int = 0;
        let encoder = unsafe {
            (api.encoder_create)(
                AUDIO_RATE as c_int,
                AUDIO_CHANNELS as c_int,
                OPUS_APPLICATION_RESTRICTED_LOWDELAY,
                &mut error,
            )
        };
        if encoder.is_null() || error != 0 {
            return Err(format!("opus_encoder_create: error {error}"));
        }
        unsafe {
            (api.encoder_ctl)(encoder, OPUS_SET_BITRATE_REQUEST, bitrate_bps.max(32_000));
            (api.encoder_ctl)(encoder, OPUS_SET_VBR_REQUEST, 0i32);
            (api.encoder_ctl)(encoder, OPUS_SET_COMPLEXITY_REQUEST, 5i32);
            (api.encoder_ctl)(encoder, OPUS_SET_INBAND_FEC_REQUEST, 0i32);
            (api.encoder_ctl)(encoder, OPUS_SET_PACKET_LOSS_PERC_REQUEST, 0i32);
            (api.encoder_ctl)(encoder, OPUS_SET_SIGNAL_REQUEST, OPUS_SIGNAL_MUSIC);
        }
        Ok(Self { api, encoder })
    }

    /// Кодировать ровно `OPUS_FRAME_SAMPLES` стерео-кадров (960 фреймов =
    /// 1920 f32-сэмплов). Возвращает Opus-пакет.
    pub fn encode(&mut self, pcm: &[f32]) -> Result<Vec<u8>, String> {
        if pcm.len() != OPUS_FRAME_SAMPLES * AUDIO_CHANNELS as usize {
            return Err(format!(
                "Opus: invalid frame size {} (expected {})",
                pcm.len(),
                OPUS_FRAME_SAMPLES * AUDIO_CHANNELS as usize
            ));
        }
        let mut output = vec![0u8; 4000];
        let size = unsafe {
            (self.api.encode_float)(
                self.encoder,
                pcm.as_ptr(),
                OPUS_FRAME_SAMPLES as c_int,
                output.as_mut_ptr(),
                output.len() as c_int,
            )
        };
        if size < 0 {
            return Err(format!("opus_encode_float: error {size}"));
        }
        output.truncate(size as usize);
        Ok(output)
    }
}

impl Drop for OpusEncoder {
    fn drop(&mut self) {
        unsafe { (self.api.encoder_destroy)(self.encoder) };
    }
}

/// Декодер Opus для клиента.
pub struct OpusDecoder {
    api: &'static OpusApi,
    decoder: *mut c_void,
}

unsafe impl Send for OpusDecoder {}

impl OpusDecoder {
    pub fn new() -> Result<Self, String> {
        let api = opus_api()?;
        let mut error: c_int = 0;
        let decoder = unsafe {
            (api.decoder_create)(
                AUDIO_RATE as c_int,
                AUDIO_CHANNELS as c_int,
                &mut error,
            )
        };
        if decoder.is_null() || error != 0 {
            return Err(format!("opus_decoder_create: error {error}"));
        }
        Ok(Self { api, decoder })
    }

    /// Декодировать Opus-пакет в f32 PCM; возвращает interleaved stereo.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<f32>, String> {
        let max_samples = 5760usize; // максимальный кадр Opus 120 мс
        let mut pcm = vec![0f32; max_samples * AUDIO_CHANNELS as usize];
        let frames = unsafe {
            (self.api.decode_float)(
                self.decoder,
                packet.as_ptr(),
                packet.len() as c_int,
                pcm.as_mut_ptr(),
                max_samples as c_int,
                0,
            )
        };
        if frames < 0 {
            return Err(format!("opus_decode_float: error {frames}"));
        }
        pcm.truncate(frames as usize * AUDIO_CHANNELS as usize);
        Ok(pcm)
    }

    /// Декодирует строго 20-мс кадр; иная длительность — ошибка потока.
    pub fn decode_20ms(&mut self, packet: &[u8]) -> Result<Vec<f32>, String> {
        let samples = unsafe {
            (self.api.packet_get_nb_samples)(
                packet.as_ptr(),
                packet.len() as c_int,
                AUDIO_RATE as c_int,
            )
        };
        if samples < 0 {
            return Err(format!("opus_packet_get_nb_samples: error {samples}"));
        }
        if samples != OPUS_FRAME_SAMPLES as c_int {
            return Err(format!("opus: unexpected frame duration {samples}"));
        }
        self.decode(packet)
    }
}

impl Drop for OpusDecoder {
    fn drop(&mut self) {
        unsafe { (self.api.decoder_destroy)(self.decoder) };
    }
}

/// Закодированный аудиокадр для RTP-пакетизации.
#[derive(Debug, Clone)]
pub struct EncodedAudioFrame {
    pub data: Vec<u8>,
    pub samples: u32,
}

/// Очередь захваченного PCM с ограничением размера (без накопления задержки).
struct PcmQueue {
    chunks: Mutex<VecDeque<Vec<f32>>>,
    ready: Condvar,
    max_chunks: usize,
}

impl PcmQueue {
    fn new(max_chunks: usize) -> Self {
        Self {
            chunks: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
            max_chunks: max_chunks.max(2),
        }
    }

    fn push(&self, chunk: Vec<f32>) {
        let mut guard = self.chunks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while guard.len() >= self.max_chunks {
            guard.pop_front();
        }
        guard.push_back(chunk);
        self.ready.notify_all();
    }

    fn pop(&self, timeout: Duration) -> Option<Vec<f32>> {
        let mut guard = self.chunks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.is_empty() {
            let (next, _) = self
                .ready
                .wait_timeout(guard, timeout)
                .unwrap_or_else(|error| error.into_inner());
            guard = next;
        }
        guard.pop_front()
    }

    fn clear(&self) {
        self.chunks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

type PwAudioCallback =
    unsafe extern "C" fn(user: *mut c_void, samples: *const f32, frames: u32, channels: u32, rate: u32);

unsafe extern "C" {
    fn pws_pw_audio_start(
        rate: u32,
        channels: u32,
        callback: PwAudioCallback,
        user: *mut c_void,
        error: *mut c_char,
        error_len: usize,
    ) -> *mut c_void;
    fn pws_pw_audio_stop(handle: *mut c_void);
    fn pws_pw_audio_failed(handle: *const c_void) -> u32;
}

unsafe extern "C" fn pw_audio_callback(
    user: *mut c_void,
    samples: *const f32,
    frames: u32,
    channels: u32,
    rate: u32,
) {
    if user.is_null() || samples.is_null() || frames == 0 || channels != AUDIO_CHANNELS || rate != AUDIO_RATE {
        return;
    }
    let queue = unsafe { &*(user as *const PcmQueue) };
    let count = frames as usize * channels as usize;
    let data = unsafe { std::slice::from_raw_parts(samples, count) };
    queue.push(data.to_vec());
}

/// Запущенный захват звука PipeWire.
pub struct PipeWireAudioCapture {
    queue: Arc<PcmQueue>,
    handle: *mut c_void,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

unsafe impl Send for PipeWireAudioCapture {}
unsafe impl Sync for PipeWireAudioCapture {}

impl PipeWireAudioCapture {
    pub fn start() -> Result<Self, String> {
        let queue = Arc::new(PcmQueue::new(8));
        let queue_ptr = Arc::as_ptr(&queue) as *mut c_void;
        let mut error_buffer = [0 as c_char; 512];
        let handle = unsafe {
            pws_pw_audio_start(
                AUDIO_RATE,
                AUDIO_CHANNELS,
                pw_audio_callback,
                queue_ptr,
                error_buffer.as_mut_ptr(),
                error_buffer.len(),
            )
        };
        if handle.is_null() {
            let message = unsafe { c_buffer_to_string(&error_buffer) };
            return Err(format!(
                "PipeWire audio capture: {}",
                if message.is_empty() { "stream not created".to_string() } else { message }
            ));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let handle_addr = handle as usize;
        let thread_queue = queue.clone();
        let join = std::thread::Builder::new()
            .name("pw-stream-audio-mon".to_string())
            .spawn(move || {
                while !thread_stop.load(Ordering::Acquire) {
                    if unsafe { pws_pw_audio_failed(handle_addr as *const c_void) } != 0 {
                        stream_error("audio", "PipeWire audio stream entered error state");
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = thread_queue;
            })
            .map_err(|error| {
                unsafe { pws_pw_audio_stop(handle) };
                format!("audio monitor stream: {error}")
            })?;
        Ok(Self {
            queue,
            handle,
            stop,
            join: Some(join),
        })
    }

    pub fn pop_chunk(&self, timeout: Duration) -> Option<Vec<f32>> {
        self.queue.pop(timeout)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Сначала останавливаем монитор, который читает handle_addr, и только
        // затем освобождаем handle в pws_pw_audio_stop (иначе use-after-free).
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        if !self.handle.is_null() {
            unsafe { pws_pw_audio_stop(self.handle) };
            self.handle = std::ptr::null_mut();
        }
        self.queue.clear();
    }
}

impl Drop for PipeWireAudioCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe fn c_buffer_to_string(buffer: &[c_char]) -> String {
    let bytes: Vec<u8> = buffer
        .iter()
        .take_while(|&&value| value != 0)
        .map(|&value| value as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Рабочий поток аудио Host: захват → нарезка 20 мс → Opus → широковещательный
/// канал. Возвращает поток, приёмник кадров и объект остановки.
pub struct HostAudioEngine {
    receiver: mpsc::Receiver<EncodedAudioFrame>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl HostAudioEngine {
    pub fn start(bitrate_bps: i32) -> Result<Self, String> {
        let capture = PipeWireAudioCapture::start()?;
        let mut encoder = OpusEncoder::new(bitrate_bps)?;
        let (sender, receiver) = mpsc::channel::<EncodedAudioFrame>();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let join = std::thread::Builder::new()
            .name("pw-stream-audio".to_string())
            .spawn(move || {
                let frame_samples = OPUS_FRAME_SAMPLES * AUDIO_CHANNELS as usize;
                let mut leftover: Vec<f32> = Vec::new();
                while !thread_stop.load(Ordering::Acquire) {
                    let Some(chunk) = capture.pop_chunk(Duration::from_millis(50)) else {
                        continue;
                    };
                    leftover.extend_from_slice(&chunk);
                    while leftover.len() >= frame_samples {
                        let frame: Vec<f32> = leftover.drain(..frame_samples).collect();
                        match encoder.encode(&frame) {
                            Ok(data) => {
                                if sender.send(EncodedAudioFrame {
                                    data,
                                    samples: OPUS_FRAME_SAMPLES as u32,
                                }).is_err() {
                                    break;
                                }
                            }
                            Err(error) => stream_error("audio", &error),
                        }
                    }
                    // Защита от накопления: не держим больше 4 кадров.
                    if leftover.len() > frame_samples * 4 {
                        let excess = leftover.len() - frame_samples * 4;
                        leftover.drain(..excess);
                    }
                }
            })
            .map_err(|error| format!("audio stream: {error}"))?;
        Ok(Self {
            receiver,
            stop,
            join: Some(join),
        })
    }

    pub fn try_recv(&self) -> Option<EncodedAudioFrame> {
        self.receiver.try_recv().ok()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<EncodedAudioFrame> {
        self.receiver.recv_timeout(timeout).ok()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for HostAudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

/* ───────────────────── Вывод звука на клиенте ───────────────────── */

struct PcmPlaybackQueue {
    chunks: Mutex<VecDeque<Vec<i16>>>,
    ready: Condvar,
    max_chunks: usize,
}

impl PcmPlaybackQueue {
    fn new(max_chunks: usize) -> Self {
        Self {
            chunks: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
            max_chunks: max_chunks.max(2),
        }
    }

    fn push(&self, chunk: Vec<i16>) {
        let mut guard = self.chunks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while guard.len() >= self.max_chunks {
            guard.pop_front();
        }
        guard.push_back(chunk);
        self.ready.notify_all();
    }

    fn pop(&self, timeout: Duration) -> Option<Vec<i16>> {
        let mut guard = self.chunks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.is_empty() {
            let (next, _) = self
                .ready
                .wait_timeout(guard, timeout)
                .unwrap_or_else(|error| error.into_inner());
            guard = next;
        }
        guard.pop_front()
    }

    fn clear(&self) {
        self.chunks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    }
}

#[derive(Clone, Copy)]
struct PulseApi {
    new: unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        c_int,
        *const c_char,
        *const c_char,
        *const PaSampleSpec,
        *const c_void,
        *const c_void,
        *mut c_int,
    ) -> *mut c_void,
    write: unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int,
    flush: unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int,
    free: unsafe extern "C" fn(*mut c_void),
}

#[repr(C)]
struct PaSampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

fn pulse_api() -> Option<&'static PulseApi> {
    static API: std::sync::OnceLock<Option<PulseApi>> = std::sync::OnceLock::new();
    API.get_or_init(|| {
        let library = DynamicLibrary::open(&["libpulse-simple.so.0", "libpulse-simple.so"]).ok()?;
        let api = unsafe {
            PulseApi {
                new: library
                    .function_optional::<unsafe extern "C" fn(
                        *const c_char,
                        *const c_char,
                        c_int,
                        *const c_char,
                        *const c_char,
                        *const PaSampleSpec,
                        *const c_void,
                        *const c_void,
                        *mut c_int,
                    ) -> *mut c_void>("pa_simple_new")?,
                write: library
                    .function_optional::<unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int>("pa_simple_write")?,
                flush: library
                    .function_optional::<unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int>("pa_simple_flush")?,
                free: library.function_optional::<unsafe extern "C" fn(*mut c_void)>("pa_simple_free")?,
            }
        };
        // Держим библиотеку в утечке: символы живут до конца процесса.
        std::mem::forget(library);
        Some(api)
    }).as_ref()
}

#[derive(Clone, Copy)]
struct AlsaApi {
    open: unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int,
    set_params: unsafe extern "C" fn(*mut c_void, c_int, c_int, u32, u32, c_int, u32) -> c_int,
    writei: unsafe extern "C" fn(*mut c_void, *const c_void, usize) -> isize,
    recover: unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int,
    close: unsafe extern "C" fn(*mut c_void) -> c_int,
    drop: unsafe extern "C" fn(*mut c_void) -> c_int,
    prepare: unsafe extern "C" fn(*mut c_void) -> c_int,
}

fn alsa_api() -> Option<&'static AlsaApi> {
    static API: std::sync::OnceLock<Option<AlsaApi>> = std::sync::OnceLock::new();
    API.get_or_init(|| {
        let library = DynamicLibrary::open(&["libasound.so.2", "libasound.so"]).ok()?;
        let api = unsafe {
            AlsaApi {
                open: library
                    .function_optional::<unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int>("snd_pcm_open")?,
                set_params: library
                    .function_optional::<unsafe extern "C" fn(*mut c_void, c_int, c_int, u32, u32, c_int, u32) -> c_int>("snd_pcm_set_params")?,
                writei: library
                    .function_optional::<unsafe extern "C" fn(*mut c_void, *const c_void, usize) -> isize>("snd_pcm_writei")?,
                recover: library
                    .function_optional::<unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int>("snd_pcm_recover")?,
                close: library
                    .function_optional::<unsafe extern "C" fn(*mut c_void) -> c_int>("snd_pcm_close")?,
                drop: library
                    .function_optional::<unsafe extern "C" fn(*mut c_void) -> c_int>("snd_pcm_drop")?,
                prepare: library
                    .function_optional::<unsafe extern "C" fn(*mut c_void) -> c_int>("snd_pcm_prepare")?,
            }
        };
        std::mem::forget(library);
        Some(api)
    }).as_ref()
}

enum OutputSink {
    Pulse { api: &'static PulseApi, stream: *mut c_void },
    Alsa { api: &'static AlsaApi, pcm: *mut c_void },
    Silent,
}

impl OutputSink {
    fn open() -> Self {
        if let Some(api) = pulse_api() {
            let application = CString::new("ProteWine").ok();
            let stream_name = CString::new("Game stream audio").ok();
            if let (Some(application), Some(stream_name)) = (application, stream_name) {
                let spec = PaSampleSpec {
                    format: 3, // PA_SAMPLE_S16LE
                    rate: AUDIO_RATE,
                    channels: AUDIO_CHANNELS as u8,
                };
                let mut error: c_int = 0;
                let stream = unsafe {
                    (api.new)(
                        std::ptr::null(),
                        application.as_ptr(),
                        1, // PA_STREAM_PLAYBACK
                        std::ptr::null(),
                        stream_name.as_ptr(),
                        &spec,
                        std::ptr::null(),
                        std::ptr::null(),
                        &mut error,
                    )
                };
                if !stream.is_null() {
                    return Self::Pulse { api, stream };
                }
            }
        }
        if let Some(api) = alsa_api() {
            let Ok(device) = CString::new("default") else {
                return Self::Silent;
            };
            let mut pcm: *mut c_void = std::ptr::null_mut();
            let code = unsafe { (api.open)(&mut pcm, device.as_ptr(), 0, 0) };
            if code >= 0 && !pcm.is_null() {
                let configured = unsafe {
                    (api.set_params)(pcm, 2, 3, AUDIO_CHANNELS, AUDIO_RATE, 1, 40_000)
                };
                if configured >= 0 {
                    return Self::Alsa { api, pcm };
                }
                unsafe {
                    (api.close)(pcm);
                }
            }
        }
        Self::Silent
    }

    fn write(&mut self, samples: &[i16]) {
        match self {
            Self::Pulse { api, stream } => {
                let mut error: c_int = 0;
                let bytes = std::mem::size_of_val(samples);
                let code = unsafe {
                    (api.write)(
                        *stream,
                        samples.as_ptr() as *const c_void,
                        bytes,
                        &mut error,
                    )
                };
                if code < 0 {
                    log::debug!("[streaming/audio] Pulse write failed: {error}");
                }
            }
            Self::Alsa { api, pcm } => {
                let frames = samples.len() / AUDIO_CHANNELS as usize;
                let code = unsafe {
                    (api.writei)(*pcm, samples.as_ptr() as *const c_void, frames)
                };
                if code < 0 {
                    let recovered = unsafe { (api.recover)(*pcm, code as c_int, 1) };
                    if recovered < 0 {
                        let _ = unsafe { (api.drop)(*pcm) };
                        let _ = unsafe { (api.prepare)(*pcm) };
                    }
                }
            }
            Self::Silent => {}
        }
    }

    fn close(&mut self) {
        match self {
            Self::Pulse { api, stream } => unsafe {
                let mut error: c_int = 0;
                (api.flush)(*stream, &mut error);
                (api.free)(*stream);
            },
            Self::Alsa { api, pcm } => unsafe {
                (api.drop)(*pcm);
                (api.close)(*pcm);
            },
            Self::Silent => {}
        }
    }
}

/// Плеер клиента: отдельный поток пишет PCM в PulseAudio/PipeWire или ALSA.
pub struct ClientAudioOutput {
    queue: Arc<PcmPlaybackQueue>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl ClientAudioOutput {
    pub fn start() -> Self {
        let queue = Arc::new(PcmPlaybackQueue::new(4));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_queue = queue.clone();
        let thread_stop = stop.clone();
        let join = std::thread::Builder::new()
            .name("pw-stream-audio-out".to_string())
            .spawn(move || {
                let mut sink = OutputSink::open();
                while !thread_stop.load(Ordering::Acquire) {
                    if let Some(chunk) = thread_queue.pop(Duration::from_millis(50)) {
                        sink.write(&chunk);
                    }
                }
                sink.close();
            })
            .ok();
        Self {
            queue,
            stop,
            join,
        }
    }

    pub fn push(&self, samples: Vec<i16>) {
        self.queue.push(samples);
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.queue.clear();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for ClientAudioOutput {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Преобразование f32 PCM Opus-декодера в i16 (с мягким клиппингом).
pub fn float_to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|value| {
            let scaled = (value.clamp(-1.0, 1.0) * 32767.0).round();
            scaled as i16
        })
        .collect()
}

/// Проверка доступности Opus для диагностики.
pub fn opus_available() -> bool {
    opus_api().is_ok()
}

/// Проверка PipeWire для диагностики.
pub fn pipewire_available() -> bool {
    system_library("pipewire", &["libpipewire-0.3.so.0"]).is_ok()
}

/// Сообщить в журнал причину недоступности аудиобэкенда.
pub fn report_audio_problem(error: &str) {
    stream_log("audio", &format!("audio unavailable: {error}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_conversion_clips_range() {
        let pcm = float_to_i16(&[0.0, 1.0, -1.0, 2.0, -2.0]);
        assert_eq!(pcm[0], 0);
        assert_eq!(pcm[1], 32767);
        assert_eq!(pcm[2], -32767);
        assert_eq!(pcm[3], 32767);
        assert_eq!(pcm[4], -32767);
    }

    #[test]
    fn pcm_queue_drops_oldest_when_full() {
        let queue = PcmQueue::new(2);
        queue.push(vec![1.0]);
        queue.push(vec![2.0]);
        queue.push(vec![3.0]);
        let first = queue.pop(Duration::from_millis(1));
        let second = queue.pop(Duration::from_millis(1));
        assert_eq!(first, Some(vec![2.0]));
        assert_eq!(second, Some(vec![3.0]));
    }

    #[test]
    fn opus_roundtrip_when_library_present() {
        if !opus_available() {
            return;
        }
        let mut encoder = OpusEncoder::new(DEFAULT_OPUS_BITRATE).unwrap();
        let mut decoder = OpusDecoder::new().unwrap();
        let mut pcm = vec![0.0f32; OPUS_FRAME_SAMPLES * AUDIO_CHANNELS as usize];
        for (index, value) in pcm.iter_mut().enumerate() {
            let t = index as f32 / AUDIO_RATE as f32;
            *value = (t * 440.0 * 2.0 * std::f32::consts::PI).sin() * 0.25;
        }
        let packet = encoder.encode(&pcm).unwrap();
        assert!(packet.len() >= 3 && packet.len() < 4000);
        let decoded = decoder.decode(&packet).unwrap();
        assert_eq!(decoded.len(), pcm.len());
        let energy: f32 = decoded.iter().map(|value| value * value).sum();
        assert!(energy > 1.0, "decoded signal must not be silence");
    }
}
