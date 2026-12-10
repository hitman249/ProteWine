//! Файловая система: копирование с прогрессом, hardlinks, symlinks, glob, анализ.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::progress::Progress;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stat {
    pub size: u64,
    pub mtime_ms: u64,
    pub mode: u32,
    pub is_file: bool,
    pub is_directory: bool,
    pub is_symlink: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
}

/// Тип записи обхода дерева.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WalkKind {
    File,
    Dir,
    Symlink,
}

/// Запись одного обхода дерева. `size` — `stat` самой записи: у симлинка это
/// длина ссылки, а не размер цели (цель может быть вне дерева).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkEntry {
    pub path: String,
    pub kind: WalkKind,
    pub size: u64,
}

/// Параметры обхода. По умолчанию симлинки не разворачиваются.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WalkOptions {
    pub follow: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CopyOptions {
    pub overwrite: bool,
    pub follow: bool,
    pub link: bool,
    pub recursive: bool,
}

pub fn exists(path: &str) -> bool {
    let path = Path::new(path);
    fs::symlink_metadata(path).is_ok() || path.exists()
}

pub fn stat(path: &str) -> anyhow::Result<Stat> {
    let metadata = fs::symlink_metadata(path)?;
    let file_type = metadata.file_type();
    let mtime_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    Ok(Stat {
        size: metadata.len(),
        mtime_ms,
        mode: mode_of(&metadata),
        is_file: file_type.is_file(),
        is_directory: file_type.is_dir(),
        is_symlink: file_type.is_symlink(),
    })
}

pub fn is_directory(path: &str) -> bool {
    fs::metadata(path).map(|metadata| metadata.is_dir()).unwrap_or(false)
}

pub fn is_file(path: &str) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_file())
        .unwrap_or(false)
}

pub fn is_symlink(path: &str) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

pub fn mkdir(path: &str) -> anyhow::Result<()> {
    if !is_directory(path) {
        fs::create_dir_all(path)?;
        chmod_one(path, 0o755)?;
    }
    Ok(())
}

pub fn rm(path: &str) -> anyhow::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return Ok(()),
    };
    if metadata.file_type().is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub fn mv(from: &str, to: &str, overwrite: bool) -> anyhow::Result<()> {
    if !exists(from) {
        return Err(anyhow::anyhow!("mv: source does not exist: {from}"));
    }
    if exists(to) {
        if !overwrite {
            return Err(anyhow::anyhow!("mv: destination exists: {to}"));
        }
        rm(to)?;
    }
    if let Some(parent) = Path::new(to).parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        // Другая ФС: rename невозможен, копируем и удаляем источник.
        Err(_) => {
            let mut progress = |_progress: Progress| {};
            cp(from, to, &CopyOptions { overwrite: true, recursive: true, ..Default::default() }, &mut progress)?;
            rm(from)
        }
    }
}

pub fn cp(
    src: &str,
    dest: &str,
    options: &CopyOptions,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(src)?;
    if metadata.file_type().is_dir() {
        if !options.recursive {
            return Err(anyhow::anyhow!("cp: {src} is a directory and recursive is false"));
        }
        copy_tree(src, dest, options, progress)
    } else if metadata.file_type().is_symlink() {
        copy_symlink(src, dest, options)
    } else {
        if let Some(parent) = Path::new(dest).parent() {
            fs::create_dir_all(parent)?;
        }
        copy_file(src, dest, options, progress)
    }
}

pub fn copy_tree(
    src: &str,
    dest: &str,
    options: &CopyOptions,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    let total = analyze(src).bytes;
    let mut items = 0u64;
    let mut transferred = 0u64;
    let mut report = |items: u64, transferred: u64, path: &Path| {
        let mut payload = Progress::new("copy").with_bytes(total, transferred);
        payload.items_count = Some(items);
        payload.items_complete = Some(items);
        payload.path = Some(path.to_string_lossy().into_owned());
        payload.name = path.file_name().map(|name| name.to_string_lossy().into_owned());
        progress(payload);
    };

    for entry in WalkDir::new(src)
        .follow_links(options.follow)
        .into_iter()
        .filter_map(Result::ok)
    {
        let path = entry.path();
        let relative = path.strip_prefix(src).unwrap_or(path);
        let target = if relative.as_os_str().is_empty() {
            PathBuf::from(dest)
        } else {
            Path::new(dest).join(relative)
        };
        let file_type = entry.file_type();
        if file_type.is_dir() {
            fs::create_dir_all(&target)?;
        } else if file_type.is_symlink() {
            copy_symlink(&path.to_string_lossy(), &target.to_string_lossy(), options)?;
        } else {
            let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
            copy_file(&path.to_string_lossy(), &target.to_string_lossy(), options, &mut |_| {})?;
            transferred += size;
        }
        items += 1;
        report(items, transferred, path);
    }
    report(items, total, Path::new(src));
    Ok(())
}

fn copy_symlink(src: &str, dest: &str, options: &CopyOptions) -> anyhow::Result<()> {
    if options.follow {
        let target = fs::read_link(src)?;
        let absolute = if target.is_absolute() {
            target
        } else {
            Path::new(src).parent().unwrap_or(Path::new(".")).join(target)
        };
        return copy_file(&absolute.to_string_lossy(), dest, options, &mut |_| {});
    }
    let link = fs::read_link(src)?;
    if exists(dest) {
        if !options.overwrite {
            return Err(anyhow::anyhow!("cp: destination exists: {dest}"));
        }
        rm(dest)?;
    }
    if let Some(parent) = Path::new(dest).parent() {
        fs::create_dir_all(parent)?;
    }
    std::os::unix::fs::symlink(link, dest)?;
    Ok(())
}

fn copy_file(
    src: &str,
    dest: &str,
    options: &CopyOptions,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    if options.link {
        if exists(dest) {
            if !options.overwrite {
                return Err(anyhow::anyhow!("cp: destination exists: {dest}"));
            }
            rm(dest)?;
        }
        fs::hard_link(src, dest)?;
        let mut payload = Progress::new("copy").with_bytes(0, 0);
        payload.success = true;
        payload.progress = 100.0;
        payload.path = Some(dest.to_string());
        payload.items_count = Some(1);
        payload.items_complete = Some(1);
        progress(payload);
        return Ok(());
    }

    let metadata = fs::metadata(src)?;
    let total = metadata.len();
    if exists(dest) {
        if !options.overwrite {
            return Err(anyhow::anyhow!("cp: destination exists: {dest}"));
        }
        rm(dest)?;
    }
    if let Some(parent) = Path::new(dest).parent() {
        fs::create_dir_all(parent)?;
    }

    let mut reader = fs::File::open(src)?;
    let mut writer = fs::File::create(dest)?;
    let mut buffer = vec![0u8; 256 * 1024];
    let mut transferred = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        writer.write_all(&buffer[..read])?;
        transferred += read as u64;
        let mut payload = Progress::new("copy").with_bytes(total, transferred);
        payload.path = Some(dest.to_string());
        payload.name = Path::new(dest).file_name().map(|name| name.to_string_lossy().into_owned());
        payload.items_count = Some(1);
        payload.items_complete = Some(1);
        progress(payload);
    }
    // Права файла-источника: wine/winetricks требуют executable-биты.
    let mode = mode_of(&metadata);
    chmod_one(dest, mode)?;
    Ok(())
}

/// Обход каталога одним проходом. `glob(path + "/**")` отдаёт только каталоги,
/// а `glob(path + "/**/*")` разворачивает каталоги-симлинки: `drive_c/users/
/// Default/Desktop` ведёт в домашний каталог хоста, и снапшот затянул бы чужие
/// файлы. `WalkDir` по умолчанию симлинки не разворачивает — запись-симлинк
/// попадает в результат, но содержимое цели не обходится.
pub fn walk(path: &str, options: &WalkOptions) -> anyhow::Result<Vec<WalkEntry>> {
    if !exists(path) {
        return Ok(Vec::new());
    }

    let mut entries = Vec::new();

    for entry in WalkDir::new(path).follow_links(options.follow).into_iter() {
        let entry = match entry {
            Ok(entry) => entry,
            // Нечитаемая запись не обрывает обход: снапшоту нужно всё
            // остальное дерево.
            Err(_) => continue,
        };

        // Корень — сам каталог анализа, а не его содержимое.
        if entry.depth() == 0 {
            continue;
        }

        let file_type = entry.file_type();
        let kind = if file_type.is_symlink() {
            WalkKind::Symlink
        } else if file_type.is_dir() {
            WalkKind::Dir
        } else {
            WalkKind::File
        };
        let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);

        entries.push(WalkEntry {
            path: entry.path().to_string_lossy().into_owned(),
            kind,
            size,
        });
    }

    // Порядок как у прежнего `glob` — по пути, а не по порядку `read_dir`:
    // снапшот сравнивает filelist построчно, и порядок before/after должен
    // совпадать при неизменном дереве.
    entries.sort_by(|left, right| left.path.cmp(&right.path));

    Ok(entries)
}

pub fn glob(pattern: &str) -> anyhow::Result<Vec<String>> {
    let mut results = Vec::new();
    for expanded in brace_expand(pattern) {
        let options = glob::MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };
        let entries = glob::glob_with(&expanded, options)?;
        for entry in entries {
            if let Ok(path) = entry {
                results.push(path.to_string_lossy().into_owned());
            }
        }
    }
    results.sort();
    results.dedup();
    Ok(results)
}

/// `*.{EXE,exe}` → несколько шаблонов. glob crate не умеет braces, npm glob умеет.
fn brace_expand(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_string()];
    };
    let Some(close_relative) = pattern[open..].find('}') else {
        return vec![pattern.to_string()];
    };
    let close = open + close_relative;
    let prefix = &pattern[..open];
    let suffix = &pattern[close + 1..];
    let alternatives: Vec<String> = pattern[open + 1..close]
        .split(',')
        .flat_map(|alternative| brace_expand(&format!("{prefix}{alternative}{suffix}")))
        .collect();
    alternatives
}

pub fn read_dir(path: &str) -> anyhow::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

pub fn read_file_bytes(path: &str) -> anyhow::Result<Vec<u8>> {
    Ok(fs::read(path)?)
}

pub fn read_file_text(path: &str) -> anyhow::Result<String> {
    Ok(crate::text::decode(&fs::read(path)?, None))
}

pub fn save_file(path: &str, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = Path::new(path).parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)?;
    Ok(())
}

pub fn append_file(path: &str, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = Path::new(path).parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

/// `chmod +x -R`: исполняемые файлы и каталоги.
pub fn chmod(path: &str) -> anyhow::Result<()> {
    if is_directory(path) {
        for entry in WalkDir::new(path).into_iter().filter_map(Result::ok) {
            let entry_path = entry.path().to_string_lossy().into_owned();
            let mode = if entry.file_type().is_dir() { 0o755 } else { 0o755 };
            chmod_one(&entry_path, mode)?;
        }
    } else {
        chmod_one(path, 0o755)?;
    }
    Ok(())
}

fn chmod_one(path: &str, mode: u32) -> anyhow::Result<()> {
    let c_path = std::ffi::CString::new(path)?;
    if unsafe { libc::chmod(c_path.as_ptr(), mode as libc::mode_t) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

fn mode_of(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o7777
}

pub fn realpath(path: &str) -> anyhow::Result<String> {
    Ok(fs::canonicalize(path)?.to_string_lossy().into_owned())
}

pub fn readlink(path: &str) -> anyhow::Result<String> {
    Ok(fs::read_link(path)?.to_string_lossy().into_owned())
}

/// `touch`: обновить mtime, не меняя содержимое (resetFileTimestamps).
pub fn touch(path: &str) -> anyhow::Result<()> {
    let now = std::time::SystemTime::now();
    let file = fs::OpenOptions::new().write(true).open(path)?;
    file.set_modified(now)?;
    Ok(())
}

/// `ln -sfr`: относительный symlink от каталога ссылки к источнику.
pub fn ln(src: &str, link: &str) -> anyhow::Result<()> {
    let link_path = Path::new(link);
    let parent = link_path.parent().unwrap_or(Path::new("."));
    let relative = crate::path::relative(&parent.to_string_lossy(), src);
    if exists(link) {
        rm(link)?;
    }
    fs::create_dir_all(parent)?;
    std::os::unix::fs::symlink(relative, link)?;
    Ok(())
}

pub fn md5(path: &str) -> anyhow::Result<String> {
    crate::hash::md5_file(path)
}

pub fn analyze(path: &str) -> Analysis {
    let mut analysis = Analysis::default();
    if !exists(path) {
        return analysis;
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return analysis,
    };
    if metadata.file_type().is_dir() {
        for entry in WalkDir::new(path).into_iter().filter_map(Result::ok) {
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if metadata.is_dir() {
                analysis.dirs += 1;
            } else {
                analysis.files += 1;
                analysis.bytes += metadata.len();
            }
        }
    } else {
        analysis.files = 1;
        analysis.bytes = metadata.len();
    }
    analysis
}

pub fn tmp_dir() -> String {
    std::env::temp_dir().to_string_lossy().into_owned()
}
