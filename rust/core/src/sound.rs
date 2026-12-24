//! Короткие звуковые эффекты интерфейса: MP3-фрагменты встроены в бинарь,
//! декодируются в PCM через `mp3dec` и проигрываются в отдельном потоке.
//!
//! Аудио-библиотеки подключаются динамически (`libasound.so.2`, затем
//! `libpulse-simple.so.0`): приложение не получает жёсткой зависимости от
//! ALSA/PulseAudio при линковке и молча работает без звука, если устройство
//! или библиотека недоступны. Громкость задаётся в процентах и применяется
//! только к собственному потоку приложения — системный микшер не меняется.

use std::ffi::{CStr, CString, c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use mp3dec::{Decoder, FrameInfo, MAX_SAMPLES_PER_FRAME};

/// Громкость звуковых эффектов по умолчанию, проценты.
pub const DEFAULT_VOLUME: f32 = 50.0;

/// Звук подтверждения Enter/OK.
const ENTER_MP3: &[u8] = include_bytes!("../../../assets/sounds/enter.mp3");
/// Звук перемещения по пунктам меню.
const SELECT_MP3: &[u8] = include_bytes!("../../../assets/sounds/select.mp3");

/// SND_PCM_FORMAT_S16_LE из `alsa/pcm.h`.
const ALSA_FORMAT_S16_LE: c_int = 2;
/// SND_PCM_ACCESS_RW_INTERLEAVED из `alsa/pcm.h`.
const ALSA_ACCESS_RW_INTERLEAVED: c_int = 3;
/// SND_PCM_STREAM_PLAYBACK из `alsa/pcm.h`.
const ALSA_STREAM_PLAYBACK: c_int = 0;
/// Requested latency for `snd_pcm_set_params`, microseconds.
const ALSA_LATENCY_US: c_uint = 100_000;
/// Количество кадров в одном неблокирующем куске записи.
const ALSA_CHUNK_FRAMES: usize = 512;

/// PA_STREAM_PLAYBACK из `pulse/def.h`.
const PA_STREAM_PLAYBACK: c_int = 1;
/// PA_SAMPLE_S16LE из `pulse/sample.h`.
const PA_SAMPLE_S16LE: c_int = 3;
const PULSE_CHUNK_FRAMES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ClipKind {
    Enter,
    Select,
}

impl ClipKind {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "enter" => Some(Self::Enter),
            "select" => Some(Self::Select),
            _ => None,
        }
    }

    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Enter => ENTER_MP3,
            Self::Select => SELECT_MP3,
        }
    }
}

struct PcmClip {
    samples: Vec<i16>,
    channels: usize,
    rate: u32,
}

static ENTER_CLIP: OnceLock<Option<PcmClip>> = OnceLock::new();
static SELECT_CLIP: OnceLock<Option<PcmClip>> = OnceLock::new();

fn clip(kind: ClipKind) -> Option<&'static PcmClip> {
    let slot = match kind {
        ClipKind::Enter => &ENTER_CLIP,
        ClipKind::Select => &SELECT_CLIP,
    };

    slot.get_or_init(|| decode_clip(kind.bytes())).as_ref()
}

/// Декодирует MPEG Layer III в чередующийся S16 PCM.
fn decode_clip(bytes: &[u8]) -> Option<PcmClip> {
    let mut decoder = Decoder::new();
    let mut info = FrameInfo::default();
    let mut pcm = [0i16; MAX_SAMPLES_PER_FRAME];
    let mut offset = 0usize;
    let mut samples = Vec::new();
    let mut channels = 0usize;
    let mut rate = 0u32;

    while offset < bytes.len() {
        let frames = decoder.decode_frame(&bytes[offset..], Some(&mut pcm), &mut info);
        let consumed = info.frame_bytes;

        if frames > 0 && info.channels > 0 {
            if channels == 0 {
                channels = info.channels;
                rate = info.hz as u32;
            }

            // Поток MP3 держит одинаковые каналы/частоту во всех кадрах.
            if channels == info.channels && rate == info.hz as u32 {
                let count = (frames * info.channels).min(pcm.len());
                samples.extend_from_slice(&pcm[..count]);
            }
        }

        if consumed == 0 {
            break;
        }

        offset = offset.saturating_add(consumed);
    }

    if channels == 0 || rate == 0 || samples.is_empty() {
        return None;
    }

    Some(PcmClip {
        samples,
        channels,
        rate,
    })
}

fn normalize_volume(volume: f32) -> f32 {
    if !volume.is_finite() {
        return DEFAULT_VOLUME;
    }

    volume.clamp(0.0, 100.0)
}

/// Масштабирует PCM громкостью приложения (0..100%) без системного микшера.
fn scale_samples(source: &[i16], volume: f32) -> Vec<i16> {
    let percent = normalize_volume(volume);

    if percent <= 0.0 {
        return Vec::new();
    }

    if percent >= 100.0 {
        return source.to_vec();
    }

    let factor = percent / 100.0;
    source
        .iter()
        .map(|&sample| {
            let scaled = (sample as f32 * factor).round();
            scaled.clamp(i16::MIN as f32, i16::MAX as f32) as i16
        })
        .collect()
}

/// Загружает разделяемую библиотеку; дескриптор живёт до конца процесса.
fn load_library(name: &str) -> Option<*mut c_void> {
    let cname = CString::new(name).ok()?;
    let handle = unsafe { libc::dlopen(cname.as_ptr(), libc::RTLD_LAZY) };

    if handle.is_null() { None } else { Some(handle) }
}

/// Достаёт символ динамической библиотеки и превращает его в указатель функции.
unsafe fn load_symbol<T: Copy>(handle: *mut c_void, name: &str) -> Option<T> {
    let cname = CString::new(name).ok()?;
    let symbol = unsafe { libc::dlsym(handle, cname.as_ptr()) };

    if symbol.is_null() || std::mem::size_of::<T>() != std::mem::size_of::<*mut c_void>() {
        return None;
    }

    Some(unsafe { std::mem::transmute_copy(&symbol) })
}

type AlsaOpenFn = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
type AlsaSetParamsFn = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
type AlsaWriteiFn = unsafe extern "C" fn(*mut c_void, *const c_void, c_ulong) -> c_long;
type AlsaIntFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type AlsaWaitFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type AlsaIntArgFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type AlsaRecoverFn = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type AlsaStrErrorFn = unsafe extern "C" fn(c_int) -> *const c_char;

#[derive(Clone, Copy)]
struct AlsaApi {
    open: AlsaOpenFn,
    set_params: AlsaSetParamsFn,
    writei: AlsaWriteiFn,
    recover: AlsaRecoverFn,
    drop: AlsaIntFn,
    prepare: AlsaIntFn,
    close: AlsaIntFn,
    drain: AlsaIntFn,
    wait: AlsaWaitFn,
    nonblock: AlsaIntArgFn,
    strerror: AlsaStrErrorFn,
}

static ALSA: OnceLock<Option<AlsaApi>> = OnceLock::new();

fn alsa_api() -> Option<&'static AlsaApi> {
    ALSA.get_or_init(|| {
        let handle = load_library("libasound.so.2").or_else(|| load_library("libasound.so"))?;
        Some(AlsaApi {
            open: unsafe { load_symbol::<AlsaOpenFn>(handle, "snd_pcm_open")? },
            set_params: unsafe { load_symbol::<AlsaSetParamsFn>(handle, "snd_pcm_set_params")? },
            writei: unsafe { load_symbol::<AlsaWriteiFn>(handle, "snd_pcm_writei")? },
            recover: unsafe { load_symbol::<AlsaRecoverFn>(handle, "snd_pcm_recover")? },
            drop: unsafe { load_symbol::<AlsaIntFn>(handle, "snd_pcm_drop")? },
            prepare: unsafe { load_symbol::<AlsaIntFn>(handle, "snd_pcm_prepare")? },
            close: unsafe { load_symbol::<AlsaIntFn>(handle, "snd_pcm_close")? },
            drain: unsafe { load_symbol::<AlsaIntFn>(handle, "snd_pcm_drain")? },
            wait: unsafe { load_symbol::<AlsaWaitFn>(handle, "snd_pcm_wait")? },
            nonblock: unsafe { load_symbol::<AlsaIntArgFn>(handle, "snd_pcm_nonblock")? },
            strerror: unsafe { load_symbol::<AlsaStrErrorFn>(handle, "snd_strerror")? },
        })
    })
    .as_ref()
}

fn alsa_error(api: &AlsaApi, code: c_int) -> String {
    let pointer = unsafe { (api.strerror)(code) };

    if pointer.is_null() {
        return format!("error {code}");
    }

    unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
}

struct AlsaSink {
    api: &'static AlsaApi,
    pcm: *mut c_void,
}

impl AlsaSink {
    fn open(channels: usize, rate: u32) -> Option<Self> {
        let api = alsa_api()?;

        if channels == 0 || channels > u8::MAX as usize || rate == 0 {
            return None;
        }

        let device = CString::new("default").ok()?;
        let mut pcm: *mut c_void = std::ptr::null_mut();
        let code = unsafe {
            (api.open)(
                &mut pcm,
                device.as_ptr(),
                ALSA_STREAM_PLAYBACK,
                0,
            )
        };

        if code < 0 || pcm.is_null() {
            log::debug!("[sound] ALSA open failed: {}", alsa_error(api, code));
            return None;
        }

        let params = unsafe {
            (api.set_params)(
                pcm,
                ALSA_FORMAT_S16_LE,
                ALSA_ACCESS_RW_INTERLEAVED,
                channels as c_uint,
                rate as c_uint,
                1,
                ALSA_LATENCY_US,
            )
        };

        if params < 0 {
            log::debug!("[sound] ALSA params failed: {}", alsa_error(api, params));
            unsafe {
                (api.close)(pcm);
            }
            return None;
        }

        let nonblock = unsafe { (api.nonblock)(pcm, 1) };
        if nonblock < 0 {
            log::debug!("[sound] ALSA nonblock failed: {}", alsa_error(api, nonblock));
            unsafe {
                (api.close)(pcm);
            }
            return None;
        }

        Some(Self { api, pcm })
    }

    fn stop(&self) {
        unsafe {
            (self.api.drop)(self.pcm);
            (self.api.prepare)(self.pcm);
        }
    }
}

impl Drop for AlsaSink {
    fn drop(&mut self) {
        unsafe {
            (self.api.close)(self.pcm);
        }
    }
}

/// C-структура `pa_sample_spec`: format(4), rate(4), channels(1 + padding).
#[repr(C)]
struct PaSampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

type PulseNewFn = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_int,
    *const c_char,
    *const c_char,
    *const PaSampleSpec,
    *const c_void,
    *const c_void,
    *mut c_int,
) -> *mut c_void;
type PulseWriteFn = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
type PulseSimpleFn = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;
type PulseFreeFn = unsafe extern "C" fn(*mut c_void);

#[derive(Clone, Copy)]
struct PulseApi {
    new: PulseNewFn,
    write: PulseWriteFn,
    drain: PulseSimpleFn,
    flush: PulseSimpleFn,
    free: PulseFreeFn,
}

static PULSE: OnceLock<Option<PulseApi>> = OnceLock::new();

fn pulse_api() -> Option<&'static PulseApi> {
    PULSE.get_or_init(|| {
        let handle = load_library("libpulse-simple.so.0")
            .or_else(|| load_library("libpulse-simple.so"))?;
        Some(PulseApi {
            new: unsafe { load_symbol::<PulseNewFn>(handle, "pa_simple_new")? },
            write: unsafe { load_symbol::<PulseWriteFn>(handle, "pa_simple_write")? },
            drain: unsafe { load_symbol::<PulseSimpleFn>(handle, "pa_simple_drain")? },
            flush: unsafe { load_symbol::<PulseSimpleFn>(handle, "pa_simple_flush")? },
            free: unsafe { load_symbol::<PulseFreeFn>(handle, "pa_simple_free")? },
        })
    })
    .as_ref()
}

struct PulseSink {
    api: &'static PulseApi,
    stream: *mut c_void,
}

impl PulseSink {
    fn open(channels: usize, rate: u32) -> Option<Self> {
        let api = pulse_api()?;

        if channels == 0 || channels > u8::MAX as usize || rate == 0 {
            return None;
        }

        let application = CString::new("ProteWine").ok()?;
        let stream_name = CString::new("Menu sounds").ok()?;
        let spec = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate,
            channels: channels as u8,
        };
        let mut error: c_int = 0;
        let stream = unsafe {
            (api.new)(
                std::ptr::null(),
                application.as_ptr(),
                PA_STREAM_PLAYBACK,
                std::ptr::null(),
                stream_name.as_ptr(),
                &spec,
                std::ptr::null(),
                std::ptr::null(),
                &mut error,
            )
        };

        if stream.is_null() {
            log::debug!("[sound] PulseAudio open failed: error {error}");
            return None;
        }

        Some(Self { api, stream })
    }

    fn stop(&self) {
        let mut error: c_int = 0;
        unsafe {
            (self.api.flush)(self.stream, &mut error);
        }
    }
}

impl Drop for PulseSink {
    fn drop(&mut self) {
        unsafe {
            (self.api.free)(self.stream);
        }
    }
}

enum Backend {
    Alsa(AlsaSink),
    Pulse(PulseSink),
}

impl Backend {
    fn stop(&mut self) {
        match self {
            Self::Alsa(sink) => sink.stop(),
            Self::Pulse(sink) => sink.stop(),
        }
    }

    fn step(&mut self, active: &mut ActivePlayback) -> Step {
        match self {
            Self::Alsa(sink) => step_alsa(sink, active),
            Self::Pulse(sink) => step_pulse(sink, active),
        }
    }
}

struct ActivePlayback {
    samples: Vec<i16>,
    channels: usize,
    frame_pos: usize,
    total_frames: usize,
}

enum Step {
    Playing,
    Finished,
    Failed,
}

fn open_backend(channels: usize, rate: u32) -> Option<Backend> {
    // Сначала PulseAudio/PipeWire: на Linux-десктопе (KDE + PipeWire)
    // libpulse-simple попадает в текущий default sink и виден в микшере как
    // поток приложения. Сырой ALSA `default` может уйти в другое устройство
    // или держать протухший поток после смены/перезапуска PipeWire.
    if let Some(sink) = PulseSink::open(channels, rate) {
        log::debug!("[sound] backend: PulseAudio/PipeWire");
        return Some(Backend::Pulse(sink));
    }

    if let Some(sink) = AlsaSink::open(channels, rate) {
        log::debug!("[sound] backend: ALSA");
        return Some(Backend::Alsa(sink));
    }

    None
}

fn step_alsa(sink: &mut AlsaSink, active: &mut ActivePlayback) -> Step {
    if active.frame_pos < active.total_frames {
        let remaining = active.total_frames - active.frame_pos;
        let frames = remaining.min(ALSA_CHUNK_FRAMES);
        let offset = active.frame_pos * active.channels;
        let end = offset + frames * active.channels;
        let written = unsafe {
            (sink.api.writei)(
                sink.pcm,
                active.samples[offset..end].as_ptr() as *const c_void,
                frames as c_ulong,
            )
        };

        if written > 0 {
            active.frame_pos += written as usize;
            return Step::Playing;
        }

        if written == -(libc::EAGAIN as c_long) {
            let ready = unsafe { (sink.api.wait)(sink.pcm, 10) };
            if ready < 0 {
                let recovered = unsafe { (sink.api.recover)(sink.pcm, ready, 1) };
                if recovered < 0 {
                    log::debug!("[sound] ALSA wait failed: {}", alsa_error(sink.api, ready));
                    return Step::Failed;
                }
            }

            return Step::Playing;
        }

        let recovered = unsafe { (sink.api.recover)(sink.pcm, written as c_int, 1) };
        if recovered < 0 {
            log::debug!(
                "[sound] ALSA write failed: {}",
                alsa_error(sink.api, written as c_int)
            );
            return Step::Failed;
        }

        return Step::Playing;
    }

    // Все кадры уже отданы в PCM. `snd_pcm_delay` у pipewire-alsa не
    // опускается до нуля (возвращает постоянный остаток даже после
    // подёрнки), поэтому завершение определяет только drain.
    let code = unsafe { (sink.api.drain)(sink.pcm) };

    if code == 0 {
        return Step::Finished;
    }

    if code == -(libc::EAGAIN as c_int) {
        // Неблокирующий PCM: ждём готовность и повторим drain на следующем
        // шаге, продолжая забирать новые команды из канала.
        let ready = unsafe { (sink.api.wait)(sink.pcm, 10) };
        if ready < 0 {
            let recovered = unsafe { (sink.api.recover)(sink.pcm, ready, 1) };
            if recovered < 0 {
                log::debug!("[sound] ALSA wait failed: {}", alsa_error(sink.api, ready));
                return Step::Failed;
            }
        }

        return Step::Playing;
    }

    log::debug!("[sound] ALSA drain failed: {}", alsa_error(sink.api, code));
    Step::Failed
}

fn step_pulse(sink: &mut PulseSink, active: &mut ActivePlayback) -> Step {
    if active.frame_pos < active.total_frames {
        let remaining = active.total_frames - active.frame_pos;
        let frames = remaining.min(PULSE_CHUNK_FRAMES);
        let offset = active.frame_pos * active.channels;
        let end = offset + frames * active.channels;
        let bytes = (end - offset) * std::mem::size_of::<i16>();
        let mut error: c_int = 0;
        let code = unsafe {
            (sink.api.write)(
                sink.stream,
                active.samples[offset..end].as_ptr() as *const c_void,
                bytes,
                &mut error,
            )
        };

        if code < 0 {
            log::debug!("[sound] PulseAudio write failed: error {error}");
            return Step::Failed;
        }

        active.frame_pos += frames;
        return Step::Playing;
    }

    let mut error: c_int = 0;
    let code = unsafe { (sink.api.drain)(sink.stream, &mut error) };

    if code < 0 {
        log::debug!("[sound] PulseAudio drain failed: error {error}");
        return Step::Failed;
    }

    Step::Finished
}

#[derive(Clone, Copy)]
struct PlayCommand {
    kind: ClipKind,
    volume: f32,
}

struct SoundWorker {
    backend: Option<Backend>,
    backend_format: Option<(usize, u32)>,
    active: Option<ActivePlayback>,
    warned_unavailable: bool,
}

impl SoundWorker {
    fn new() -> Self {
        Self {
            backend: None,
            backend_format: None,
            active: None,
            warned_unavailable: false,
        }
    }

    fn stop_active(&mut self) {
        if self.active.is_some() && let Some(backend) = self.backend.as_mut() {
            backend.stop();
        }

        self.active = None;
    }

    /// Закрыть backend после клипа: следующий звук заново откроет текущее
    /// устройство по умолчанию, а не будет писать в протухший/сменившийся
    /// sink (симптом «звук был, потом пропал»).
    fn release_backend(&mut self) {
        if let Some(mut backend) = self.backend.take() {
            backend.stop();
        }

        self.backend_format = None;
    }

    fn play(&mut self, command: PlayCommand) {
        let Some(clip) = clip(command.kind) else {
            self.stop_active();
            self.release_backend();
            return;
        };

        let samples = scale_samples(&clip.samples, command.volume);
        let channels = clip.channels;
        let rate = clip.rate;
        let format = (channels, rate);

        if samples.is_empty() {
            self.stop_active();
            self.release_backend();
            return;
        }

        if self.backend_format != Some(format) {
            self.stop_active();
            self.backend = None;
            self.backend_format = None;

            match open_backend(channels, rate) {
                Some(backend) => {
                    self.backend = Some(backend);
                    self.backend_format = Some(format);
                    self.warned_unavailable = false;
                }
                None => {
                    if !self.warned_unavailable {
                        log::warn!("[sound] no audio output available (PulseAudio/ALSA); menu sounds disabled");
                        self.warned_unavailable = true;
                    }
                    return;
                }
            }
        }

        self.stop_active();
        let total_frames = samples.len() / channels;

        self.active = Some(ActivePlayback {
            samples,
            channels,
            frame_pos: 0,
            total_frames,
        });
    }

    fn run(mut self, receiver: Receiver<PlayCommand>) {
        loop {
            if self.active.is_none() {
                match receiver.recv() {
                    Ok(command) => self.play(command),
                    Err(_) => break,
                }
                continue;
            }

            // Быстрое пролистывание меню не должно копить очередь: всегда
            // играет последний пришедший звук, предыдущий обрывается.
            let mut latest: Option<PlayCommand> = None;
            while let Ok(command) = receiver.try_recv() {
                latest = Some(command);
            }

            if let Some(command) = latest {
                self.play(command);
                continue;
            }

            if self.backend.is_none() || self.active.is_none() {
                self.active = None;
                self.release_backend();
                continue;
            }

            let step = {
                let backend = self.backend.as_mut().unwrap();
                let active = self.active.as_mut().unwrap();
                backend.step(active)
            };

            match step {
                Step::Playing => {}
                Step::Finished => {
                    self.active = None;
                    self.release_backend();
                }
                Step::Failed => {
                    self.active = None;
                    self.backend = None;
                    self.backend_format = None;
                }
            }
        }
    }
}

static PLAYER: OnceLock<Mutex<Option<Sender<PlayCommand>>>> = OnceLock::new();

fn start_worker() -> Option<Sender<PlayCommand>> {
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("sound-effects".to_string())
        .spawn(move || SoundWorker::new().run(receiver));

    match spawned {
        Ok(_) => Some(sender),
        Err(error) => {
            log::warn!("[sound] playback thread failed: {error}");
            None
        }
    }
}

/// Ставит звук в отдельный поток и сразу возвращает управление.
pub fn play(kind: &str, volume: f32) -> bool {
    let Some(kind) = ClipKind::from_name(kind) else {
        return false;
    };

    let player = PLAYER.get_or_init(|| Mutex::new(start_worker()));
    let guard = match player.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };

    let Some(sender) = guard.as_ref() else {
        return false;
    };

    sender
        .send(PlayCommand { kind, volume })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_embedded_mp3_clips() {
        for kind in [ClipKind::Enter, ClipKind::Select] {
            let clip = decode_clip(kind.bytes()).expect("mp3 clip must decode");
            assert!(clip.channels == 1 || clip.channels == 2);
            assert!(clip.rate >= 8000);
            assert!(!clip.samples.is_empty());
            assert_eq!(clip.samples.len() % clip.channels, 0);
        }
    }

    #[test]
    fn volume_scales_samples() {
        let source = [1000i16, -1000i16, 2000, -2000];

        assert_eq!(scale_samples(&source, 50.0), vec![500, -500, 1000, -1000]);
        assert_eq!(scale_samples(&source, 0.0).len(), 0);
        assert_eq!(scale_samples(&source, 100.0), source.to_vec());
        assert_eq!(scale_samples(&source, 150.0), source.to_vec());
        assert_eq!(scale_samples(&source, f32::NAN), scale_samples(&source, DEFAULT_VOLUME));
    }

    #[test]
    fn clip_names_match_js_protocol() {
        assert!(ClipKind::from_name("enter").is_some());
        assert!(ClipKind::from_name("select").is_some());
        assert!(ClipKind::from_name("unknown").is_none());
    }
}
