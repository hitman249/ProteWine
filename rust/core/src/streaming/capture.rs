//! Нативный захват изображения игры на Host.
//!
//! X11/Xorg: MIT-SHM (`shm_get_image`) с копированием кадра из системной
//! разделяемой памяти и, при возможности, DRI3 DMA-BUF путь (пиксмапа окна
//! через XComposite). Wayland: PipeWire stream через xdg-desktop-portal
//! ScreenCast (C-мост `pw_shim.c` динамически загружает libpipewire).
//!
//! Захват независим от интерфейса ProteWine и не использует OBS или
//! GStreamer. Кадр публикуется в `LatestSignal`: очередь не накапливается,
//! ожидающий кадр всегда один.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::fd::{IntoRawFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use x11rb::connection::Connection;
use x11rb::protocol::composite::{self, ConnectionExt as _};
use x11rb::protocol::dri3::ConnectionExt as _;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, Window};
use x11rb::wrapper::ConnectionExt as _;

use crate::gamepad;
use crate::streaming::diagnostics::{stream_error, stream_log};
use crate::streaming::ffi::{monotonic_us, render_nodes};
use crate::streaming::latest::{LatestSignal, LatestValue};
use crate::window;

/// Формат кадра захвата. `Bgrx` — байты [B,G,R,X] (X11 ZPixmap и PipeWire
/// BGRx), `Rgbx` — [R,G,B,X].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PixelFormat {
    Bgrx,
    Rgbx,
    Nv12,
}

/// DMA-BUF дескриптор захваченного кадра (zero-copy путь).
#[derive(Debug)]
pub struct DmabufFrame {
    pub fd: RawFd,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub offset: u32,
    pub modifier: u64,
    pub fourcc: u32,
}

impl Drop for DmabufFrame {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe { libc::close(self.fd) };
            self.fd = -1;
        }
    }
}

/// Один захваченный кадр. Владение fd/буфером передаётся потребителю.
#[derive(Debug)]
pub enum FrameBuffer {
    Cpu {
        format: PixelFormat,
        stride: usize,
        data: Vec<u8>,
    },
    Dmabuf(DmabufFrame),
}

#[derive(Debug)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub timestamp_us: u64,
    pub buffer: FrameBuffer,
}

impl CapturedFrame {
    pub fn cpu_size(&self) -> usize {
        match &self.buffer {
            FrameBuffer::Cpu { stride, data, .. } => stride * self.height as usize + data.len().min(0),
            FrameBuffer::Dmabuf(_) => 0,
        }
    }
}

/// Источник кадра.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CaptureTarget {
    #[serde(rename_all = "camelCase")]
    X11Window { id: u32 },
    #[serde(rename_all = "camelCase")]
    X11Monitor { index: u32 },
    #[serde(rename_all = "camelCase")]
    PortalScreen {
        #[serde(default)]
        prefer_window: bool,
    },
    #[serde(rename_all = "camelCase")]
    GameWindow {
        pid: u32,
        executable: String,
        #[serde(default)]
        allow_monitor_fallback: bool,
    },
}

/// Параметры захвата.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureConfig {
    pub target: CaptureTarget,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    #[serde(default)]
    pub prefer_dmabuf: bool,
}

/// Снимок последнего кадра для UI/FSR (без изъятия).
pub type LatestFrame = LatestValue<CapturedFrame>;

/// Актуальные размеры кадра захвата. Обновляются источником (X11/PipeWire)
/// по факту кадра, чтобы Host никогда не кодировал выше реального источника.
#[derive(Debug)]
pub struct CaptureDimensions {
    /// Пара width/height упакована в одно AtomicU64: читатель никогда не
    /// увидит полу-обновлённый размер (width от нового кадра, height от старого).
    packed: AtomicU64,
}

impl CaptureDimensions {
    fn pack(width: u32, height: u32) -> u64 {
        (u64::from(width) << 32) | u64::from(height)
    }

    fn unpack(packed: u64) -> (u32, u32) {
        ((packed >> 32) as u32, packed as u32)
    }

    pub fn new(width: u32, height: u32) -> Self {
        Self {
            packed: AtomicU64::new(Self::pack(width.max(2), height.max(2))),
        }
    }

    pub fn store(&self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.packed.store(Self::pack(width, height), Ordering::Release);
    }

    pub fn load(&self) -> (u32, u32) {
        Self::unpack(self.packed.load(Ordering::Acquire))
    }
}

/// Запущенный движок захвата.
pub struct CaptureEngine {
    latest: Arc<LatestSignal<CapturedFrame>>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
    pipewire: Option<*mut c_void>,
    pw_keep: Option<Box<PwVideoLeak>>,
    dimensions: Arc<CaptureDimensions>,
}

unsafe impl Send for CaptureEngine {}

impl CaptureEngine {
    /// Запустить захват и вернуть движок с каналом последних кадров.
    pub fn start(config: CaptureConfig) -> Result<(Self, Arc<LatestSignal<CapturedFrame>>), String> {
        let (width, height) = resolve_target_size(&config.target, config.width, config.height)?;
        let latest = Arc::new(LatestSignal::new());
        let stop = Arc::new(AtomicBool::new(false));

        if matches!(config.target, CaptureTarget::PortalScreen { .. }) {
            let engine = Self::start_pipewire(config, width, height, latest.clone(), stop.clone())?;
            return Ok((engine, latest));
        }
        let engine = Self::start_x11(config, width, height, latest.clone(), stop)?;
        Ok((engine, latest))
    }

    /// Запуск захвата через PipeWire stream (портал или готовый remote fd).
    pub fn start_pipewire(
        config: CaptureConfig,
        width: u32,
        height: u32,
        latest: Arc<LatestSignal<CapturedFrame>>,
        stop: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let prefer_window = match &config.target {
            CaptureTarget::PortalScreen { prefer_window } => *prefer_window,
            _ => false,
        };
        let mut portal = match crate::streaming::portal::open_screencast(prefer_window) {
            Ok(portal) => portal,
            Err(error) => {
                return Err(format!("PipeWire/portal Wayland: {error}"));
            }
        };
        let dimensions = Arc::new(CaptureDimensions::new(width, height));
        let shared = Arc::new(PwVideoShared {
            latest,
            dimensions: dimensions.clone(),
            first_frame_logged: AtomicBool::new(false),
        });
        let user_ptr = Arc::as_ptr(&shared) as *mut c_void;
        // Безопасно: указатель на Arc-содержимое живёт до остановки движка,
        // а `pw_shim` не вызывает колбэк после `pws_pw_video_stop`.
        let callback: PwVideoCallback = pw_video_callback;
        let mut error_buffer = [0 as c_char; 512];
        let fd = portal.remote_fd;
        let handle = unsafe {
            pws_pw_video_start(
                fd,
                portal.node_id,
                width,
                height,
                config.fps.max(1),
                i32::from(config.prefer_dmabuf),
                callback,
                user_ptr,
                error_buffer.as_mut_ptr(),
                error_buffer.len(),
            )
        };
        // pw_shim дублирует fd для pw_context_connect_fd; оригинальный fd
        // принадлежит portal и больше не нужен — закрываем его здесь и
        // обнуляем, чтобы Drop портала не закрыл номер повторно.
        if fd >= 0 {
            unsafe { libc::close(fd) };
            portal.remote_fd = -1;
        }
        if handle.is_null() {
            let message = unsafe { strings_from_c(&error_buffer) };
            return Err(format!("PipeWire video stream: {}", if message.is_empty() { "not created".to_string() } else { message }));
        }
        let stop_thread = stop.clone();
        // Указатель передаём адресом: сырой `*mut c_void` не `Send`, а handle
        // живёт до `CaptureEngine::stop` (сначала join потока, потом stop).
        let handle_addr = handle as usize;
        let join = std::thread::Builder::new()
            .name("pw-stream-cap-pw".to_string())
            .spawn(move || {
                let handle = handle_addr as *const c_void;
                // Поток держит статус потока: ошибки PipeWire после старта
                // (формат, обрыв сессии портала) иначе теряются молча.
                let mut failed_logged = false;
                let mut last_check = Instant::now();
                while !stop_thread.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(50));
                    if last_check.elapsed() < Duration::from_millis(250) {
                        continue;
                    }
                    last_check = Instant::now();
                    if failed_logged || unsafe { pws_pw_video_failed(handle) } == 0 {
                        continue;
                    }
                    failed_logged = true;
                    let pointer = unsafe { pws_pw_video_error(handle) };
                    let message: String = if pointer.is_null() {
                        "PipeWire video stream failed".to_string()
                    } else {
                        unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
                    };
                    stream_error("capture", &format!("PipeWire: {message}"));
                }
            })
            .map_err(|error| {
                // При ошибке spawn нельзя оставлять активный pw_shim: его
                // колбэк ссылается на shared, который сейчас будет освобождён.
                unsafe { pws_pw_video_stop(handle) };
                format!("PipeWire capture stream: {error}")
            })?;
        Ok(Self {
            latest: shared.latest.clone(),
            stop,
            join: Some(join),
            pipewire: Some(handle),
            // `Arc` и портал должны пережить колбэки pw_shim; владелец —
            // CaptureEngine, освобождается после pws_pw_video_stop.
            pw_keep: Some(Box::new(PwVideoLeak {
                _shared: shared,
                _portal: portal,
            })),
            dimensions,
        })
    }

    fn start_x11(
        config: CaptureConfig,
        width: u32,
        height: u32,
        latest: Arc<LatestSignal<CapturedFrame>>,
        stop: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let target = match &config.target {
            CaptureTarget::X11Window { id } => TargetKind::Window(*id),
            CaptureTarget::X11Monitor { .. } => TargetKind::Monitor,
            CaptureTarget::GameWindow { pid, executable, .. } => {
                TargetKind::Window(find_game_window(*pid, executable))
            }
            CaptureTarget::PortalScreen { .. } => return Err("PortalScreen is not an X11 target".to_string()),
        };
        let thread_latest = latest.clone();
        let thread_stop = stop.clone();
        let stop_flag = stop.clone();
        let dimensions = Arc::new(CaptureDimensions::new(width, height));
        let thread_dimensions = dimensions.clone();
        let fps = config.fps.max(1);
        let prefer_dmabuf = config.prefer_dmabuf;
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(u32, u32), String>>();
        let ready_error = ready_tx.clone();
        let join = std::thread::Builder::new()
            .name("pw-stream-cap-x11".to_string())
            .spawn(move || {
                if let Err(error) = x11_capture_loop(
                    target,
                    prefer_dmabuf,
                    fps,
                    width,
                    height,
                    thread_latest,
                    thread_stop,
                    thread_dimensions,
                    ready_tx,
                ) {
                    let _ = ready_error.send(Err(error.clone()));
                    stream_error("capture", &error);
                }
            })
            .map_err(|error| format!("X11 capture stream: {error}"))?;
        let (actual_width, actual_height) = match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(size)) => size,
            Ok(Err(error)) => {
                let _ = join.join();
                return Err(error);
            }
            Err(_) => {
                // Захват не ответил за 3 с: просим поток завершиться и не
                // блокируем UI на join (поток сам выйдет по stop-флагу).
                stop_flag.store(true, Ordering::Release);
                drop(join);
                return Err("X11 capture: stream did not respond".to_string());
            }
        };
        dimensions.store(actual_width, actual_height);
        Ok(Self {
            latest,
            stop,
            join: Some(join),
            pipewire: None,
            pw_keep: None,
            dimensions,
        })
    }

    pub fn native_size(&self) -> (u32, u32) {
        self.dimensions.load()
    }

    /// Общий счётчик фактического размера кадров: обновляется источником
    /// захвата, читается HostRuntime для ограничения разрешения кодирования.
    pub fn dimensions(&self) -> Arc<CaptureDimensions> {
        self.dimensions.clone()
    }

    pub fn latest(&self) -> &Arc<LatestSignal<CapturedFrame>> {
        &self.latest
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Сначала останавливаем поток-наблюдатель (он читает handle), и только
        // потом освобождаем pw_shim: иначе поток мог бы обратиться к free().
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        if let Some(handle) = self.pipewire.take() {
            unsafe { pws_pw_video_stop(handle) };
        }
        // После остановки колбэков pw_shim можно освободить Arc/портал.
        self.pw_keep.take();
    }
}

impl Drop for CaptureEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

struct PwVideoLeak {
    _shared: Arc<PwVideoShared>,
    _portal: crate::streaming::portal::PipeWirePortal,
}

struct PwVideoShared {
    latest: Arc<LatestSignal<CapturedFrame>>,
    dimensions: Arc<CaptureDimensions>,
    /// Первый кадр из PipeWire уже попал в лог (параметры потока).
    first_frame_logged: AtomicBool,
}

// Указатель в колбэке действителен благодаря `PwVideoLeak`.
unsafe impl Send for PwVideoShared {}
unsafe impl Sync for PwVideoShared {}

type PwVideoCallback = unsafe extern "C" fn(
    user: *mut c_void,
    data: *const u8,
    size: u32,
    width: u32,
    height: u32,
    stride: u32,
    fourcc: u32,
    fd: c_int,
    offset: u32,
    modifier: u64,
);

unsafe extern "C" {
    fn pws_pw_video_start(
        remote_fd: c_int,
        node_id: u32,
        width: u32,
        height: u32,
        fps: u32,
        try_dmabuf: c_int,
        callback: PwVideoCallback,
        user: *mut c_void,
        error: *mut c_char,
        error_len: usize,
    ) -> *mut c_void;
    fn pws_pw_video_stop(handle: *mut c_void);
    fn pws_pw_video_failed(handle: *const c_void) -> u32;
    fn pws_pw_video_error(handle: *const c_void) -> *const c_char;
}

unsafe fn strings_from_c(buffer: &[c_char]) -> String {
    let bytes: Vec<u8> = buffer
        .iter()
        .take_while(|&&value| value != 0)
        .map(|&value| value as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

unsafe extern "C" fn pw_video_callback(
    user: *mut c_void,
    data: *const u8,
    size: u32,
    width: u32,
    height: u32,
    stride: u32,
    fourcc: u32,
    fd: c_int,
    offset: u32,
    modifier: u64,
) {
    if user.is_null() {
        return;
    }
    let shared = unsafe { &*(user as *const PwVideoShared) };
    shared.dimensions.store(width, height);
    // Для CPU-буфера pw_shim передаёт маркер 0=BGRx, 1=RGBx;
    // для DMA-BUF — DRM fourcc (XRGB8888).
    let format = if fourcc == FOURCC_RGBX { PixelFormat::Rgbx } else { PixelFormat::Bgrx };
    if !shared.first_frame_logged.swap(true, Ordering::Relaxed) {
        stream_log(
            "capture",
            &format!(
                "PipeWire frame {width}x{height} stride={stride} source={} format={:?}",
                if fd >= 0 { "dmabuf" } else { "cpu" },
                format
            ),
        );
    }
    let timestamp = monotonic_us();
    let frame = if fd >= 0 && data.is_null() {
        let dup = unsafe { libc::dup(fd) };
        if dup < 0 {
            return;
        }
        CapturedFrame {
            width,
            height,
            timestamp_us: timestamp,
            buffer: FrameBuffer::Dmabuf(DmabufFrame {
                fd: dup,
                width,
                height,
                // PipeWire передаёт stride через chunk->stride; если он нулевой,
                // используем ширину * 4 как безопасный минимум.
                stride: if stride > 0 { stride } else { width.saturating_mul(4) },
                offset,
                modifier,
                fourcc,
            }),
        }
    } else if !data.is_null() && size > 0 {
        let bytes = unsafe { std::slice::from_raw_parts(data, size as usize) };
        let expected_stride = if stride > 0 { stride as usize } else { width as usize * 4 };
        let mut pixels = Vec::with_capacity(expected_stride * height as usize);
        if bytes.len() >= expected_stride * height as usize {
            pixels.extend_from_slice(&bytes[..expected_stride * height as usize]);
        } else {
            // Минимальная защита от неполного буфера: дополняем нулями.
            pixels.extend_from_slice(bytes);
            pixels.resize(expected_stride * height as usize, 0);
        }
        CapturedFrame {
            width,
            height,
            timestamp_us: timestamp,
            buffer: FrameBuffer::Cpu {
                format,
                stride: expected_stride,
                data: pixels,
            },
        }
    } else {
        return;
    };
    shared.latest.publish(frame);
}

/// Маркер CPU-буфера [R,G,B,X] из pw_shim; [B,G,R,X] кодируется нулём.
const FOURCC_RGBX: u32 = 1;
/// DRM_FORMAT_XRGB8888 (в памяти little-endian: B,G,R,X).
pub const DRM_XRGB8888: u32 = 0x34325258;

/// Поиск окна игры: дерево процессов + WM_CLASS/новые крупные окна.
fn find_game_window(pid: u32, executable: &str) -> u32 {
    match window::for_process_tree(pid, Some(executable), &[]) {
        Ok(windows) => windows
            .into_iter()
            .max_by_key(|window| window.width.saturating_mul(window.height))
            .map(|window| window.id)
            .unwrap_or(0),
        Err(error) => {
            stream_error("capture", &format!("game window lookup: {error:#}"));
            0
        }
    }
}

fn resolve_target_size(target: &CaptureTarget, width: u32, height: u32) -> Result<(u32, u32), String> {
    match target {
        CaptureTarget::GameWindow { pid, executable, allow_monitor_fallback } => {
            let window_id = find_game_window(*pid, executable);
            if window_id == 0 {
                if *allow_monitor_fallback {
                    stream_log("capture", "game window not found — using full monitor");
                    return Ok((width.max(1), height.max(1)));
                }
                return Err("X11 game window not found yet".to_string());
            }
            let (actual_width, actual_height) = x11_window_size(window_id)?;
            let _ = (width, height);
            Ok((actual_width, actual_height))
        }
        _ => Ok((width.max(1), height.max(1))),
    }
}

fn x11_window_size(window_id: u32) -> Result<(u32, u32), String> {
    let (conn, screen_num) = x11rb::connect(None).map_err(|error| format!("X11 connect: {error}"))?;
    let root = conn.setup().roots[screen_num].root;
    let drawable = if window_id == 0 { root } else { window_id };
    let geometry = conn
        .get_geometry(drawable)
        .map_err(|error| format!("X11 geometry: {error}"))?
        .reply()
        .map_err(|error| format!("X11 geometry reply: {error}"))?;
    let width = u32::from(geometry.width.max(2));
    let height = u32::from(geometry.height.max(2));
    Ok((width, height))
}

#[derive(Debug, Clone, Copy)]
enum TargetKind {
    Window(u32),
    Monitor,
}

struct ShmSegment {
    seg: u32,
    pointer: *mut u8,
}

impl ShmSegment {
    fn create(conn: &x11rb::rust_connection::RustConnection, seg: u32, size: usize) -> Option<Self> {
        if size == 0 || size > i32::MAX as usize {
            return None;
        }
        let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600) };
        if shmid < 0 {
            return None;
        }
        let pointer = unsafe { libc::shmat(shmid, std::ptr::null::<c_void>(), 0) };
        if pointer == (-1isize) as *mut c_void {
            unsafe {
                libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
            }
            return None;
        }
        // IPC_RMID сразу после attach: сегмент освободится при detach/выходе.
        unsafe {
            libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
        }
        if conn.shm_attach(seg, shmid as u32, false).is_err() {
            unsafe {
                libc::shmdt(pointer);
            }
            return None;
        }
        Some(Self {
            seg,
            pointer: pointer as *mut u8,
        })
    }
}

impl Drop for ShmSegment {
    fn drop(&mut self) {
        unsafe {
            if !self.pointer.is_null() {
                libc::shmdt(self.pointer as *const c_void);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn x11_capture_loop(
    target: TargetKind,
    prefer_dmabuf: bool,
    fps: u32,
    fallback_width: u32,
    fallback_height: u32,
    latest: Arc<LatestSignal<CapturedFrame>>,
    stop: Arc<AtomicBool>,
    dimensions: Arc<CaptureDimensions>,
    ready: std::sync::mpsc::Sender<Result<(u32, u32), String>>,
) -> Result<(), String> {
    let (conn, screen_num) = x11rb::connect(None).map_err(|error| format!("X11 connect: {error}"))?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let drawable: Window = match target {
        TargetKind::Window(id) if id != 0 => id,
        _ => root,
    };

    // DRI3/XComposite путь: только для захвата окна и только при поддержке.
    if prefer_dmabuf && !matches!(target, TargetKind::Monitor) {
        match Dri3Capture::start(&conn, drawable) {
            Ok(mut dri) => {
                let (width, height) = dri.size;
                dimensions.store(width, height);
                let _ = ready.send(Ok((width, height)));
                let interval = Duration::from_secs(1) / fps.max(1);
                let mut next = Instant::now();
                stream_log("capture", &format!("X11 DRI3 DMA-BUF capture {width}x{height}@{fps}"));
                while !stop.load(Ordering::Acquire) {
                    if let Ok(Some(frame)) = dri.next_frame() {
                        latest.publish(frame);
                    }
                    next = next_tick(next, interval);
                    sleep_until(next, &stop, interval);
                }
                return Ok(());
            }
            Err(error) => {
                stream_log("capture", &format!("DRI3 unavailable ({error}), falling back to MIT-SHM"));
            }
        }
    }

    // Определяем размеры и глубину цели.
    let geometry = conn
        .get_geometry(drawable)
        .map_err(|error| format!("X11 geometry: {error}"))?
        .reply()
        .map_err(|error| format!("X11 geometry reply: {error}"))?;
    let width = u32::from(geometry.width.max(2));
    let height = u32::from(geometry.height.max(2));
    dimensions.store(width, height);
    let _ = (fallback_width, fallback_height);
    let depth = geometry.depth;
    if depth != 24 && depth != 32 {
        return Err(format!("unsupported X11 window depth: {depth} bpp"));
    }
    let stride = width as usize * 4;
    let needed = stride * height as usize;

    // Проверяем MIT-SHM.
    let shm_ok = conn
        .shm_query_version()
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some();
    let mut shm: Option<ShmSegment> = None;
    let mut shm_failed = false;
    let _ = &mut shm_failed;
    if shm_ok {
        let seg = conn.generate_id().map_err(|error| format!("X11 shm id: {error}"))?;
        if let Some(segment) = ShmSegment::create(&conn, seg, needed) {
            shm = Some(segment);
            stream_log("capture", &format!("X11 MIT-SHM capture {width}x{height}"));
        }
    }
    let _ = ready.send(Ok((width, height)));

    let interval = Duration::from_secs(1) / fps.max(1);
    let mut next = Instant::now();
    let mut frame_index: u64 = 0;
    while !stop.load(Ordering::Acquire) {
        frame_index = frame_index.wrapping_add(1);
        let timestamp_us = monotonic_us();
        let result: Result<CapturedFrame, String> = if let Some(segment) = shm.as_ref() {
            let cookie = conn
                .shm_get_image(
                    drawable,
                    0,
                    0,
                    width as u16,
                    height as u16,
                    u32::MAX,
                    u8::from(ImageFormat::Z_PIXMAP),
                    segment.seg,
                    0,
                );
            let reply = match cookie {
                Ok(cookie) => cookie.reply().map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            match reply {
                Ok(_reply) => {
                    let bytes = unsafe { std::slice::from_raw_parts(segment.pointer, needed) };
                    Ok(CapturedFrame {
                        width,
                        height,
                        timestamp_us,
                        buffer: FrameBuffer::Cpu {
                            format: PixelFormat::Bgrx,
                            stride,
                            data: bytes.to_vec(),
                        },
                    })
                }
                Err(error) => {
                    shm = None;
                    Err(format!("shm_get_image: {error}"))
                }
            }
        } else {
            let reply = match conn.get_image(
                ImageFormat::Z_PIXMAP,
                drawable,
                0,
                0,
                width as u16,
                height as u16,
                u32::MAX,
            ) {
                Ok(cookie) => cookie.reply().map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            match reply {
                Ok(reply) => {
                    let actual_stride = if reply.data.len() >= needed {
                        stride
                    } else {
                        reply.data.len() / height as usize
                    };
                    Ok(CapturedFrame {
                        width,
                        height,
                        timestamp_us,
                        buffer: FrameBuffer::Cpu {
                            format: PixelFormat::Bgrx,
                            stride: actual_stride,
                            data: reply.data,
                        },
                    })
                }
                Err(error) => Err(format!("X11 get_image: {error}")),
            }
        };

        match result {
            Ok(frame) => {
                dimensions.store(frame.width, frame.height);
                latest.publish(frame);
            }
            Err(error) => {
                stream_error("capture", &error);
                // Ошибка одного кадра не должна ронять сессию: пробуем дальше
                // после короткой паузы, но не чаще 100 мс.
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        next = next_tick(next, interval);
        sleep_until(next, &stop, interval);
    }
    if let Some(segment) = shm.take() {
        let _ = conn.shm_detach(segment.seg);
    }
    Ok(())
}

/// Следующий дедлайн кадров: при отставании не догоняем серией кадров
/// (иначе возможны всплески и накопление), а сбрасываем расписание вперёд.
fn next_tick(previous: Instant, interval: Duration) -> Instant {
    let candidate = previous + interval;
    let now = Instant::now();
    if candidate <= now {
        now + interval
    } else {
        candidate
    }
}

fn sleep_until(deadline: Instant, stop: &Arc<AtomicBool>, _interval: Duration) {
    loop {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        let remaining = deadline - now;
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

/// Необязательный DRI3/XComposite путь: DMA-BUF из пиксмапы окна.
struct Dri3Capture {
    conn: x11rb::rust_connection::RustConnection,
    pixmap: u32,
    size: (u32, u32),
    stride: u32,
    _modifier: u64,
    fourcc: u32,
    last_mtime: Instant,
}

impl Dri3Capture {
    fn start(conn: &x11rb::rust_connection::RustConnection, window: Window) -> Result<Self, String> {
        let composite_version = conn
            .composite_query_version(0, 4)
            .map_err(|error| format!("XComposite: {error}"))?
            .reply()
            .map_err(|error| format!("XComposite reply: {error}"))?;
        let _ = composite_version;
        let dri3_version = conn
            .dri3_query_version(1, 4)
            .map_err(|error| format!("DRI3: {error}"))?
            .reply()
            .map_err(|error| format!("DRI3 reply: {error}"))?;
        if dri3_version.major_version < 1 {
            return Err("DRI3 version < 1".to_string());
        }
        conn.composite_redirect_window(window, composite::Redirect::AUTOMATIC)
            .map_err(|error| format!("composite redirect: {error}"))?;
        conn.sync().map_err(|error| format!("X11 sync: {error}"))?;
        let pixmap = conn.generate_id().map_err(|error| format!("X11 pixmap id: {error}"))?;
        conn.composite_name_window_pixmap(window, pixmap)
            .map_err(|error| format!("composite name_window_pixmap: {error}"))?;
        conn.sync().map_err(|error| format!("X11 sync: {error}"))?;
        let reply = conn
            .dri3_buffers_from_pixmap(pixmap)
            .map_err(|error| format!("dri3 buffers_from_pixmap: {error}"))?
            .reply()
            .map_err(|error| format!("dri3 reply: {error}"))?;
        let width = u32::from(reply.width.max(2));
        let height = u32::from(reply.height.max(2));
        let stride = reply.strides.first().copied().unwrap_or(width * 4);
        let offset = reply.offsets.first().copied().unwrap_or(0);
        let fourcc = DRM_XRGB8888;
        // Закрываем первый fd: каждый кадр получает собственный dup при
        // `dri3_buffers_from_pixmap`, чтобы не держать закрытый дескриптор.
        let _ = (offset, fourcc);
        let _ = reply.buffers.into_iter().next();
        let (clone_conn, _) = x11rb::connect(None).map_err(|error| format!("X11 clone: {error}"))?;
        Ok(Self {
            conn: clone_conn,
            pixmap,
            size: (width, height),
            stride,
            _modifier: reply.modifier,
            fourcc,
            last_mtime: Instant::now(),
        })
    }

    fn next_frame(&mut self) -> Result<Option<CapturedFrame>, String> {
        let reply = self
            .conn
            .dri3_buffers_from_pixmap(self.pixmap)
            .map_err(|error| format!("buffers_from_pixmap: {error}"))?
            .reply()
            .map_err(|error| format!("buffers_from_pixmap reply: {error}"))?;
        let mut buffers = reply.buffers.into_iter();
        let Some(owned_fd) = buffers.next() else {
            return Ok(None);
        };
        let fd = owned_fd.into_raw_fd();
        let offset = reply.offsets.first().copied().unwrap_or(0);
        let stride = reply.strides.first().copied().unwrap_or(self.stride);
        self.last_mtime = Instant::now();
        let generation = monotonic_us();
        Ok(Some(CapturedFrame {
            width: self.size.0,
            height: self.size.1,
            timestamp_us: generation,
            buffer: FrameBuffer::Dmabuf(DmabufFrame {
                fd,
                width: self.size.0,
                height: self.size.1,
                stride,
                offset,
                modifier: reply.modifier,
                fourcc: self.fourcc,
            }),
        }))
    }
}

impl Drop for Dri3Capture {
    fn drop(&mut self) {
        let _ = self.conn.free_pixmap(self.pixmap);
        let _ = self.conn.sync();
    }
}

/// Конвертация BGRA/BGRX/RGBX (`stride` байт) в NV12 размера `dst_w`×`dst_h`.
///
/// Масштабирование билинейное; для совпадающего размера — построчная
/// конвертация без выборок. RGB конвертируется в BT.709 limited range.
pub fn bgra_to_nv12_scaled(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    format: PixelFormat,
    dst_w: u32,
    dst_h: u32,
) -> Result<Vec<u8>, String> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Err("zero frame size when converting NV12".to_string());
    }
    let dst_w = (dst_w + 1) & !1;
    let dst_h = (dst_h + 1) & !1;
    let need = src_stride * src_h as usize;
    if src.len() < need {
        return Err(format!(
            "BGRA buffer too short: {} < {need}",
            src.len()
        ));
    }
    let y_len = dst_w as usize * dst_h as usize;
    let uv_len = y_len / 2;
    let mut output = vec![0u8; y_len + uv_len];
    let dst_w_usize = dst_w as usize;
    let dst_h_usize = dst_h as usize;
    let src_w_usize = src_w as usize;
    let src_h_usize = src_h as usize;

    if src_w == dst_w && src_h == dst_h {
        for y in 0..dst_h_usize {
            let row = &src[y * src_stride..];
            let dst_row = &mut output[y * dst_w_usize..(y + 1) * dst_w_usize];
            for (x, out) in dst_row.iter_mut().enumerate() {
                let (r, g, b) = fetch_rgb(row, x * 4, format);
                *out = rgb_to_y_int(r, g, b);
            }
        }
        for cy in 0..dst_h_usize / 2 {
            let uv_row = y_len + cy * dst_w_usize;
            let row0 = &src[(cy * 2) * src_stride..];
            let row1 = &src[(cy * 2 + 1) * src_stride..];
            for cx in 0..dst_w_usize / 2 {
                let mut sum_u = 0i32;
                let mut sum_v = 0i32;
                for row in [row0, row1] {
                    for dx in 0..2usize {
                        let (r, g, b) = fetch_rgb(row, (cx * 2 + dx) * 4, format);
                        let (_, u, v) = rgb_to_uv_int(r, g, b);
                        sum_u += i32::from(u);
                        sum_v += i32::from(v);
                    }
                }
                output[uv_row + cx * 2] = ((sum_u + 2) / 4) as u8;
                output[uv_row + cx * 2 + 1] = ((sum_v + 2) / 4) as u8;
            }
        }
        return Ok(output);
    }

    // Таблицы билинейных выборок считаем один раз на кадр: в inner-loop нет
    // ни делений f32, ни повторного вычисления координат.
    let x_taps = linear_taps(src_w_usize, dst_w_usize);
    let y_taps = linear_taps(src_h_usize, dst_h_usize);
    for y in 0..dst_h_usize {
        let ty = y_taps[y];
        let row0 = &src[ty.i0 * src_stride..];
        let row1 = &src[ty.i1 * src_stride..];
        let dst_row = &mut output[y * dst_w_usize..(y + 1) * dst_w_usize];
        for (x, out) in dst_row.iter_mut().enumerate() {
            let tx = x_taps[x];
            let (r, g, b) = bilinear_rgb(row0, row1, tx, ty, format);
            *out = rgb_to_y_int(r, g, b);
        }
    }
    let cx_taps = linear_taps(src_w_usize, dst_w_usize / 2);
    let cy_taps = linear_taps(src_h_usize, dst_h_usize / 2);
    for cy in 0..dst_h_usize / 2 {
        let ty = cy_taps[cy];
        let row0 = &src[ty.i0 * src_stride..];
        let row1 = &src[ty.i1 * src_stride..];
        let uv_row = y_len + cy * dst_w_usize;
        for cx in 0..dst_w_usize / 2 {
            let tx = cx_taps[cx];
            let (r, g, b) = bilinear_rgb(row0, row1, tx, ty, format);
            let (_, u, v) = rgb_to_uv_int(r, g, b);
            output[uv_row + cx * 2] = u;
            output[uv_row + cx * 2 + 1] = v;
        }
    }
    Ok(output)
}

#[derive(Clone, Copy)]
struct LinearTap {
    i0: usize,
    i1: usize,
    /// Дробная часть 0..=256 (fixed point 8 бит).
    frac: i32,
}

fn linear_taps(src_len: usize, dst_len: usize) -> Vec<LinearTap> {
    let mut taps = Vec::with_capacity(dst_len.max(1));
    if src_len == 0 || dst_len == 0 {
        return taps;
    }
    let scale = src_len as f64 / dst_len as f64;
    let last = src_len - 1;
    for d in 0..dst_len {
        let s = ((d as f64 + 0.5) * scale - 0.5).max(0.0);
        let base = s.floor();
        let i0 = (base as usize).min(last);
        let i1 = (i0 + 1).min(last);
        let frac = (((s - base) * 256.0).round() as i32).clamp(0, 256);
        taps.push(LinearTap { i0, i1, frac });
    }
    taps
}

#[inline]
fn bilinear_rgb(
    row0: &[u8],
    row1: &[u8],
    tx: LinearTap,
    ty: LinearTap,
    format: PixelFormat,
) -> (u8, u8, u8) {
    let x0 = tx.i0 * 4;
    let x1 = tx.i1 * 4;
    let (r00, g00, b00) = fetch_rgb(row0, x0, format);
    let (r10, g10, b10) = fetch_rgb(row0, x1, format);
    let (r01, g01, b01) = fetch_rgb(row1, x0, format);
    let (r11, g11, b11) = fetch_rgb(row1, x1, format);
    (
        lerp_fixed(r00, r10, r01, r11, tx.frac, ty.frac),
        lerp_fixed(g00, g10, g01, g11, tx.frac, ty.frac),
        lerp_fixed(b00, b10, b01, b11, tx.frac, ty.frac),
    )
}

#[inline]
fn lerp_fixed(a: u8, b: u8, c: u8, d: u8, fx: i32, fy: i32) -> u8 {
    let top = i32::from(a) * 256 + (i32::from(b) - i32::from(a)) * fx;
    let bottom = i32::from(c) * 256 + (i32::from(d) - i32::from(c)) * fx;
    let value = (top * 256 + (bottom - top) * fy + 32_768) >> 16;
    value.clamp(0, 255) as u8
}

#[inline]
fn fetch_rgb(row: &[u8], offset: usize, format: PixelFormat) -> (u8, u8, u8) {
    let b = row[offset];
    let g = row[offset + 1];
    let r = row[offset + 2];
    match format {
        PixelFormat::Bgrx => (r, g, b),
        PixelFormat::Rgbx => (b, g, r),
        PixelFormat::Nv12 => (r, g, b),
    }
}

#[inline]
fn rgb_to_y_int(r: u8, g: u8, b: u8) -> u8 {
    let r = i32::from(r);
    let g = i32::from(g);
    let b = i32::from(b);
    // BT.709 limited: Y = 16 + 219*Ylin; коэффициенты в Q16.
    let value = 16 + ((11_967 * r + 40_253 * g + 4_064 * b + 32_768) >> 16);
    value.clamp(16, 235) as u8
}

#[inline]
fn rgb_to_uv_int(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let r = i32::from(r);
    let g = i32::from(g);
    let b = i32::from(b);
    let y = rgb_to_y_int(r as u8, g as u8, b as u8);
    let u_num = -6_595 * r - 22_189 * g + 28_780 * b;
    let v_num = 28_780 * r - 26_138 * g - 2_639 * b;
    let u = (128 + ((u_num + 32_768) >> 16)).clamp(16, 240) as u8;
    let v = (128 + ((v_num + 32_768) >> 16)).clamp(16, 240) as u8;
    (y, u, v)
}

/// RGB (0..255) → BT.709 limited range Y/U/V.
#[inline]
pub fn rgb_to_yuv(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    rgb_to_uv_int(r, g, b)
}

/// Проверка доступности X11 и DRI3 для диагностики.
pub fn x11_available() -> bool {
    x11rb::connect(None).is_ok()
}

/// Информация о доступных устройствах DRM/PipeWire для диагностики.
pub fn capture_capabilities() -> Vec<String> {
    let mut result = Vec::new();
    if x11_available() {
        result.push("X11 MIT-SHM (Xorg/XWayland)".to_string());
        if let Ok((conn, screen_num)) = x11rb::connect(None) {
            let root = conn.setup().roots[screen_num].root;
            if conn
                .dri3_query_version(1, 4)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some()
            {
                let _ = root;
                result.push("X11 DRI3 DMA-BUF".to_string());
            }
        }
    }
    if crate::streaming::audio::pipewire_available() {
        result.push("PipeWire ScreenCast/portal (Wayland)".to_string());
    }
    let nodes = render_nodes();
    if !nodes.is_empty() {
        result.push(format!("GPU render nodes: {}", nodes.join(", ")));
    }
    result
}

/// Совместимость с существующей подсистемой геймпадов: список устройств
/// нужен клиентскому выбору локального геймпада; сама подсистема остаётся
/// единственной (evdev + RetroArch layouts).
pub fn gamepad_profiles_ready() -> bool {
    !gamepad::describe().devices.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_conversion_size_and_color() {
        // 2x2 сплошного красного в BGRX.
        let src = vec![
            0u8, 0, 255, 255, 0, 0, 255, 255,
            0u8, 0, 255, 255, 0, 0, 255, 255,
        ];
        let nv12 = bgra_to_nv12_scaled(&src, 2, 2, 8, PixelFormat::Bgrx, 2, 2).unwrap();
        assert_eq!(nv12.len(), 2 * 2 + 2);
        let y = nv12[0];
        assert!(y > 60 && y < 100, "Red Y must be bright: {y}");
        let u = nv12[4];
        let v = nv12[5];
        assert!(u < 128, "Red U below neutral: {u}");
        assert!(v > 150, "Red V above neutral: {v}");
    }

    #[test]
    fn nv12_scaling_rounds_even_dims_and_fits() {
        let src = vec![128u8; 3 * 2 * 4];
        let nv12 = bgra_to_nv12_scaled(&src, 3, 2, 12, PixelFormat::Bgrx, 5, 3).unwrap();
        assert_eq!(nv12.len(), 6 * 4 + 6 * 4 / 2);
    }

    #[test]
    fn nv12_rejects_short_buffer() {
        let src = vec![0u8; 4];
        assert!(bgra_to_nv12_scaled(&src, 2, 2, 8, PixelFormat::Bgrx, 2, 2).is_err());
    }

    #[test]
    fn rgb_to_yuv_limited_range() {
        let (y, _, _) = rgb_to_yuv(0, 0, 0);
        assert_eq!(y, 16);
        let (y, _, _) = rgb_to_yuv(255, 255, 255);
        assert_eq!(y, 235);
        let (_, u, v) = rgb_to_yuv(128, 128, 128);
        assert_eq!(u, 128);
        assert_eq!(v, 128);
    }
}
