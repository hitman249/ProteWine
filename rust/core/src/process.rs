//! Процессы Linux: exec через sh, spawn с process group, which, exists(pid).

use std::collections::HashMap;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};

#[derive(Debug, Clone, Default)]
pub struct SpawnOptions {
    pub cwd: Option<String>,
    pub env: HashMap<String, String>,
    pub shell: bool,
    /// Своя process group: killTree убивает всю группу.
    pub detached: bool,
    /// Завершать процесс сигналом SIGTERM при смерти родительского процесса.
    /// Нужно окнам-сателлитам (FPS Test), которые не должны пережить меню.
    pub pdeathsig: bool,
}

pub struct Spawned {
    pub pid: u32,
    pub pgid: i64,
    pub child: Child,
}

/// Общий запуск `sh -c` с дополнительным окружением.
fn shell_output(cmd: &str, env: &HashMap<String, String>) -> std::io::Result<std::process::Output> {
    let mut command = Command::new("sh");
    command.arg("-c").arg(cmd);
    for (key, value) in env {
        command.env(key, value);
    }
    command.output()
}

pub fn exec(cmd: &str) -> anyhow::Result<String> {
    let env = HashMap::new();
    let output = shell_output(cmd, &env)?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// `exec` с явным окружением: прокси-подсистема добавляет `ALL_PROXY`, не
/// трогая глобальный env процесса.
pub fn exec_env(cmd: &str, env: &HashMap<String, String>) -> anyhow::Result<String> {
    let output = shell_output(cmd, env)?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub fn exec_bytes(cmd: &str) -> anyhow::Result<Vec<u8>> {
    let env = HashMap::new();
    let output = shell_output(cmd, &env)?;
    Ok(output.stdout)
}

/// `exec_bytes` с явным окружением (те же прокси-переменные, что у spawn).
pub fn exec_bytes_env(cmd: &str, env: &HashMap<String, String>) -> anyhow::Result<Vec<u8>> {
    let output = shell_output(cmd, env)?;
    Ok(output.stdout)
}

pub fn exists(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// Ищет команду в PATH и проверяет executable-бит.
pub fn which(command: &str) -> Option<String> {
    if command.contains('/') {
        let path = std::path::Path::new(command);
        return is_executable(path).then(|| command.to_string());
    }
    let path_var = std::env::var("PATH").unwrap_or_default();
    for dir in path_var.split(':') {
        let candidate = std::path::Path::new(dir).join(command);
        if is_executable(&candidate) {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(metadata) => metadata.is_file() && metadata.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

pub fn spawn(cmd: &str, args: &[String], options: &SpawnOptions) -> anyhow::Result<Spawned> {
    let mut command = if options.shell {
        let mut command = Command::new("sh");
        command.arg("-c").arg(cmd);
        command
    } else {
        let mut command = Command::new(cmd);
        command.args(args);
        command
    };

    if let Some(cwd) = &options.cwd {
        command.current_dir(cwd);
    }
    for (key, value) in &options.env {
        command.env(key, value);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // setsid делает дочерний процесс лидером своей группы: killTree шлёт сигнал всей группе.
    // PR_SET_PDEATHSIG привязывает сателлит к времени жизни родителя, даже если
    // родитель завершился аварийно или его окно закрыто средствами WM.
    let pdeathsig = options.pdeathsig;
    // В дочернем процессе getppid() вернёт PID того, кто вызвал fork.
    let parent_pid = std::process::id() as libc::pid_t;
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if pdeathsig {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // Родитель мог умереть между fork и prctl: сигнал тогда не придёт.
                if libc::getppid() != parent_pid {
                    libc::_exit(0);
                }
            }
            Ok(())
        });
    }

    let child = command.spawn()?;
    let pid = child.id();
    Ok(Spawned {
        pid,
        pgid: -(pid as i64),
        child,
    })
}

/// Прямые потомки процесса. Ядро отдаёт их без обхода всего `/proc`.
fn children(pid: u32) -> Vec<u32> {
    let path = format!("/proc/{pid}/task/{pid}/children");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };

    text.split_whitespace()
        .filter_map(|chunk| chunk.parse::<u32>().ok())
        .collect()
}

/// Все потомки `pid`, включая его самого. Порядок — post-order: сначала дети,
/// потом родитель. Это важно для `kill_tree`, иначе убитый родитель отдаёт
/// детей init и их PID уже не найти через `/proc/<parent>/.../children`.
pub fn descendants(pid: u32) -> Vec<u32> {
    fn visit(current: u32, result: &mut Vec<u32>) {
        for child in children(current) {
            visit(child, result);
        }
        result.push(current);
    }

    let mut result = Vec::new();
    visit(pid, &mut result);
    result
}

/// Сигнал всему дереву процесса.
///
/// Группового `kill(-pid)` недостаточно: Proton/steam-runtime запускает
/// `pv-adverb` и wine в отдельных сессиях (`setsid`), поэтому игра переживает
/// убийство группы шелла. Поэтому сначала собираем всех потомков по
/// `/proc/<pid>/task/<pid>/children`, затем шлём сигнал детям и только потом
/// родителю.
pub fn kill_tree(pid: u32, signal: i32) -> bool {
    let mut killed = false;

    for target in descendants(pid) {
        if kill(target, signal) {
            killed = true;
        }
    }

    // Группа может содержать процессы, не попавшие в дерево (например,
    // потомков, уже отдавших себя init). Групповой сигнал остаётся дешёвым
    // дополнением и не считается ошибкой, если он не сработал.
    unsafe {
        if libc::kill(-(pid as i32), signal) == 0 {
            killed = true;
        }
    }

    killed
}

pub fn kill(pid: u32, signal: i32) -> bool {
    unsafe { libc::kill(pid as i32, signal) == 0 }
}
