//! Снапшот prefix целиком в Rust: обход дерева, быстрый хеш содержимого,
//! построчное сравнение filelist/regedit и сборка слоя.
//!
//! Прежний путь стоил отдельного вызова моста на каждый файл (`walk` +
//! `md5File`) и внешнего `diff` для двух текстовых файлов. На десятках тысяч
//! файлов это десятки тысяч round-trip'ов, запуск процесса и квадратичный
//! `indexOf` в JS. Здесь обход, хеширование, сравнение и копирование идут
//! одним заданием на worker-потоке.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::diff;

/// Параметры создания списка файлов снапшота.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectOptions {
    /// Корень `drive_c` prefix.
    pub drive_c: String,
    /// Каталоги внутри `drive_c`, которые попадают в снапшот.
    pub folders: Vec<String>,
    /// Каталог внутри `drive_c`, который в снапшот не попадает (игры).
    pub exclude: Option<String>,
    /// Куда записать filelist.
    pub out_file: String,
}

/// Параметры сборки слоя из готовых снапшотов `before`/`after`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LayerOptions {
    pub drive_c: String,
    pub layer_dir: String,
    pub before_dir: String,
    pub after_dir: String,
    /// Каталог пользователя в снапшоте (`users/<имя>`).
    pub user_folder: String,
    /// Куда его переименовать в слое (`users/default`).
    pub user_folder_replace: String,
    /// Замены масок в `changes.reg` по порядку: (значение, маска).
    pub replacements: Vec<(String, String)>,
}

/// Итог сборки слоя.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerReport {
    /// Сколько файлов скопировано в слой.
    pub files: usize,
    /// Записан ли `changes.reg`.
    pub registry: bool,
    /// Сколько библиотек попало в `override-dll.reg`.
    pub overrides: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    File,
    Dir,
}

struct Entry {
    relative: String,
    absolute: PathBuf,
    kind: EntryKind,
    size: u64,
}

/// Расширения, для которых собирается `DllOverrides`.
const LIBRARY_EXTENSIONS: [&str; 3] = ["dll", "ocx", "exe"];

/// Разделы реестра, которые меняются от запуска к запуску и в слой не идут.
const SKIP_SECTIONS: [&str; 21] = [
    "[HKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows\\CurrentVersion\\MMDevices",
    "[HKEY_USERS\\S-1-5-21-0-0-0-1000\\Software\\Microsoft\\Windows\\CurrentVersion",
    "[HKEY_USERS\\S-1-5-21-0-0-0-1000\\Software\\Microsoft\\ActiveMovie\\devenum",
    "[HKEY_USERS\\S-1-5-21-0-0-0-1000\\Software\\Wine\\Drivers\\winepulse.drv\\devices",
    "[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\Class",
    "[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\DeviceClasses",
    "[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\Video",
    "[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Hardware Profiles\\Current\\System\\CurrentControlSet\\Control\\Class",
    "[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Hardware Profiles\\Current\\System\\CurrentControlSet\\Control\\DeviceClasses",
    "[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Hardware Profiles\\Current\\System\\CurrentControlSet\\Control\\Video",
    "[HKEY_LOCAL_MACHINE\\Hardware\\Description\\System\\CentralProcessor",
    "[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\Print",
    "[HKEY_USERS\\S-1-5-21-394961726-503532387-1000-1000\\Software\\Microsoft\\Windows NT\\CurrentVersion\\Devices",
    "[HKEY_USERS\\S-1-5-21-394961726-503532387-1000-1000\\Software\\Microsoft\\Windows NT\\CurrentVersion\\PrinterPorts",
    "[HKEY_USERS\\S-1-5-21-394961726-503532387-1000-1000\\Software\\Microsoft\\Windows NT\\CurrentVersion\\Windows",
    "[HKEY_USERS\\S-1-5-21-394961726-503532387-1000-1000\\Console",
    "[HKEY_LOCAL_MACHINE\\System\\ControlSet001\\Enum",
    "[HKEY_LOCAL_MACHINE\\System\\ControlSet002\\Enum",
    "[HKEY_LOCAL_MACHINE\\System\\ControlSet001\\Control\\DeviceClasses",
    "[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Enum",
    "[HKEY_USERS\\S-1-5-21-0-0-0-1000\\Console",
];

/// Создать filelist снапшота одним проходом.
///
/// Каталоги обходятся в порядке из `folders`, внутри каталога записи
/// сортируются по пути: тогда filelist `before` и `after` совпадает при
/// неизменном дереве и сравнивается построчно.
pub fn collect(options: &CollectOptions) -> anyhow::Result<()> {
    let root = Path::new(options.drive_c.trim_end_matches('/'));
    let mut entries: Vec<Entry> = Vec::new();

    // Каталог игр исключается по сегменту: префикс слэшем готовится один
    // раз, а не на каждую запись обхода.
    let exclusion: Option<(String, String)> = options
        .exclude
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(|value| (value.to_string(), format!("{value}/")));

    for folder in &options.folders {
        let base = root.join(folder.trim_start_matches('/'));
        if !base.is_dir() {
            continue;
        }

        let mut current: Vec<Entry> = Vec::new();
        for walk_entry in WalkDir::new(&base).into_iter() {
            let walk_entry = match walk_entry {
                Ok(entry) => entry,
                // Нечитаемая запись не обрывает обход: снапшоту нужно всё
                // остальное дерево.
                Err(_) => continue,
            };

            if walk_entry.depth() == 0 {
                continue;
            }

            // Симлинк в слой не копируется: цель может быть вне prefix.
            if walk_entry.file_type().is_symlink() {
                continue;
            }

            let relative = relative_path(walk_entry.path(), root);
            if is_excluded(&relative, exclusion.as_ref()) {
                continue;
            }

            current.push(Entry {
                relative,
                absolute: walk_entry.path().to_path_buf(),
                kind: if walk_entry.file_type().is_dir() { EntryKind::Dir } else { EntryKind::File },
                size: walk_entry.metadata().map(|metadata| metadata.len()).unwrap_or(0),
            });
        }

        current.sort_by(|left, right| left.relative.cmp(&right.relative));
        entries.extend(current);
    }

    let hashes: Vec<Option<String>> = parallel_map(&entries, |entry| match entry.kind {
        EntryKind::File => {
            let hash = crate::hash::fast_file(entry.absolute.to_string_lossy().as_ref())?;
            Ok(Some(format!("{hash:016x}")))
        }
        EntryKind::Dir => Ok(None),
    })?;

    let mut lines: Vec<String> = Vec::with_capacity(entries.len());
    for (entry, hash) in entries.iter().zip(hashes.iter()) {
        match entry.kind {
            EntryKind::File => {
                let hash = hash
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("snapshot: no hash for {}", entry.relative))?;
                lines.push(format!("{};file;{};{}", entry.relative, hash, entry.size));
            }
            EntryKind::Dir => lines.push(format!("{};dir;;", entry.relative)),
        }
    }

    crate::fs::save_file(&options.out_file, lines.join("\n").as_bytes())
}

/// Собрать слой: `changes.reg`, изменённые файлы и `override-dll.reg`.
pub fn build_layer(options: &LayerOptions) -> anyhow::Result<LayerReport> {
    let drive_c = Path::new(options.drive_c.trim_end_matches('/'));
    let layer = Path::new(options.layer_dir.trim_end_matches('/'));
    let before = Path::new(options.before_dir.trim_end_matches('/'));
    let after = Path::new(options.after_dir.trim_end_matches('/'));

    let registry = registry_changes(&before.join("regedit.reg"), &after.join("regedit.reg"), &options.replacements)?;
    if let Some(text) = &registry {
        crate::fs::save_file(&layer.join("changes.reg").to_string_lossy(), text.as_bytes())?;
    }

    let files = file_changes(&before.join("filelist"), &after.join("filelist"))?;
    let files_root = layer.join("files");

    let targets: Vec<(PathBuf, PathBuf)> = files
        .iter()
        .map(|path| {
            let relative = map_user_path(path, &options.user_folder, &options.user_folder_replace);
            (drive_c.join(path.trim_start_matches('/')), files_root.join(relative))
        })
        .collect();

    parallel_map(&targets, |(source, target)| copy_file(source, target))?;

    let mut overrides = 0usize;
    if !files.is_empty() {
        let libraries = collect_libraries(
            &files_root.join("windows/system32"),
            &files_root.join("windows/syswow64"),
        );
        overrides = libraries.len();
        if overrides > 0 {
            crate::fs::save_file(&layer.join("override-dll.reg").to_string_lossy(), override_registry(&libraries).as_bytes())?;
        }
    }

    Ok(LayerReport {
        files: files.len(),
        registry: registry.is_some(),
        overrides,
    })
}

fn relative_path(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn is_excluded(relative: &str, exclusion: Option<&(String, String)>) -> bool {
    match exclusion {
        Some((folder, prefix)) => relative == folder || relative.starts_with(prefix),
        None => false,
    }
}

/// Путь пользователя в слое: `users/<имя>/...` → `users/default/...`.
/// Сравнение идёт по сегменту, а не по префиксу строки: `users/neiron2`
/// не должен превращаться в `users/default2`.
fn map_user_path(path: &str, user_folder: &str, replacement: &str) -> String {
    let path = path.trim_start_matches('/');
    let user_folder = user_folder.trim_matches('/');
    let replacement = replacement.trim_matches('/');

    if path == user_folder {
        return replacement.to_string();
    }

    match path.strip_prefix(&format!("{user_folder}/")) {
        Some(rest) => format!("{replacement}/{rest}"),
        None => path.to_string(),
    }
}

fn copy_file(source: &Path, target: &Path) -> anyhow::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    // std::fs::copy переносит и права источника: wine-библиотекам нужны
    // executable-биты так же, как их оставлял `core.fs.cp`.
    fs::copy(source, target)?;
    Ok(())
}

/// Изменённые файлы: строки второго filelist, которых нет в первом.
///
/// Путь в filelist уникален, поэтому построчный diff здесь сводится к
/// разности множеств — O(n) вместо Myers и квадратичного `indexOf`:
/// любая строка «path;file;hash;size», отличающаяся от строки `before`,
/// означает новый или изменённый файл.
fn file_changes(before: &Path, after: &Path) -> anyhow::Result<Vec<String>> {
    if !crate::fs::exists(before.to_string_lossy().as_ref()) || !crate::fs::exists(after.to_string_lossy().as_ref()) {
        return Ok(Vec::new());
    }

    let before_text = crate::text::decode(&fs::read(before)?, Some("utf-8"));
    let after_text = crate::text::decode(&fs::read(after)?, Some("utf-8"));

    let known: HashSet<&str> = crate::text::split_lines(&before_text).into_iter().collect();
    let mut paths: Vec<String> = Vec::new();

    for line in crate::text::split_lines(&after_text) {
        if known.contains(line) {
            continue;
        }

        let mut parts = line.split(';');
        let path = parts.next().unwrap_or("");
        let kind = parts.next().unwrap_or("");

        if kind == "file" && !path.is_empty() {
            paths.push(path.to_string());
        }
    }

    Ok(paths)
}

/// Изменения реестра: вставленные строки второго экспорта, сгруппированные
/// по ближайшему разделу `[...]` выше строки.
fn registry_changes(before: &Path, after: &Path, replacements: &[(String, String)]) -> anyhow::Result<Option<String>> {
    if !crate::fs::exists(before.to_string_lossy().as_ref()) || !crate::fs::exists(after.to_string_lossy().as_ref()) {
        return Ok(None);
    }

    // Wine пишет экспорт в UTF-16LE, как и прежний `fileGetContentsByEncoding`.
    let before_text = crate::text::decode(&fs::read(before)?, Some("utf-16le"));
    let after_text = crate::text::decode(&fs::read(after)?, Some("utf-16le"));

    let before_lines = crate::text::split_lines(&before_text);
    let after_lines = crate::text::split_lines(&after_text);
    let changes = diff::line_changes(&before_lines, &after_lines);

    let sections: Vec<usize> = after_lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with('['))
        .map(|(index, _)| index)
        .collect();

    let mut grouped: Vec<(String, Vec<String>)> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();

    for index in changes.inserted {
        let line = after_lines[index];

        // Заголовки разделов не выводятся отдельными строками: раздел
        // задаёт группа, в которую попадут его значения.
        if line.starts_with('[') {
            continue;
        }

        // `findUpOfKey`: ближайший раздел выше строки.
        let count = sections.partition_point(|section| *section < index);
        if count == 0 {
            continue;
        }
        let section = after_lines[sections[count - 1]];

        if SKIP_SECTIONS.iter().any(|prefix| section.starts_with(prefix)) {
            continue;
        }

        match positions.get(section) {
            Some(position) => grouped[*position].1.push(line.to_string()),
            None => {
                positions.insert(section.to_string(), grouped.len());
                grouped.push((section.to_string(), vec![line.to_string()]));
            }
        }
    }

    if grouped.is_empty() {
        return Ok(None);
    }

    let mut text = String::from("Windows Registry Editor Version 5.00\n");
    for (section, lines) in &grouped {
        text.push_str(&format!("\n{section}\n{}\n", lines.join("\n")));
    }

    for (value, mask) in replacements {
        text = text.replace(value, mask);
    }

    Ok(Some(text))
}

/// Библиотеки в собранном слое: нижний регистр имени, дедупликация по имени.
/// Расширение считается как `path.extname`: точка в начале имени не даёт
/// расширения.
fn collect_libraries(system32: &Path, syswow64: &Path) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut libraries: Vec<String> = Vec::new();

    for directory in [system32, syswow64] {
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };

        let mut names: Vec<String> = Vec::new();
        for entry in entries.flatten() {
            if !entry.path().is_file() {
                continue;
            }
            names.push(entry.file_name().to_string_lossy().to_lowercase());
        }
        names.sort();

        for name in names {
            let extension = extension_of(&name);
            if !LIBRARY_EXTENSIONS.contains(&extension) || !seen.insert(name.clone()) {
                continue;
            }
            libraries.push(name);
        }
    }

    libraries
}

fn extension_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(index) if index > 0 => &name[index + 1..],
        _ => "",
    }
}

/// `override-dll.reg`: DLL переопределяются с `*`, exe/ocx — по имени.
fn override_registry(libraries: &[String]) -> String {
    let mut lines: Vec<String> = vec![
        "REGEDIT4\n".to_string(),
        "[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]".to_string(),
    ];

    for library in libraries {
        let name = if extension_of(library) == "dll" {
            format!("*{library}")
        } else {
            library.clone()
        };
        lines.push(format!("\"{name}\"=\"native\""));
    }

    lines.join("\n")
}

/// Выполнить работу по всем элементам на нескольких потоках с сохранением
/// порядка результатов. Ошибка любого элемента отклоняет задачу целиком;
/// уже запущенные куски успевают завершиться, но их результат не нужен —
/// каталог слоя при ошибке пересоздаётся на следующем запуске.
fn parallel_map<T, R, F>(items: &[T], apply: F) -> anyhow::Result<Vec<R>>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> anyhow::Result<R> + Sync,
{
    if items.is_empty() {
        return Ok(Vec::new());
    }

    let workers = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1)
        .min(8)
        .min(items.len());
    // Мелкие куски снижают борьбу за курсор, но не режут очередь на мелкие
    // файлы: хеширование и копирование идут пачками.
    let chunk = (items.len() / (workers * 8)).max(1);

    let (sender, receiver) = mpsc::channel::<(usize, anyhow::Result<R>)>();
    let cursor = AtomicUsize::new(0);
    let mut slots: Vec<Option<anyhow::Result<R>>> = (0..items.len()).map(|_| None).collect();

    std::thread::scope(|scope| {
        let items_ref = items;
        let apply_ref = &apply;
        let cursor_ref = &cursor;

        for _ in 0..workers {
            let sender = sender.clone();
            scope.spawn(move || {
                loop {
                    let start = cursor_ref.fetch_add(chunk, Ordering::Relaxed);
                    if start >= items_ref.len() {
                        break;
                    }
                    let end = (start + chunk).min(items_ref.len());
                    for index in start..end {
                        let result = apply_ref(&items_ref[index]);
                        if sender.send((index, result)).is_err() {
                            return;
                        }
                    }
                }
            });
        }

        drop(sender);

        while let Ok((index, result)) = receiver.recv() {
            slots[index] = Some(result);
        }
    });

    let mut results: Vec<R> = Vec::with_capacity(items.len());
    for slot in slots {
        let result = slot.ok_or_else(|| anyhow::anyhow!("snapshot: worker did not report a result"))?;
        results.push(result?);
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("protewine-snapshot-{name}-{}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path).unwrap();
        }
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    /// UTF-16LE без BOM — так wine пишет экспорт реестра; encoding_rs
    /// умеет UTF-16 только декодировать.
    fn utf16le(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect()
    }

    #[test]
    fn collect_writes_sorted_lines_and_skips_games_and_symlinks() {
        let root = temporary_directory("collect");
        let drive_c = root.join("drive_c");

        write(&drive_c.join("windows/system32/ab.dll"), "bbb");
        write(&drive_c.join("windows/system32/a.dll"), "aa");
        fs::create_dir_all(drive_c.join("windows/system32/sub")).unwrap();
        write(&drive_c.join("Programming/log.txt"), "kept");
        write(&drive_c.join("Games/game.exe"), "excluded");
        write(&drive_c.join("Games/sub/save.dat"), "excluded");
        std::os::unix::fs::symlink("/etc/hostname", drive_c.join("windows/system32/link.dll")).unwrap();

        let out_file = root.join("snapshot/before/filelist");
        let options = CollectOptions {
            drive_c: drive_c.to_string_lossy().into_owned(),
            folders: vec![
                "windows".to_string(),
                "Programming".to_string(),
                "Games".to_string(),
                "missing".to_string(),
            ],
            exclude: Some("Games".to_string()),
            out_file: out_file.to_string_lossy().into_owned(),
        };

        collect(&options).unwrap();

        let lines: Vec<String> = read(&out_file).split('\n').map(str::to_string).collect();
        assert_eq!(lines.len(), 5, "lines={lines:?}");
        assert_eq!(lines[0], "windows/system32;dir;;");
        assert!(lines[1].starts_with("windows/system32/a.dll;file;"));
        assert!(lines[1].ends_with(";2"));
        assert!(lines[2].starts_with("windows/system32/ab.dll;file;"));
        assert!(lines[2].ends_with(";3"));
        assert_eq!(lines[3], "windows/system32/sub;dir;;");
        assert!(lines[4].starts_with("Programming/log.txt;file;"));
        assert!(lines[4].ends_with(";4"));
        assert!(!lines.iter().any(|line| line.contains("Games") || line.contains("link.dll")));
        // Хеш считается по содержимому: разное содержимое — разный хеш.
        let hash_a = lines[1].split(';').nth(2).unwrap();
        let hash_ab = lines[2].split(';').nth(2).unwrap();
        assert_ne!(hash_a, hash_ab);
        assert_eq!(hash_a.len(), 16);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn file_changes_are_a_set_difference() {
        let root = temporary_directory("file-changes");
        let before = root.join("before/filelist");
        let after = root.join("after/filelist");

        write(&before, "a.txt;file;1111;1\nb.txt;file;2222;2\nc.dll;dir;;");
        write(&after, "a.txt;file;1111;1\nb.txt;file;3333;2\nc.dll;dir;;\nd.dll;file;4444;4");

        let changes = file_changes(&before, &after).unwrap();
        assert_eq!(changes, vec!["b.txt".to_string(), "d.dll".to_string()]);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn registry_changes_group_by_section_and_skip_noise() {
        let root = temporary_directory("registry");
        let before = root.join("before/regedit.reg");
        let after = root.join("after/regedit.reg");

        let before_text = "Windows Registry Editor Version 5.00\n\n\
[HKEY_CURRENT_USER\\Software\\Game]\n\"value\"=\"1\"\n\n\
[HKEY_CURRENT_USER\\Software\\Other]\n\"keep\"=\"a\"\n\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Enum\\PCI]\n\"noise\"=\"old\"\n";
        let after_text = "Windows Registry Editor Version 5.00\n\n\
[HKEY_CURRENT_USER\\Software\\Game]\n\"value\"=\"1\"\n\"value2\"=\"2\"\n\n\
[HKEY_CURRENT_USER\\Software\\NewKey]\n\"fresh\"=\"yes\"\n\n\
[HKEY_CURRENT_USER\\Software\\Other]\n\"keep\"=\"a\"\n\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Enum\\PCI]\n\"noise\"=\"new\"\n";

        fs::create_dir_all(before.parent().unwrap()).unwrap();
        fs::create_dir_all(after.parent().unwrap()).unwrap();
        fs::write(&before, utf16le(before_text)).unwrap();
        fs::write(&after, utf16le(after_text)).unwrap();

        let replacements = vec![("Software\\Game".to_string(), "Software\\{GAME}".to_string())];
        let text = registry_changes(&before, &after, &replacements).unwrap().unwrap();

        assert!(text.starts_with("Windows Registry Editor Version 5.00\n"));
        assert!(text.contains("[HKEY_CURRENT_USER\\Software\\{GAME}]"), "text={text}");
        assert!(text.contains("\"value2\"=\"2\""), "text={text}");
        assert!(text.contains("[HKEY_CURRENT_USER\\Software\\NewKey]"), "text={text}");
        assert!(text.contains("\"fresh\"=\"yes\""), "text={text}");
        assert!(!text.contains("noise"), "text={text}");
        assert!(!text.contains("\"value\"=\"1\""), "unchanged value must not be re-emitted: {text}");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn build_layer_copies_files_and_writes_overrides() {
        let root = temporary_directory("layer");
        let drive_c = root.join("drive_c");
        let before = root.join("snapshot/before");
        let after = root.join("snapshot/after");
        let layer = root.join("snapshot/layer");

        write(&drive_c.join("windows/system32/new.dll"), "dll");
        write(&drive_c.join("users/neiron/save.dat"), "save");
        write(&drive_c.join("users/neiron2/save.dat"), "other-user");

        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(drive_c.join("windows/system32/new.dll"), std::fs::Permissions::from_mode(0o755)).unwrap();

        write(&before.join("filelist"), "windows/system32/old.dll;file;1111;3\nusers/neiron/save.dat;file;2222;4\nusers/neiron2/save.dat;file;3333;5");
        write(&after.join("filelist"), "windows/system32/old.dll;file;1111;3\nwindows/system32/new.dll;file;aaaa;3\nusers/neiron/save.dat;file;bbbb;4\nusers/neiron2/save.dat;file;3333;5");

        let options = LayerOptions {
            drive_c: drive_c.to_string_lossy().into_owned(),
            layer_dir: layer.to_string_lossy().into_owned(),
            before_dir: before.to_string_lossy().into_owned(),
            after_dir: after.to_string_lossy().into_owned(),
            user_folder: "users/neiron".to_string(),
            user_folder_replace: "users/default".to_string(),
            replacements: Vec::new(),
        };

        let report = build_layer(&options).unwrap();
        assert_eq!(report.files, 2);
        assert_eq!(report.overrides, 1);
        assert!(!report.registry);

        assert_eq!(read(&layer.join("files/windows/system32/new.dll")), "dll");
        // `std::fs::copy` переносит права источника: для DLL нужен executable-бит.
        let mode = std::fs::metadata(layer.join("files/windows/system32/new.dll")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        assert_eq!(read(&layer.join("files/users/default/save.dat")), "save");
        // Похожий по префиксу пользователь не переименовывается.
        assert!(!layer.join("files/users/default2/save.dat").exists());
        assert!(!layer.join("files/users/neiron2/save.dat").exists());

        let overrides = read(&layer.join("override-dll.reg"));
        assert_eq!(
            overrides,
            "REGEDIT4\n\n[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]\n\"*new.dll\"=\"native\"",
        );
        assert!(!layer.join("changes.reg").exists());

        fs::remove_dir_all(&root).unwrap();
    }
}
