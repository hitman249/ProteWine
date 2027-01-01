//! Динамическая загрузка системных мультимедийных библиотек.
//!
//! В дистрибутив ProteWine не входят GPU-драйверы, GStreamer, FFmpeg или
//! PipeWire: все они подключаются через `dlopen`/`dlsym` в момент запуска
//! стриминговой подсистемы. Это сохраняет размер бинаря и позволяет честно
//! диагностировать отсутствие нужного компонента вместо падения при старте.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock};

/// Загруженная через `dlopen` библиотека. Дескриптор не выгружается до конца
/// процесса: указатели на функции могут жить в `static`-кеше дольше объекта.
pub struct DynamicLibrary {
    handle: *mut c_void,
    name: String,
}

// `dlopen`-хендлы безопасно использовать из разных потоков: POSIX сам
// сериализует обращения к таблице символов, а функции библиотек не привязаны
// к потоку загрузчика.
unsafe impl Send for DynamicLibrary {}
unsafe impl Sync for DynamicLibrary {}

impl DynamicLibrary {
    pub fn open(candidates: &[&str]) -> Result<Self, String> {
        let mut errors = Vec::new();
        for candidate in candidates {
            let Ok(cname) = CString::new(*candidate) else {
                continue;
            };
            let handle = unsafe { libc::dlopen(cname.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if !handle.is_null() {
                return Ok(Self {
                    handle,
                    name: (*candidate).to_string(),
                });
            }
            errors.push(format!("{candidate}: {}", dlerror_message()));
        }
        Err(format!("library not found ({})", errors.join("; ")))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn symbol(&self, name: &str) -> Result<*mut c_void, String> {
        let Ok(cname) = CString::new(name) else {
            return Err(format!("invalid symbol name {name:?}"));
        };
        // dlerror() нужно сбросить перед dlsym, чтобы отличить NULL-символ.
        unsafe { libc::dlerror() };
        let pointer = unsafe { libc::dlsym(self.handle, cname.as_ptr()) };
        if pointer.is_null() {
            let message = dlerror_message();
            return Err(format!("{}: symbol {name} not found ({message})", self.name));
        }
        Ok(pointer)
    }

    pub fn symbol_optional(&self, name: &str) -> Option<*mut c_void> {
        let cname = CString::new(name).ok()?;
        unsafe { libc::dlerror() };
        let pointer = unsafe { libc::dlsym(self.handle, cname.as_ptr()) };
        if pointer.is_null() { None } else { Some(pointer) }
    }

    /// Указатель на функцию; сигнатура задаётся вызывающим кодом.
    pub unsafe fn function<T: Copy>(&self, name: &str) -> Result<T, String> {
        let pointer = self.symbol(name)?;
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&pointer) })
    }

    pub unsafe fn function_optional<T: Copy>(&self, name: &str) -> Option<T> {
        let pointer = self.symbol_optional(name)?;
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&pointer) })
    }
}

fn dlerror_message() -> String {
    let pointer = unsafe { libc::dlerror() };
    if pointer.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
}

/// Поиск символа среди уже загруженных `RTLD_GLOBAL`/плагинов GStreamer.
pub unsafe fn symbol_global<T: Copy>(name: &str) -> Option<T> {
    let cname = CString::new(name).ok()?;
    let pointer = unsafe { libc::dlsym(libc::RTLD_DEFAULT, cname.as_ptr()) };
    if pointer.is_null() {
        return None;
    }
    Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&pointer) })
}

/// Кэш загруженных библиотек по группе имён: провайдер может лежать в
/// libva.so.2 или libva.so.1, а также в дистрибутивном soname.
type LibraryEntry = (&'static str, Result<&'static DynamicLibrary, String>);

static LIBRARIES: OnceLock<Mutex<Vec<LibraryEntry>>> = OnceLock::new();

pub fn system_library(group: &'static str, candidates: &[&str]) -> Result<&'static DynamicLibrary, String> {
    let cache = LIBRARIES.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, existing)) = guard.iter().find(|(name, _)| *name == group) {
        return existing.clone();
    }
    // Библиотеки живут до конца процесса, поэтому `Box::leak` даёт
    // стабильную ссылку без блокировки мьютекса при последующих вызовах.
    let result: Result<&'static DynamicLibrary, String> = DynamicLibrary::open(candidates)
        .map(|library| &*Box::leak(Box::new(library)));
    let cloned = result.as_ref().map(|library| *library).map_err(|error| error.clone());
    guard.push((group, cloned));
    result
}

/// Строка из `CString`-указателя без проверки на null.
pub unsafe fn cstr_to_string(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
}

pub fn cstring(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| format!("string contains NUL: {text:?}"))
}

/// Проверка доступности файла устройства/библиотеки для диагностики.
pub fn file_exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

/// Перечисление узлов DRM renderD* для открытия VA-API/куда-устройств.
pub fn render_nodes() -> Vec<String> {
    let mut nodes = Vec::new();
    let Ok(entries) = std::fs::read_dir("/dev/dri") else {
        return nodes;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("renderD") {
            nodes.push(entry.path().to_string_lossy().into_owned());
        }
    }
    nodes.sort();
    nodes
}

/// GPU-вендор из sysfs (`/sys/class/drm/card*/device/vendor`).
pub fn gpu_vendors() -> Vec<(String, u16)> {
    let mut result = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return result;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let vendor_path = entry.path().join("device/vendor");
        if let Ok(text) = std::fs::read_to_string(vendor_path) {
            if let Ok(value) = u16::from_str_radix(text.trim().trim_start_matches("0x"), 16) {
                result.push((name, value));
            }
        }
    }
    result
}

/// Человекочитаемое имя вендора GPU по PCI vendor id.
pub fn vendor_name(vendor: u16) -> &'static str {
    match vendor {
        0x1002 => "AMD",
        0x10de => "NVIDIA",
        0x8086 => "Intel",
        0x1af4 => "Virtio",
        0x1a2b => "Virtio",
        0x1234 => "QEMU",
        _ => "Unknown",
    }
}

/// Есть ли активный `WAYLAND_DISPLAY`/`DISPLAY`.
/// Оценка пропускной способности исходящего линка по default-маршруту.
/// Читает /proc/net/route и /sys/class/net/<iface>/speed без внешних команд;
/// возвращает килобиты/с с запасом 20% под служебный трафик. None, если
/// интерфейс/скорость недоступны (например, виртуальный/неопределённый линк).
pub fn detect_upload_limit_kbps() -> Option<u32> {
    let route = std::fs::read_to_string("/proc/net/route").ok()?;
    let mut iface: Option<String> = None;
    for line in route.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let destination = u32::from_str_radix(cols[1], 16).unwrap_or(u32::MAX);
        let flags = u32::from_str_radix(cols[3], 16).unwrap_or(0);
        // Destination 0.0.0.0 и флаг RTF_UP (0x1) — default route.
        if destination == 0 && flags & 1 != 0 {
            iface = Some(cols[0].to_string());
            break;
        }
    }
    let iface = iface?;
    let speed_text = std::fs::read_to_string(format!("/sys/class/net/{iface}/speed")).ok()?;
    let speed_mbps: u32 = speed_text.trim().parse().ok()?;
    if speed_mbps == 0 || speed_mbps > 400_000 {
        return None;
    }
    // 80% физической скорости в kbps; остальное — запас под TCP/ARP/Control.
    speed_mbps
        .checked_mul(800)
        .filter(|value| *value >= 300)
}

pub fn display_env() -> (bool, bool) {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    (wayland, x11)
}

/// C-ошибка `errno` в строку.
pub fn errno_text() -> String {
    let code = std::io::Error::last_os_error();
    code.to_string()
}

/// Вызов `ioctl` с 32-битным/указательным аргументом.
pub unsafe fn ioctl(fd: RawFd, request: libc::c_ulong, argument: libc::c_uint) -> Result<(), String> {
    let result = unsafe { libc::ioctl(fd, request, argument) };
    if result < 0 {
        Err(errno_text())
    } else {
        Ok(())
    }
}

pub type RawFd = std::os::fd::RawFd;

/// Записать `i32`/строку/вывод C-функции безопасно.
pub unsafe fn take_c_string(pointer: *mut c_char, free_with_g_free: bool) -> String {
    if pointer.is_null() {
        return String::new();
    }
    let text = unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned();
    if free_with_g_free {
        unsafe { libc::free(pointer as *mut c_void) };
    }
    text
}

/// Время монотонного таймера в микросекундах от начала процесса.
pub fn monotonic_us() -> u64 {
    use std::sync::OnceLock;
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);
    start.elapsed().as_micros() as u64
}

/// Подавить SIGPIPE при записи в сокет сигнализации/локальный транспорт.
pub fn ignore_sigpipe() {
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// Системный вызов `eventfd` для wake-up потока.
pub fn eventfd(initial: u32) -> Result<RawFd, String> {
    let fd = unsafe { libc::eventfd(initial, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if fd < 0 { Err(errno_text()) } else { Ok(fd) }
}

pub fn write_eventfd(fd: RawFd) {
    let one: u64 = 1;
    unsafe {
        libc::write(fd, &one as *const u64 as *const c_void, std::mem::size_of::<u64>());
    }
}

pub fn read_eventfd(fd: RawFd) {
    let mut one: u64 = 0;
    unsafe {
        libc::read(fd, &mut one as *mut u64 as *mut c_void, std::mem::size_of::<u64>());
    }
}

/// Маленькая обёртка над `getrandom` для кодов приглашений и session id.
pub fn random_bytes(size: usize) -> Result<Vec<u8>, String> {
    let mut buffer = vec![0u8; size];
    getrandom::fill(&mut buffer).map_err(|error| format!("getrandom: {error}"))?;
    Ok(buffer)
}

/// Проверка, что бинарник/рантайм собраны под Linux x86_64 (целевая платформа).
pub fn supported_platform() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64"))
}

/// C `int` для FFI-обёрток, чтобы не путать типы.
pub type CInt = c_int;
