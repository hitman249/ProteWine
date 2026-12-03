//! ОС-примитивы Linux: память, диски, machine-id, окружение, аргументы.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderInfo {
    pub root: String,
    pub cwd: String,
    pub home: String,
    pub exec_path: String,
    pub args: Vec<String>,
    pub start_file: String,
}

static FOLDERS: OnceLock<FolderInfo> = OnceLock::new();

/// Задать корневые пути один раз при старте процесса.
pub fn set_folders(folders: FolderInfo) -> anyhow::Result<()> {
    FOLDERS
        .set(folders)
        .map_err(|_| anyhow::anyhow!("folders are already set"))
}

pub fn folders() -> FolderInfo {
    FOLDERS
        .get()
        .cloned()
        .unwrap_or_else(|| FolderInfo {
            root: std::env::current_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("/"))
                .to_string_lossy()
                .into_owned(),
            cwd: std::env::current_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("/"))
                .to_string_lossy()
                .into_owned(),
            home: home_dir(),
            exec_path: std::env::current_exe()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            args: std::env::args().collect(),
            start_file: String::new(),
        })
}

pub fn home_dir() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/root".to_string())
}

pub fn get_os_family() -> &'static str {
    "linux"
}

pub fn get_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    }
}

pub fn get_pid() -> u32 {
    std::process::id()
}

pub fn machine_id() -> String {
    for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(text) = std::fs::read_to_string(path) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

pub fn dist_id() -> String {
    let Ok(text) = std::fs::read_to_string("/etc/os-release") else {
        return String::new();
    };
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("ID=") {
            return value.trim().trim_matches('"').to_string();
        }
    }
    String::new()
}

#[derive(Debug, Clone, Default)]
pub struct MemoryInfo {
    pub total_bytes: u64,
    pub used_bytes: u64,
}

pub fn memory_info() -> MemoryInfo {
    let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
        return MemoryInfo::default();
    };
    let mut total = 0u64;
    let mut available = 0u64;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("MemTotal:") {
            total = parse_kib(value);
        } else if let Some(value) = line.strip_prefix("MemAvailable:") {
            available = parse_kib(value);
        }
    }
    MemoryInfo {
        total_bytes: total,
        used_bytes: total.saturating_sub(available),
    }
}

fn parse_kib(value: &str) -> u64 {
    value
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse::<u64>()
        .map(|kib| kib * 1024)
        .unwrap_or(0)
}

/// Потребление памяти процессом: resident pages из /proc/self/statm.
pub fn process_memory() -> u64 {
    let Ok(text) = std::fs::read_to_string("/proc/self/statm") else {
        return 0;
    };
    let pages: u64 = text
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    pages * page_size()
}

fn page_size() -> u64 {
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) as u64 }
}

#[derive(Debug, Clone, Default)]
pub struct StorageInfo {
    pub total_bytes: u64,
    pub used_bytes: u64,
}

pub fn storage_info(path: &str) -> StorageInfo {
    let c_path = match std::ffi::CString::new(path) {
        Ok(path) => path,
        Err(_) => return StorageInfo::default(),
    };
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c_path.as_ptr(), &mut stat) != 0 {
            return StorageInfo::default();
        }
        let total = stat.f_blocks as u64 * stat.f_frsize as u64;
        let free = stat.f_bavail as u64 * stat.f_frsize as u64;
        StorageInfo {
            total_bytes: total,
            used_bytes: total.saturating_sub(free),
        }
    }
}

// ── Окружение ───────────────────────────────────────────────────────

static ENV: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn loaded_env() -> &'static Mutex<HashMap<String, String>> {
    ENV.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Загрузить dotenv-файл: KEY=VALUE, комментарии `#`, кавычки снимаются.
pub fn load_env(path: &str) -> anyhow::Result<()> {
    let text = std::fs::read_to_string(path)?;
    let mut env = loaded_env().lock().unwrap();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let value = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        env.insert(key.to_string(), value.to_string());
    }
    Ok(())
}

pub fn env_get(name: &str) -> Option<String> {
    if let Ok(value) = std::env::var(name) {
        return Some(value);
    }
    loaded_env().lock().unwrap().get(name).cloned()
}

pub fn env_exists(name: &str) -> bool {
    env_get(name).is_some()
}

pub fn env_set(name: &str, value: &str) {
    // `std::env::set_var` небезопасен в многопоточном процессе; храним в своей таблице.
    loaded_env()
        .lock()
        .unwrap()
        .insert(name.to_string(), value.to_string());
}

pub fn env_all() -> Arc<HashMap<String, String>> {
    let mut map: HashMap<String, String> = std::env::vars().collect();
    map.extend(loaded_env().lock().unwrap().clone());
    Arc::new(map)
}
