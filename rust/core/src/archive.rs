//! Архивы: zip, tar.gz, tar.bz2, tar.xz, tar.zst и 7z распаковываются нативно.
//! rar/exe остаются внешними утилитами.

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::progress::Progress;

/// Нативно поддерживаемые форматы.
pub fn is_native_archive(path: &str) -> bool {
    let extension = crate::path::extname(path).to_ascii_lowercase();
    matches!(
        extension.as_str(),
        ".zip" | ".jar" | ".tar" | ".tar.gz" | ".tgz" | ".gz" | ".tar.bz2" | ".tbz2" | ".tbz"
            | ".tar.bz" | ".tar.xz" | ".xz" | ".tar.zst" | ".zst" | ".pol" | ".7z"
    ) || path.to_ascii_lowercase().ends_with(".tar.gz")
}

pub fn extract(
    path: &str,
    dest: &str,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    let lower = path.to_ascii_lowercase();
    std::fs::create_dir_all(dest)?;
    if lower.ends_with(".zip") || lower.ends_with(".jar") {
        return extract_zip(path, dest, progress);
    }
    if lower.ends_with(".7z") {
        return extract_7z(path, dest, progress);
    }
    if lower.ends_with(".tar") {
        let (reader, consumed) = counting_input(BufReader::new(File::open(path)?));
        return extract_tar(reader, path, dest, consumed, progress);
    }
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || lower.ends_with(".gz") {
        let (input, consumed) = counting_input(BufReader::new(File::open(path)?));
        let reader = flate2::read::GzDecoder::new(input);
        return extract_tar(reader, path, dest, consumed, progress);
    }
    if lower.ends_with(".tar.bz2")
        || lower.ends_with(".tbz2")
        || lower.ends_with(".tbz")
        || lower.ends_with(".tar.bz")
        || lower.ends_with(".pol")
    {
        let (input, consumed) = counting_input(BufReader::new(File::open(path)?));
        let reader = bzip2::read::BzDecoder::new(input);
        return extract_tar(reader, path, dest, consumed, progress);
    }
    if lower.ends_with(".tar.xz") || lower.ends_with(".xz") {
        let (input, consumed) = counting_input(BufReader::new(File::open(path)?));
        let reader = xz2::read::XzDecoder::new(input);
        return extract_tar(reader, path, dest, consumed, progress);
    }
    if lower.ends_with(".tar.zst") || lower.ends_with(".zst") {
        let (input, consumed) = counting_input(BufReader::new(File::open(path)?));
        let decoder = zstd::stream::read::Decoder::new(input)?;
        return extract_tar(decoder, path, dest, consumed, progress);
    }
    Err(anyhow::anyhow!(
        "archive: {path} needs an external unpacker (rar/exe)"
    ))
}

/// Нативная распаковка 7z. OptiScaler поставляется только в .7z, а в переносимой
/// сборке ProteWine нет внешнего `7z`: solid-архивы с LZMA2/BCJ2 должен уметь
/// распаковывать встроенный Rust-core.
fn extract_7z(
    path: &str,
    dest: &str,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    use sevenz_rust2::{default_entry_extract_fn, safe_join, ArchiveReader, Password};

    let mut reader = ArchiveReader::open(path, Password::empty())
        .map_err(|error| anyhow::anyhow!("7z open {path}: {error}"))?;
    let items_count: u64 = reader.archive().files.len() as u64;
    let total_bytes: u64 = reader
        .archive()
        .files
        .iter()
        .map(|entry| entry.size())
        .sum();
    let dest_root: PathBuf = PathBuf::from(dest);
    let mut items_complete = 0u64;
    let mut bytes = 0u64;
    let progress_fn = progress;

    reader
        .for_each_entries(|entry, input| {
            let target = if entry.is_directory()
                && (entry.name().is_empty() || entry.name() == "." || entry.name() == "./")
            {
                dest_root.clone()
            } else {
                safe_join(&dest_root, entry.name())?
            };
            let result = default_entry_extract_fn(entry, input, &target)?;
            let entry_name = entry.name().to_string();
            let entry_size = entry.size();
            items_complete += 1;
            bytes += entry_size;

            let mut payload = Progress::new("extract").with_bytes(total_bytes, bytes.min(total_bytes));
            payload.items_count = Some(items_count);
            payload.items_complete = Some(items_complete);
            payload.path = Some(path.to_string());
            payload.name = Some(entry_name);
            progress_fn(payload);

            Ok(result)
        })
        .map_err(|error| anyhow::anyhow!("7z extract {path}: {error}"))?;

    let mut payload = Progress::new("extract").with_bytes(total_bytes, total_bytes);
    payload.success = true;
    payload.progress = 100.0;
    payload.path = Some(path.to_string());
    payload.items_count = Some(items_count);
    payload.items_complete = Some(items_complete);
    progress_fn(payload);
    Ok(())
}

fn extract_zip(
    path: &str,
    dest: &str,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let items_count = archive.len() as u64;
    let mut items_complete = 0u64;
    let mut bytes = 0u64;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let Some(relative) = entry.enclosed_name().map(|name| name.to_path_buf()) else {
            continue;
        };
        let target = Path::new(dest).join(&relative);
        let mode = entry.unix_mode().unwrap_or(0o644);
        if entry.is_dir() {
            std::fs::create_dir_all(&target)?;
            crate::fs::mkdir(&target.to_string_lossy())?;
        } else if mode & 0o170000 == 0o120000 {
            // Symlink в zip: содержимое файла — цель ссылки.
            let mut link = String::new();
            entry.read_to_string(&mut link)?;
            crate::fs::ln(&link, &target.to_string_lossy())?;
        } else {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target)?;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let read = entry.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                out.write_all(&buffer[..read])?;
                bytes += read as u64;
            }
            chmod(&target, mode as u32);
        }
        items_complete += 1;
        let mut payload = Progress::new("extract");
        payload.items_count = Some(items_count);
        payload.items_complete = Some(items_complete);
        payload.total_bytes = items_count;
        payload.transferred_bytes = items_complete;
        payload.progress = if items_count == 0 {
            100.0
        } else {
            items_complete as f64 / items_count as f64 * 100.0
        };
        payload.total_bytes_formatted = crate::progress::format_bytes(bytes);
        payload.transferred_bytes_formatted = crate::progress::format_bytes(bytes);
        payload.path = Some(path.to_string());
        payload.name = Some(relative.to_string_lossy().into_owned());
        progress(payload);
    }

    let mut payload = Progress::new("extract").with_bytes(bytes, bytes);
    payload.success = true;
    payload.progress = 100.0;
    payload.path = Some(path.to_string());
    payload.items_count = Some(items_count);
    payload.items_complete = Some(items_complete);
    progress(payload);
    Ok(())
}

/// Считает прочитанные из файла архива (сжатые) байты, чтобы показывать
/// прогресс распаковки. Счётчик общий (Arc): декодер читает файл через свой
/// буфер, а прогресс читается снаружи.
struct CountingReader<R: Read> {
    inner: R,
    read: Arc<AtomicU64>,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.read.fetch_add(read as u64, Ordering::Relaxed);
        Ok(read)
    }
}

/// Обёртка входного файла архива и её счётчик сжатых байт.
fn counting_input<R: Read>(inner: R) -> (CountingReader<R>, Arc<AtomicU64>) {
    let counter = Arc::new(AtomicU64::new(0));
    let reader = CountingReader {
        inner,
        read: counter.clone(),
    };
    (reader, counter)
}

/// `total_bytes` — размер архива, `transferred_bytes` — прочитанные из файла
/// сжатые байты. Распакованный объём больше архива, поэтому раньше
/// `transferredBytes` превышал `totalBytes` (278.5 MB / 93.7 MB), а процент
/// упирался в 100 в начале распаковки.
///
/// Общее число записей tar заранее неизвестно, поэтому `items_count` не
/// отдаём: иначе UI показывал фиктивное `[1116/1116]` на каждом кадре.
fn extract_tar<R: Read>(
    reader: R,
    archive_path: &str,
    dest: &str,
    consumed: Arc<AtomicU64>,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    let total = std::fs::metadata(archive_path).map(|metadata| metadata.len()).unwrap_or(0);
    let mut archive = tar::Archive::new(reader);
    let mut items = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        entry.unpack_in(dest)?;
        items += 1;

        let read = consumed.load(Ordering::Relaxed).min(total);
        let mut payload = Progress::new("extract").with_bytes(total, read);
        payload.items_complete = Some(items);
        payload.path = Some(archive_path.to_string());
        payload.name = entry
            .path()
            .ok()
            .map(|path| path.to_string_lossy().into_owned());
        progress(payload);
    }
    let mut payload = Progress::new("extract").with_bytes(total, total);
    payload.success = true;
    payload.progress = 100.0;
    payload.path = Some(archive_path.to_string());
    payload.items_complete = Some(items);
    progress(payload);
    Ok(())
}

fn chmod(path: &Path, mode: u32) {
    if let Ok(c_path) = std::ffi::CString::new(path.to_string_lossy().into_owned()) {
        unsafe {
            libc::chmod(c_path.as_ptr(), mode as libc::mode_t);
        }
    }
}

pub fn pack(dir: &str, dest: &str, progress: &mut dyn FnMut(Progress)) -> anyhow::Result<()> {
    let lower = dest.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        return pack_zip(dir, dest, progress);
    }
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return pack_tar_gz(dir, dest, progress);
    }
    Err(anyhow::anyhow!(
        "archive: packing to {dest} is not supported (zip/tar.gz only)"
    ))
}

fn pack_tar_gz(
    dir: &str,
    dest: &str,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    let total = crate::fs::analyze(dir).bytes;
    let file = File::create(dest)?;
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut builder = tar::Builder::new(encoder);
    let mut written = 0u64;
    for entry in walkdir::WalkDir::new(dir).into_iter().filter_map(Result::ok) {
        let path = entry.path();
        let relative = path.strip_prefix(dir).unwrap_or(path);
        if relative.as_os_str().is_empty() {
            continue;
        }
        if entry.file_type().is_dir() {
            builder.append_dir(relative, path)?;
        } else if entry.file_type().is_file() {
            let metadata = entry.metadata()?;
            builder.append_path_with_name(path, relative)?;
            written += metadata.len();
        }
        let mut payload = Progress::new("packing").with_bytes(total, written);
        payload.path = Some(path.to_string_lossy().into_owned());
        progress(payload);
    }
    let encoder = builder.into_inner()?;
    encoder.finish()?;
    let mut payload = Progress::new("packing").with_bytes(total, total);
    payload.success = true;
    payload.progress = 100.0;
    progress(payload);
    Ok(())
}

fn pack_zip(dir: &str, dest: &str, progress: &mut dyn FnMut(Progress)) -> anyhow::Result<()> {
    use zip::write::SimpleFileOptions;
    let total = crate::fs::analyze(dir).bytes;
    let file = File::create(dest)?;
    let mut writer = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut written = 0u64;
    for entry in walkdir::WalkDir::new(dir).into_iter().filter_map(Result::ok) {
        let path = entry.path();
        let relative = path.strip_prefix(dir).unwrap_or(path);
        if relative.as_os_str().is_empty() {
            continue;
        }
        let name = relative.to_string_lossy().replace('\\', "/");
        if entry.file_type().is_dir() {
            writer.add_directory(name, options)?;
        } else if entry.file_type().is_file() {
            let metadata = entry.metadata()?;
            writer.start_file(name.clone(), options)?;
            let mut reader = File::open(path)?;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let read = reader.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                writer.write_all(&buffer[..read])?;
            }
            written += metadata.len();
        }
        let mut payload = Progress::new("packing").with_bytes(total, written);
        payload.path = Some(path.to_string_lossy().into_owned());
        progress(payload);
    }
    writer.finish()?;
    let mut payload = Progress::new("packing").with_bytes(total, total);
    payload.success = true;
    payload.progress = 100.0;
    progress(payload);
    Ok(())
}

pub fn unpack_paths(path: &str, dest: &str) -> PathBuf {
    Path::new(dest).join(
        Path::new(path)
            .file_name()
            .unwrap_or_default(),
    )
}

/// Запись содержимого архива для просмотра в UI. Путь нормализован к
/// прямым слэшам и корню архива; каталоги имеют `directory = true`.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntry {
    pub path: String,
    pub directory: bool,
    pub size: u64,
}

/// Нормализация имени записи архива: `./` и двойные слэши убираются,
/// обратные слэши заменяются, выход за корень (`..`) отбрасывается.
fn clean_entry_name(raw: &str) -> Option<String> {
    let replaced = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in replaced.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn tar_decoder(path: &str) -> anyhow::Result<Box<dyn Read>> {
    let lower = path.to_ascii_lowercase();
    let file = File::open(path)?;
    let input = BufReader::new(file);
    if lower.ends_with(".tar") {
        return Ok(Box::new(input));
    }
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || lower.ends_with(".gz") {
        return Ok(Box::new(flate2::read::GzDecoder::new(input)));
    }
    if lower.ends_with(".tar.bz2")
        || lower.ends_with(".tbz2")
        || lower.ends_with(".tbz")
        || lower.ends_with(".tar.bz")
        || lower.ends_with(".pol")
    {
        return Ok(Box::new(bzip2::read::BzDecoder::new(input)));
    }
    if lower.ends_with(".tar.xz") || lower.ends_with(".xz") {
        return Ok(Box::new(xz2::read::XzDecoder::new(input)));
    }
    if lower.ends_with(".tar.zst") || lower.ends_with(".zst") {
        return Ok(Box::new(zstd::stream::read::Decoder::new(input)?));
    }
    Err(anyhow::anyhow!("archive: {path} is not a tar archive"))
}

fn list_zip(path: &str) -> anyhow::Result<Vec<ArchiveEntry>> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut entries = Vec::new();

    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        let Some(name) = clean_entry_name(entry.name()) else {
            continue;
        };
        entries.push(ArchiveEntry {
            path: name,
            directory: entry.is_dir(),
            size: entry.size(),
        });
    }

    Ok(entries)
}

fn list_tar(path: &str) -> anyhow::Result<Vec<ArchiveEntry>> {
    let mut archive = tar::Archive::new(tar_decoder(path)?);
    let mut entries = Vec::new();

    for entry in archive.entries()? {
        let entry = entry?;
        let raw = entry.path()?.to_string_lossy().into_owned();
        let Some(name) = clean_entry_name(&raw) else {
            continue;
        };
        entries.push(ArchiveEntry {
            path: name,
            directory: entry.header().entry_type().is_dir(),
            size: entry.size(),
        });
    }

    Ok(entries)
}

fn list_7z(path: &str) -> anyhow::Result<Vec<ArchiveEntry>> {
    use sevenz_rust2::{ArchiveReader, Password};

    let reader = ArchiveReader::open(path, Password::empty())
        .map_err(|error| anyhow::anyhow!("7z open {path}: {error}"))?;
    let mut entries = Vec::new();

    for file in &reader.archive().files {
        let Some(name) = clean_entry_name(file.name()) else {
            continue;
        };
        entries.push(ArchiveEntry {
            path: name,
            directory: file.is_directory(),
            size: file.size(),
        });
    }

    Ok(entries)
}

/// Список содержимого архива без распаковки на диск. Для tar-форматов
/// поток tar читается последовательно, zip и 7z — по центральному каталогу.
pub fn list(path: &str) -> anyhow::Result<Vec<ArchiveEntry>> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".zip") || lower.ends_with(".jar") {
        return list_zip(path);
    }
    if lower.ends_with(".7z") {
        return list_7z(path);
    }
    if lower.ends_with(".tar")
        || lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".gz")
        || lower.ends_with(".tar.bz2")
        || lower.ends_with(".tbz2")
        || lower.ends_with(".tbz")
        || lower.ends_with(".tar.bz")
        || lower.ends_with(".pol")
        || lower.ends_with(".tar.xz")
        || lower.ends_with(".xz")
        || lower.ends_with(".tar.zst")
        || lower.ends_with(".zst")
    {
        return list_tar(path);
    }
    Err(anyhow::anyhow!(
        "archive: listing {path} is not supported (zip/tar/7z only)"
    ))
}

fn read_zip_entry(path: &str, target: &str) -> anyhow::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if clean_entry_name(entry.name()).as_deref() != Some(target) {
            continue;
        }
        let mut data = Vec::new();
        if !entry.is_dir() {
            entry.read_to_end(&mut data)?;
        }
        return Ok(data);
    }

    Err(anyhow::anyhow!("archive: entry not found in {path}: {target}"))
}

fn read_tar_entry(path: &str, target: &str) -> anyhow::Result<Vec<u8>> {
    let mut archive = tar::Archive::new(tar_decoder(path)?);

    for entry in archive.entries()? {
        let mut entry = entry?;
        let raw = entry.path()?.to_string_lossy().into_owned();
        if clean_entry_name(&raw).as_deref() != Some(target) {
            continue;
        }
        let mut data = Vec::new();
        if !entry.header().entry_type().is_dir() {
            entry.read_to_end(&mut data)?;
        }
        return Ok(data);
    }

    Err(anyhow::anyhow!("archive: entry not found in {path}: {target}"))
}

fn read_7z_entry(path: &str, target: &str) -> anyhow::Result<Vec<u8>> {
    use sevenz_rust2::{ArchiveReader, Password};

    let mut reader = ArchiveReader::open(path, Password::empty())
        .map_err(|error| anyhow::anyhow!("7z open {path}: {error}"))?;
    let name = reader
        .archive()
        .files
        .iter()
        .find(|file| clean_entry_name(file.name()).as_deref() == Some(target))
        .map(|file| file.name().to_string())
        .ok_or_else(|| anyhow::anyhow!("archive: entry not found in {path}: {target}"))?;

    reader
        .read_file(&name)
        .map_err(|error| anyhow::anyhow!("7z read {path}: {error}"))
}

/// Прочитать одну запись архива в память. Для tar-потока чтение идёт до
/// найденной записи: обычный превью-просмотр текста внутри архива не требует
/// полной распаковки.
pub fn read_entry(path: &str, entry: &str) -> anyhow::Result<Vec<u8>> {
    let target = clean_entry_name(entry)
        .ok_or_else(|| anyhow::anyhow!("archive: invalid entry name {entry}"))?;
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".zip") || lower.ends_with(".jar") {
        return read_zip_entry(path, &target);
    }
    if lower.ends_with(".7z") {
        return read_7z_entry(path, &target);
    }
    if lower.ends_with(".tar")
        || lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".gz")
        || lower.ends_with(".tar.bz2")
        || lower.ends_with(".tbz2")
        || lower.ends_with(".tbz")
        || lower.ends_with(".tar.bz")
        || lower.ends_with(".pol")
        || lower.ends_with(".tar.xz")
        || lower.ends_with(".xz")
        || lower.ends_with(".tar.zst")
        || lower.ends_with(".zst")
    {
        return read_tar_entry(path, &target);
    }
    Err(anyhow::anyhow!(
        "archive: reading {path} is not supported (zip/tar/7z only)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temporary_directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("protewine-archive-{name}-{}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path).unwrap();
        }
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn sample_tree(root: &Path) -> PathBuf {
        let dir = root.join("files");
        fs::create_dir_all(dir.join("windows/system32")).unwrap();
        fs::write(dir.join("changes.reg"), "REGEDIT4\n").unwrap();
        fs::write(dir.join("windows/system32/a.dll"), b"abc").unwrap();
        fs::create_dir_all(dir.join("users/default")).unwrap();
        fs::write(dir.join("users/default/save.dat"), b"saves").unwrap();
        dir
    }

    #[test]
    fn clean_entry_names_normalize_and_reject_parent() {
        assert_eq!(clean_entry_name("./windows//system32/a.dll").as_deref(), Some("windows/system32/a.dll"));
        assert_eq!(clean_entry_name("windows\\system32\\a.dll").as_deref(), Some("windows/system32/a.dll"));
        assert_eq!(clean_entry_name("dir/").as_deref(), Some("dir"));
        assert_eq!(clean_entry_name("../escape"), None);
        assert_eq!(clean_entry_name("a/../../b"), None);
        assert_eq!(clean_entry_name("./"), None);
    }

    #[test]
    fn list_and_read_tar_gz_entries() {
        let root = temporary_directory("tar");
        let files = sample_tree(&root);
        let archive_path = root.join("files.tar.gz");
        let mut on_progress = |_| {};
        pack(files.to_string_lossy().as_ref(), archive_path.to_string_lossy().as_ref(), &mut on_progress).unwrap();

        let entries = list(archive_path.to_string_lossy().as_ref()).unwrap();
        let paths: Vec<&str> = entries.iter().map(|entry| entry.path.as_str()).collect();
        assert!(paths.contains(&"changes.reg"), "paths={paths:?}");
        assert!(paths.contains(&"windows/system32/a.dll"), "paths={paths:?}");
        assert!(paths.contains(&"users/default/save.dat"), "paths={paths:?}");
        assert!(entries.iter().any(|entry| entry.path == "windows/system32" && entry.directory));
        let dll = entries.iter().find(|entry| entry.path == "windows/system32/a.dll").unwrap();
        assert!(!dll.directory);
        assert_eq!(dll.size, 3);

        let data = read_entry(archive_path.to_string_lossy().as_ref(), "windows/system32/a.dll").unwrap();
        assert_eq!(data, b"abc");
        assert!(read_entry(archive_path.to_string_lossy().as_ref(), "missing.txt").is_err());

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn list_and_read_zip_entries() {
        let root = temporary_directory("zip");
        let files = sample_tree(&root);
        let archive_path = root.join("files.zip");
        let mut on_progress = |_| {};
        pack(files.to_string_lossy().as_ref(), archive_path.to_string_lossy().as_ref(), &mut on_progress).unwrap();

        let entries = list(archive_path.to_string_lossy().as_ref()).unwrap();
        let paths: Vec<&str> = entries.iter().map(|entry| entry.path.as_str()).collect();
        assert!(paths.contains(&"changes.reg"), "paths={paths:?}");
        assert!(paths.contains(&"windows/system32/a.dll"), "paths={paths:?}");

        let data = read_entry(archive_path.to_string_lossy().as_ref(), "changes.reg").unwrap();
        assert_eq!(data, b"REGEDIT4\n");

        fs::remove_dir_all(&root).unwrap();
    }
}
