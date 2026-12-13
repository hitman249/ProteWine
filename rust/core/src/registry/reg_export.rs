//! Экспорт реестра Wine в стандартный `.reg` (`regedit /E`) без запуска Wine.
//!
//! Порт `export_registry_key`/`export_registry_data`/`export_data` из
//! `programs/regedit/regproc.c` Valve/Wine: формат `Windows Registry Editor
//! Version 5.00` (UTF-16LE с BOM) или `REGEDIT4` (ANSI), заголовки разделов,
//! `@=` для значения по умолчанию, `dword:%08x`, `hex:`/`hex(xx):`, обёртка
//! hex-строк по `MAX_HEX_CHARS = 77` и `\r\n`-переводы строк.
//!
//! Источник данных — сохранённые ветви prefix (`system.reg`, `user.reg`,
//! `userdef.reg`), а не живой wineserver. Поэтому экспорт не поднимает Wine и
//! не ждёт его процессов, но волатильные ключи, которых нет в файлах
//! (`HKEY_LOCAL_MACHINE\Hardware`, `HKEY_DYN_DATA`), в вывод не попадают.
//! Для снапшота это полезно: такие ключи меняются от запуска к запуску и
//! только засоряют дифф.
//!
//! Симлинки (`#link`) разворачиваются как `open_key` в wineserver: раздел
//! `CurrentControlSet` экспортируется с содержимым `ControlSet001` под своим
//! путём — так же, как `regedit /E` для живого реестра.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::hive::{
    self, Branch, Key, REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ, Value,
};
use super::{Hive, branch_sid, decode_registry_text};
use crate::registry::regfile::{Root, parse_reg_path};

/// Глубина разрешения цепочки симлинков: защита от цикла.
const MAX_SYMLINK_DEPTH: usize = 32;

/// Длина строки, после которой `export_hex_data` переносит продолжение.
const MAX_HEX_CHARS: usize = 77;

const HEX_DIGITS: [u8; 16] = *b"0123456789abcdef";

const CLASS_NAMES: [(Hive, &str); 2] = [
    (Hive::Machine, "HKEY_LOCAL_MACHINE"),
    (Hive::User, "HKEY_USERS"),
];

/// Корни, которые показывает редактор реестра.
const EDITOR_ROOTS: [&str; 5] = [
    "HKEY_LOCAL_MACHINE",
    "HKEY_CURRENT_USER",
    "HKEY_CLASSES_ROOT",
    "HKEY_CURRENT_CONFIG",
    "HKEY_USERS",
];

/// Параметры экспорта. `key` пустой/отсутствует — весь реестр, как
/// `regedit /E file` (HKLM + HKU). `format` — `5.00` (по умолчанию) или
/// `REGEDIT4`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportOptions {
    /// Корень WINEPREFIX, где лежат `system.reg`/`user.reg`/`userdef.reg`.
    pub prefix_dir: String,
    /// Куда записать `.reg`.
    pub file: String,
    /// Корневой ключ: `HKEY_LOCAL_MACHINE\Software\...`, `HKEY_CURRENT_USER`,
    /// `HKEY_USERS\.Default` и т.д. Пусто — HKLM + HKU.
    pub key: Option<String>,
    /// `5.00`/`5`/`Windows Registry Editor Version 5.00` или `REGEDIT4`/`4`.
    pub format: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    /// `false` — файл не создан: корень не найден или ветвь недоступна.
    pub exported: bool,
    pub file: String,
    pub format: String,
    pub encoding: String,
    /// Писавшиеся корни в порядке вывода.
    pub roots: Vec<String>,
    pub keys: usize,
    pub values: usize,
    pub bytes: u64,
    /// PID wineserver, если он живёт: файлы могли отставать от памяти сервера.
    pub wineserver_pid: Option<u32>,
    pub problems: Vec<String>,
}

/// Параметры чтения одного ключа для редактора реестра. Пустой `key` —
/// список корней HKLM/HKCU/HKCR/HKCC/HKU.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QueryOptions {
    pub prefix_dir: String,
    pub key: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryValue {
    /// Имя значения; пустое — значение по умолчанию (`@`).
    pub name: String,
    /// `REG_SZ`, `REG_EXPAND_SZ`, `REG_DWORD`, `REG_BINARY`, ...
    pub type_name: String,
    /// Текст для строки и hex для бинарных данных (обрезается для UI).
    pub display: String,
    /// Начальное значение для редактора; `None` — тип не редактируется.
    pub edit_value: Option<String>,
    pub editable: bool,
    pub size: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryReport {
    pub found: bool,
    /// Текущий путь в том виде, как его передал редактор.
    pub key: String,
    /// Корни, когда `key` пустой.
    pub roots: Vec<String>,
    /// Конечный ключ — симлинк: удаление такого ключа затронуло бы цель.
    pub symlink: bool,
    /// Подключи текущего ключа.
    pub subkeys: Vec<String>,
    pub values: Vec<QueryValue>,
    pub wineserver_pid: Option<u32>,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Version5,
    Version4,
}

impl ExportFormat {
    fn from_label(label: Option<&str>) -> Result<Self> {
        match label.map(str::trim) {
            None | Some("") => Ok(ExportFormat::Version5),
            Some(value) if value.eq_ignore_ascii_case("5") => Ok(ExportFormat::Version5),
            Some(value) if value.eq_ignore_ascii_case("5.00") => Ok(ExportFormat::Version5),
            Some(value) if value.eq_ignore_ascii_case("Windows Registry Editor Version 5.00") => {
                Ok(ExportFormat::Version5)
            }
            Some(value) if value.eq_ignore_ascii_case("4") => Ok(ExportFormat::Version4),
            Some(value) if value.eq_ignore_ascii_case("REGEDIT4") => Ok(ExportFormat::Version4),
            Some(value) => bail!("registry.export: unknown format {value:?}"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            ExportFormat::Version5 => "Windows Registry Editor Version 5.00",
            ExportFormat::Version4 => "REGEDIT4",
        }
    }

    fn unicode(self) -> bool {
        self == ExportFormat::Version5
    }

    fn encoding(self) -> &'static str {
        match self {
            ExportFormat::Version5 => "utf-16le",
            ExportFormat::Version4 => "ansi",
        }
    }
}

/// Загруженные ветви prefix. Отсутствующий файл не отменяет экспорт другой
/// ветви, но попадает в отчёт.
struct Branches {
    machine: Option<Branch>,
    user: Option<Branch>,
    userdef: Option<Branch>,
    sid: Option<String>,
    problems: Vec<String>,
}

impl Branches {
    fn load(prefix: &Path) -> Result<Self> {
        Self::load_hives(prefix, &Hive::all())
    }

    /// Разобрать только нужные ветви. Редактор читает HKLM из `system.reg`,
    /// HKCU/пользователя — из `user.reg`; парсить все 3 файла на каждый шаг
    /// навигации незачем.
    fn load_hives(prefix: &Path, hives: &[Hive]) -> Result<Self> {
        let mut branches = Branches {
            machine: None,
            user: None,
            userdef: None,
            sid: None,
            problems: Vec::new(),
        };

        for hive in hives {
            let path = prefix.join(hive.file_name());
            let raw = match fs::read(&path) {
                Ok(raw) => raw,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    branches
                        .problems
                        .push(format!("{}: file is missing", path.display()));
                    continue;
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("read {}", path.display()));
                }
            };
            let text = decode_registry_text(&raw);
            let branch = match hive::parse(&text) {
                Ok(branch) => branch,
                Err(error) => {
                    // Сбой одной ветви не отменяет экспорт другой: выбранный
                    // ключ из целой ветви всё равно должен получиться.
                    branches.problems.push(format!(
                        "{}:{}: {}",
                        path.display(),
                        error.line,
                        error.message
                    ));
                    continue;
                }
            };
            if *hive == Hive::User {
                branches.sid = branch_sid(&branch);
            }
            match hive {
                Hive::Machine => branches.machine = Some(branch),
                Hive::User => branches.user = Some(branch),
                Hive::UserDef => branches.userdef = Some(branch),
            }
        }

        Ok(branches)
    }

    fn root(&self, hive: Hive) -> Option<&Key> {
        match hive {
            Hive::Machine => self.machine.as_ref().map(|branch| &branch.root),
            Hive::User => self.user.as_ref().map(|branch| &branch.root),
            Hive::UserDef => self.userdef.as_ref().map(|branch| &branch.root),
        }
    }

    fn branch(&self, hive: Hive) -> Option<&Branch> {
        match hive {
            Hive::Machine => self.machine.as_ref(),
            Hive::User => self.user.as_ref(),
            Hive::UserDef => self.userdef.as_ref(),
        }
    }

    /// Абсолютный путь цели `SymbolicLinkValue`:
    /// `\Registry\Machine\...`, `\Registry\User\<SID>\...`,
    /// `\Registry\User\.Default\...`.
    fn absolute(&self, target: &str) -> Option<(Hive, Vec<String>)> {
        let segments: Vec<&str> = target
            .trim_start_matches('\\')
            .split('\\')
            .filter(|segment| !segment.is_empty())
            .collect();

        if segments.len() < 2 || !hive::ci_eq(segments[0], "Registry") {
            return None;
        }

        match segments[1].to_lowercase().as_str() {
            "machine" => Some((Hive::Machine, owned(&segments[2..]))),
            "user" => {
                if segments.len() < 3 {
                    return None;
                }
                if hive::ci_eq(segments[2], ".default") {
                    return Some((Hive::UserDef, owned(&segments[3..])));
                }
                if self
                    .sid
                    .as_deref()
                    .is_some_and(|sid| hive::ci_eq(sid, segments[2]))
                {
                    return Some((Hive::User, owned(&segments[3..])));
                }
                None
            }
            _ => None,
        }
    }

    /// Разрешить путь, разворачивая симлинки на любом уровне. Возвращает
    /// ветвь и фактический путь уже без симлинков.
    fn resolve(&self, hive: Hive, path: &[String], depth: usize) -> Option<(Hive, Vec<String>)> {
        self.resolve_at(hive, path, depth)
            .map(|(hive, path, _)| (hive, path))
    }

    /// То же разрешение, но с признаком «конечный ключ — симлинк».
    fn resolve_at(
        &self,
        hive: Hive,
        path: &[String],
        depth: usize,
    ) -> Option<(Hive, Vec<String>, bool)> {
        if depth > MAX_SYMLINK_DEPTH {
            return None;
        }

        let mut key = self.root(hive)?;
        let mut resolved: Vec<String> = Vec::with_capacity(path.len());

        for (index, segment) in path.iter().enumerate() {
            let position = key.find_subkey(segment)?;
            let child = &key.subkeys[position];
            if child.symlink {
                let target = child.symlink_target()?;
                let (target_hive, target_path) = self.absolute(&target)?;
                let final_segment = index == path.len() - 1;
                let mut full = target_path;
                full.extend_from_slice(&path[index + 1..]);
                let (hive, path, linked) = self.resolve_at(target_hive, &full, depth + 1)?;
                return Some((hive, path, linked || final_segment));
            }
            resolved.push(segment.clone());
            key = child;
        }

        Some((hive, resolved, false))
    }

    /// Есть ли симлинк на пути до ключа. Если да, цель может лежать в
    /// другой ветви, поэтому selective-load надо расширить до всех файлов.
    fn path_has_symlink(&self, hive: Hive, path: &[String]) -> bool {
        let Some(mut key) = self.root(hive) else {
            return false;
        };

        for segment in path {
            let Some(position) = key.find_subkey(segment) else {
                return false;
            };
            let child = &key.subkeys[position];
            if child.symlink {
                return true;
            }
            key = child;
        }

        false
    }

    fn key_at(&self, hive: Hive, path: &[String]) -> Option<&Key> {
        let mut key = self.root(hive)?;
        for segment in path {
            key = &key.subkeys[key.find_subkey(segment)?];
        }
        Some(key)
    }
}

fn owned(segments: &[&str]) -> Vec<String> {
    segments.iter().map(|segment| segment.to_string()).collect()
}

/// Писатель `.reg`: UTF-16LE с BOM для формата 5.00, ANSI (CP1252) для
/// `REGEDIT4`. Потоковый, без сборки всего файла в памяти.
struct Output {
    file: BufWriter<fs::File>,
    unicode: bool,
    bytes: u64,
    keys: usize,
    values: usize,
}

impl Output {
    fn new(file: fs::File, format: ExportFormat) -> Self {
        Self {
            file: BufWriter::with_capacity(256 * 1024, file),
            unicode: format.unicode(),
            bytes: 0,
            keys: 0,
            values: 0,
        }
    }

    fn text(&mut self, text: &str) -> Result<()> {
        if self.unicode {
            let mut buffer: Vec<u8> = Vec::with_capacity(text.len() * 2);
            for unit in text.encode_utf16() {
                buffer.extend_from_slice(&unit.to_le_bytes());
            }
            self.bytes += buffer.len() as u64;
            self.file.write_all(&buffer)?;
        } else {
            // CP1252 как `WideCharToMultiByte(CP_ACP, 0, ...)` у Wine:
            // непечатный в кодовой странице символ заменяется на `?`, а не
            // на HTML numeric character reference (так делает encoding_rs).
            let mut buffer: Vec<u8> = Vec::with_capacity(text.len());
            for character in text.chars() {
                buffer.push(cp1252_byte(character));
            }
            self.bytes += buffer.len() as u64;
            self.file.write_all(&buffer)?;
        }
        Ok(())
    }

    fn header(&mut self, format: ExportFormat) -> Result<()> {
        if format.unicode() {
            // regedit пишет BOM отдельно от заголовка.
            self.bytes += 2;
            self.file.write_all(&[0xff, 0xfe])?;
        }
        self.text(&format!("{}\r\n", format.label()))
    }

    fn key_header(&mut self, display: &str) -> Result<()> {
        self.keys += 1;
        self.text(&format!("\r\n[{display}]\r\n"))
    }

    fn value(&mut self, value: &Value) -> Result<()> {
        self.values += 1;
        let prefix = if value.name.is_empty() {
            "@=".to_string()
        } else {
            format!("\"{}\"=", escape(&value.name))
        };
        let prefix_len = units(&prefix);

        match value.ty {
            REG_SZ => {
                self.text(&prefix)?;
                let text = string_units(&value.data);
                self.text(&format!("\"{}\"", escape(&text)))?;
                self.text("\r\n")
            }
            REG_DWORD if value.data.len() == 4 => {
                let raw: [u8; 4] = [value.data[0], value.data[1], value.data[2], value.data[3]];
                self.text(&prefix)?;
                self.text(&format!("dword:{:08x}\r\n", u32::from_le_bytes(raw)))
            }
            _ => {
                // В `REGEDIT4` Wine конвертирует WCHAR-данные REG_EXPAND_SZ и
                // REG_MULTI_SZ в ANSI до вывода hex (`GetMultiByteStringN`).
                // В формате 5.00 данные не копируются.
                let converted: Option<Vec<u8>> = (!self.unicode
                    && matches!(value.ty, REG_EXPAND_SZ | REG_MULTI_SZ))
                .then(|| ansi_utf16(&value.data));
                let data: &[u8] = converted.as_deref().unwrap_or(&value.data);
                self.hex_data(&prefix, prefix_len, value.ty, data)
            }
        }
    }

    /// `export_hex_data`: тег, байты через запятую и перенос строки после
    /// `MAX_HEX_CHARS`. `line_len` считается в WCHAR, как `swprintf`.
    fn hex_data(&mut self, prefix: &str, prefix_len: usize, ty: u32, data: &[u8]) -> Result<()> {
        let tag = if ty == REG_BINARY {
            "hex:".to_string()
        } else {
            format!("hex({ty:x}):")
        };
        let mut line_len = prefix_len + units(&tag);
        self.text(prefix)?;
        self.text(&tag)?;

        if data.is_empty() {
            return self.text("\r\n");
        }

        let mut chunk: String = String::with_capacity(MAX_HEX_CHARS);
        for (index, byte) in data.iter().copied().enumerate() {
            chunk.push(HEX_DIGITS[(byte >> 4) as usize] as char);
            chunk.push(HEX_DIGITS[(byte & 0x0f) as usize] as char);

            if index + 1 == data.len() {
                break;
            }
            chunk.push(',');
            line_len += 3;
            if line_len >= MAX_HEX_CHARS {
                self.text(&chunk)?;
                self.text("\\\r\n  ")?;
                line_len = 2;
                chunk.clear();
            }
        }

        self.text(&chunk)?;
        self.text("\r\n")
    }

    fn finish(mut self) -> Result<(usize, usize, u64)> {
        self.file.flush()?;
        Ok((self.keys, self.values, self.bytes))
    }
}

/// Число WCHAR в строке (суррогатная пара — два элемента), как у `swprintf`.
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Байт CP1252 для символа. Не-западные символы, которых нет в кодовой
/// странице, Wine кодирует как `?` (default best-fit без WC_NO_BEST_FIT_CHARS).
fn cp1252_byte(character: char) -> u8 {
    let code = character as u32;

    if code <= 0x7f {
        return code as u8;
    }
    if (0xa0..=0xff).contains(&code) {
        return code as u8;
    }

    match character {
        '€' => 0x80,
        '‚' => 0x82,
        'ƒ' => 0x83,
        '„' => 0x84,
        '…' => 0x85,
        '†' => 0x86,
        '‡' => 0x87,
        'ˆ' => 0x88,
        '‰' => 0x89,
        'Š' => 0x8a,
        '‹' => 0x8b,
        'Œ' => 0x8c,
        'Ž' => 0x8e,
        '‘' => 0x91,
        '’' => 0x92,
        '“' => 0x93,
        '”' => 0x94,
        '•' => 0x95,
        '–' => 0x96,
        '—' => 0x97,
        '˜' => 0x98,
        '™' => 0x99,
        'š' => 0x9a,
        '›' => 0x9b,
        'œ' => 0x9c,
        'ž' => 0x9e,
        'Ÿ' => 0x9f,
        _ => b'?',
    }
}

/// `GetMultiByteStringN(data, size / sizeof(WCHAR))` для строковых типов в
/// ANSI-экспорте: каждая UTF-16 единица превращается в байт CP1252, включая
/// завершающий NUL. Нечётный хвостовой байт отбрасывается.
fn ansi_utf16(data: &[u8]) -> Vec<u8> {
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();

    // Суррогатная пара — один символ, как у WideCharToMultiByte.
    char::decode_utf16(units)
        .map(|character| cp1252_byte(character.unwrap_or('\u{fffd}')))
        .collect()
}

/// `REGPROC_escape_string`: только `\r`, `\n`, `\\` и `"`; на первом NUL
/// строка обрывается — терминатор строковых данных не выводится.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '\0' {
            break;
        }
        match character {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

/// `export_string_data`: `len = size / sizeof(WCHAR) - 1`; берутся первые
/// `len` WCHAR, NUL внутри обрывает строку.
fn string_units(data: &[u8]) -> String {
    if data.len() < 2 {
        return String::new();
    }

    let count = data.len() / 2 - 1;
    let units: Vec<u16> = data
        .chunks_exact(2)
        .take(count)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Вывести один ключ и его поддерево. `display` — путь для заголовка
/// `[...]`; `path` — фактический путь в ветви, симлинки разрешаются.
fn export_node(
    branches: &Branches,
    hive: Hive,
    path: &[String],
    display: &str,
    out: &mut Output,
) -> Result<()> {
    // regedit молча пропускает подключ, который не открылся; так же пропускаем
    // симлинк на волатильную ветвь, которой нет в файлах (`NetworkCards`).
    let Some((hive, resolved)) = branches.resolve(hive, path, 0) else {
        return Ok(());
    };
    let Some(key) = branches.key_at(hive, &resolved) else {
        return Ok(());
    };

    out.key_header(display)?;
    for value in &key.values {
        out.value(value)?;
    }

    let mut children: Vec<String> = Vec::with_capacity(key.subkeys.len());
    for subkey in &key.subkeys {
        children.push(subkey.name.clone());
    }

    for name in children {
        let mut child_path = resolved.clone();
        child_path.push(name.clone());
        let child_display = format!("{display}\\{name}");
        export_node(branches, hive, &child_path, &child_display, out)?;
    }

    Ok(())
}

/// `HKEY_USERS`: синтетический корень над `.Default` (`userdef.reg`) и
/// текущим SID (`user.reg`) в регистронезависимом порядке.
fn users_children(branches: &Branches) -> Vec<(String, Hive)> {
    let mut children: Vec<(String, Hive)> = Vec::new();
    for hive in [Hive::UserDef, Hive::User] {
        let Some(branch) = branches.branch(hive) else {
            continue;
        };
        children.push((branch.root.name.clone(), hive));
    }
    children.sort_by(|left, right| hive::ci_cmp(&left.0, &right.0));
    children
}

fn export_users_root(branches: &Branches, display: &str, out: &mut Output) -> Result<()> {
    out.key_header(display)?;

    for (name, hive) in users_children(branches) {
        let child_display = format!("{display}\\{name}");
        export_node(branches, hive, &[], &child_display, out)?;
    }

    Ok(())
}

enum Scope {
    All,
    Key {
        hive: Hive,
        path: Vec<String>,
        display: String,
    },
    Users {
        display: String,
    },
}

fn scope_of(branches: &Branches, key: Option<&str>, problems: &mut Vec<String>) -> Option<Scope> {
    let Some(key) = key.map(str::trim).filter(|value| !value.is_empty()) else {
        return Some(Scope::All);
    };
    let Some((root, path)) = parse_reg_path(key) else {
        problems.push(format!("invalid registry root in {key:?}"));
        return None;
    };

    match root {
        Root::Machine => Some(Scope::Key {
            hive: Hive::Machine,
            path,
            display: key.to_string(),
        }),
        Root::CurrentUser => Some(Scope::Key {
            hive: Hive::User,
            path,
            display: key.to_string(),
        }),
        Root::ClassesRoot => {
            let mut full: Vec<String> = vec!["Software".to_string(), "Classes".to_string()];
            full.extend(path);
            Some(Scope::Key {
                hive: Hive::Machine,
                path: full,
                display: key.to_string(),
            })
        }
        Root::CurrentConfig => {
            let mut full: Vec<String> = vec![
                "System".to_string(),
                "CurrentControlSet".to_string(),
                "Hardware Profiles".to_string(),
                "Current".to_string(),
            ];
            full.extend(path);
            Some(Scope::Key {
                hive: Hive::Machine,
                path: full,
                display: key.to_string(),
            })
        }
        Root::Users => {
            if path.is_empty() {
                return Some(Scope::Users {
                    display: key.to_string(),
                });
            }

            let mut rest = path;
            let head = rest.remove(0);
            if hive::ci_eq(&head, ".default") {
                return Some(Scope::Key {
                    hive: Hive::UserDef,
                    path: rest,
                    display: key.to_string(),
                });
            }
            if branches
                .sid
                .as_deref()
                .is_some_and(|sid| hive::ci_eq(sid, &head))
            {
                return Some(Scope::Key {
                    hive: Hive::User,
                    path: rest,
                    display: key.to_string(),
                });
            }
            problems.push(format!(
                "unknown user hive {head}: only .Default and the current user SID are stored"
            ));
            None
        }
        Root::DynData => {
            problems.push(
                "HKEY_DYN_DATA is volatile and cannot be exported from stored registry files"
                    .to_string(),
            );
            None
        }
    }
}

fn hive_available(branches: &Branches, hive: Hive) -> bool {
    branches.root(hive).is_some()
}

/// Экспорт реестра prefix в `.reg`.
pub fn export(options: &ExportOptions) -> Result<ExportReport> {
    let prefix_text = options.prefix_dir.trim_end_matches('/');
    if prefix_text.is_empty() {
        bail!("registry.export: prefixDir is empty");
    }
    let file = options.file.trim();
    if file.is_empty() {
        bail!("registry.export: file is empty");
    }

    let format = ExportFormat::from_label(options.format.as_deref())?;
    let prefix = PathBuf::from(prefix_text);
    let branches = Branches::load(&prefix)?;
    let mut problems: Vec<String> = branches.problems.clone();
    let wineserver_pid = super::wineserver_pid_of(&prefix);

    let mut write_roots: Vec<&str> = Vec::new();
    let mut exported = true;

    let scope = scope_of(&branches, options.key.as_deref(), &mut problems);
    let Some(scope) = scope else {
        return Ok(ExportReport {
            exported: false,
            file: file.to_string(),
            format: format.label().to_string(),
            encoding: format.encoding().to_string(),
            roots: Vec::new(),
            keys: 0,
            values: 0,
            bytes: 0,
            wineserver_pid,
            problems,
        });
    };

    match &scope {
        Scope::All => {
            for (hive, name) in CLASS_NAMES {
                if !hive_available(&branches, hive) {
                    problems.push(format!("{name}: associated registry file is missing"));
                    exported = false;
                    continue;
                }
                write_roots.push(name);
            }
        }
        Scope::Key {
            hive,
            path,
            display,
        } => {
            if !hive_available(&branches, *hive) {
                problems.push(format!("{:?}: associated registry file is missing", hive));
                exported = false;
            } else if branches.resolve(*hive, path, 0).is_none() {
                // `export_key` в regedit возвращает FALSE и файл не создаёт,
                // если корневой ключ не открылся.
                problems.push(format!("cannot open key {display}"));
                exported = false;
            }
            if exported {
                write_roots.push(display.as_str());
            }
        }
        Scope::Users { display } => {
            if !hive_available(&branches, Hive::UserDef) && !hive_available(&branches, Hive::User) {
                problems.push("HKEY_USERS: both user registry files are missing".to_string());
                exported = false;
            }
            if exported {
                write_roots.push(display.as_str());
            }
        }
    }

    if !exported {
        return Ok(ExportReport {
            exported: false,
            file: file.to_string(),
            format: format.label().to_string(),
            encoding: format.encoding().to_string(),
            roots: Vec::new(),
            keys: 0,
            values: 0,
            bytes: 0,
            wineserver_pid,
            problems,
        });
    }

    let path = Path::new(file);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
    }
    let temp = format!("{}.tmp", path.display());
    let created = fs::File::create(&temp).with_context(|| format!("create {}", temp.as_str()))?;
    let mut out = Output::new(created, format);

    let result = (|| -> Result<()> {
        out.header(format)?;

        match &scope {
            Scope::All => {
                for (hive, name) in CLASS_NAMES {
                    if hive == Hive::Machine {
                        export_node(&branches, Hive::Machine, &[], name, &mut out)?;
                    } else {
                        export_users_root(&branches, name, &mut out)?;
                    }
                }
            }
            Scope::Key {
                hive,
                path,
                display,
            } => {
                export_node(&branches, *hive, path, display, &mut out)?;
            }
            Scope::Users { display } => {
                export_users_root(&branches, display, &mut out)?;
            }
        }

        // `export_all`/`export_key` завершают файл пустой строкой.
        out.text("\r\n")
    })();

    let (keys, values, bytes) = match result {
        Ok(()) => out.finish()?,
        Err(error) => {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
    };

    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error).with_context(|| format!("rename {} to {}", temp, path.display()));
    }

    Ok(ExportReport {
        exported: true,
        file: file.to_string(),
        format: format.label().to_string(),
        encoding: format.encoding().to_string(),
        roots: write_roots.into_iter().map(str::to_string).collect(),
        keys,
        values,
        bytes,
        wineserver_pid,
        problems,
    })
}

fn registry_type_name(ty: u32) -> &'static str {
    match ty {
        0 => "REG_NONE",
        1 => "REG_SZ",
        2 => "REG_EXPAND_SZ",
        3 => "REG_BINARY",
        4 => "REG_DWORD",
        5 => "REG_DWORD_BIG_ENDIAN",
        6 => "REG_LINK",
        7 => "REG_MULTI_SZ",
        11 => "REG_QWORD",
        _ => "REG_UNKNOWN",
    }
}

fn display_text(data: &[u8]) -> String {
    string_units(data)
        .replace('\0', "\\0")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn multi_string(data: &[u8]) -> String {
    let mut units: Vec<u16> = data
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    while units.last() == Some(&0) {
        units.pop();
    }

    let mut parts: Vec<String> = Vec::new();
    let mut current: Vec<u16> = Vec::new();
    for unit in units {
        if unit == 0 {
            parts.push(String::from_utf16_lossy(&current));
            current.clear();
        } else {
            current.push(unit);
        }
    }
    if !current.is_empty() {
        parts.push(String::from_utf16_lossy(&current));
    }

    parts.join(" | ")
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }

    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn hex_preview(data: &[u8]) -> String {
    const MAX_BYTES: usize = 32;
    let shown = data.len().min(MAX_BYTES);
    let mut out: String = String::with_capacity(shown * 2 + 4);
    for byte in &data[..shown] {
        out.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        out.push(HEX_DIGITS[(byte & 0x0f) as usize] as char);
    }
    if data.len() > shown {
        out.push('…');
    }
    out
}

/// Ветви, необходимые для запроса ключа редактора. Корни без ключа и
/// волатильный `HKEY_DYN_DATA` не требуют чтения файлов.
fn editor_hives(key: Option<&str>) -> Vec<Hive> {
    let Some(key) = key.map(str::trim).filter(|value| !value.is_empty()) else {
        return Vec::new();
    };
    let Some((root, path)) = parse_reg_path(key) else {
        return Vec::new();
    };

    match root {
        Root::Machine | Root::ClassesRoot | Root::CurrentConfig => vec![Hive::Machine],
        Root::CurrentUser => vec![Hive::User],
        Root::Users => {
            if path.is_empty() {
                vec![Hive::UserDef, Hive::User]
            } else if hive::ci_eq(&path[0], ".Default") {
                vec![Hive::UserDef]
            } else {
                vec![Hive::User]
            }
        }
        Root::DynData => Vec::new(),
    }
}

fn query_value(value: &Value) -> QueryValue {
    let type_name = registry_type_name(value.ty).to_string();
    let (display, edit_value, editable) = match value.ty {
        REG_SZ => {
            let text = display_text(&value.data);
            (truncate(&text, 80), Some(string_units(&value.data)), true)
        }
        REG_DWORD if value.data.len() == 4 => {
            let raw: [u8; 4] = [value.data[0], value.data[1], value.data[2], value.data[3]];
            let number = u32::from_le_bytes(raw);
            (
                format!("{number} (0x{number:08x})"),
                Some(number.to_string()),
                true,
            )
        }
        REG_EXPAND_SZ => (truncate(&display_text(&value.data), 80), None, false),
        REG_MULTI_SZ => (
            truncate(
                &multi_string(&value.data)
                    .replace('\r', "\\r")
                    .replace('\n', "\\n"),
                80,
            ),
            None,
            false,
        ),
        _ => (hex_preview(&value.data), None, false),
    };

    QueryValue {
        name: value.name.clone(),
        type_name,
        display,
        edit_value,
        editable,
        size: value.data.len(),
    }
}

/// Прочитать ключ для редактора реестра. Возвращает корни для пустого `key`
/// и подключи/значения для выбранного ключа.
pub fn query(options: &QueryOptions) -> Result<QueryReport> {
    let prefix_text = options.prefix_dir.trim_end_matches('/');
    if prefix_text.is_empty() {
        bail!("registry.query: prefixDir is empty");
    }
    let prefix = PathBuf::from(prefix_text);
    let key_text = options
        .key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let mut branches = Branches::load_hives(&prefix, &editor_hives(key_text))?;
    let mut problems: Vec<String> = branches.problems.clone();
    let wineserver_pid = super::wineserver_pid_of(&prefix);

    let Some(key_text) = key_text else {
        return Ok(QueryReport {
            found: true,
            key: String::new(),
            roots: EDITOR_ROOTS.iter().map(|root| root.to_string()).collect(),
            symlink: false,
            subkeys: Vec::new(),
            values: Vec::new(),
            wineserver_pid,
            problems,
        });
    };

    let mut scope = scope_of(&branches, Some(key_text), &mut problems);

    // Симлинк может вести в другую ветвь. Для обычных путей selective-load
    // остаётся дешёвым; редкие пути со ссылками догружаются полностью.
    if let Some(Scope::Key { hive, path, .. }) = &scope
        && branches.path_has_symlink(*hive, path)
    {
        branches = Branches::load(&prefix)?;
        problems = branches.problems.clone();
        scope = scope_of(&branches, Some(key_text), &mut problems);
    }

    let Some(scope) = scope else {
        return Ok(QueryReport {
            found: false,
            key: key_text.to_string(),
            roots: Vec::new(),
            symlink: false,
            subkeys: Vec::new(),
            values: Vec::new(),
            wineserver_pid,
            problems,
        });
    };

    match scope {
        Scope::All => Ok(QueryReport {
            found: true,
            key: String::new(),
            roots: EDITOR_ROOTS.iter().map(|root| root.to_string()).collect(),
            symlink: false,
            subkeys: Vec::new(),
            values: Vec::new(),
            wineserver_pid,
            problems,
        }),
        Scope::Users { display } => {
            if !hive_available(&branches, Hive::UserDef) && !hive_available(&branches, Hive::User) {
                problems.push("HKEY_USERS: both user registry files are missing".to_string());
                return Ok(QueryReport {
                    found: false,
                    key: display,
                    roots: Vec::new(),
                    symlink: false,
                    subkeys: Vec::new(),
                    values: Vec::new(),
                    wineserver_pid,
                    problems,
                });
            }

            Ok(QueryReport {
                found: true,
                key: display,
                roots: Vec::new(),
                symlink: false,
                subkeys: users_children(&branches)
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect(),
                values: Vec::new(),
                wineserver_pid,
                problems,
            })
        }
        Scope::Key {
            hive,
            path,
            display,
        } => {
            let Some((hive, resolved, symlink)) = branches.resolve_at(hive, &path, 0) else {
                problems.push(format!("cannot open key {display}"));
                return Ok(QueryReport {
                    found: false,
                    key: display,
                    roots: Vec::new(),
                    symlink: false,
                    subkeys: Vec::new(),
                    values: Vec::new(),
                    wineserver_pid,
                    problems,
                });
            };
            let Some(key) = branches.key_at(hive, &resolved) else {
                problems.push(format!("cannot open key {display}"));
                return Ok(QueryReport {
                    found: false,
                    key: display,
                    roots: Vec::new(),
                    symlink: false,
                    subkeys: Vec::new(),
                    values: Vec::new(),
                    wineserver_pid,
                    problems,
                });
            };

            Ok(QueryReport {
                found: true,
                key: display,
                roots: Vec::new(),
                symlink,
                subkeys: key
                    .subkeys
                    .iter()
                    .map(|subkey| subkey.name.clone())
                    .collect(),
                values: key.values.iter().map(query_value).collect(),
                wineserver_pid,
                problems,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_prefix(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "protewine-registry-export-{name}-{}",
            std::process::id()
        ));
        if path.exists() {
            fs::remove_dir_all(&path).unwrap();
        }
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_file(path: &Path, text: &str) {
        fs::write(path, text).unwrap();
    }

    fn sample_prefix(name: &str) -> PathBuf {
        let prefix = temporary_prefix(name);
        write_file(
            &prefix.join("system.reg"),
            "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\Machine\n\
\n\
#arch=win64\n\
\n\
[Software\\\\Classes\\\\*] 1796490105\n\
#time=1dd84da4f0ed5ac\n\
\n\
[Software\\\\Classes\\\\.ai] 1796490105\n\
#time=1dd84da4eda8da6\n\
\"Content Type\"=\"application/postscript\"\n\
\n\
[Software\\\\Test] 1796490105\n\
#time=1dd84da4f0ed5ac\n\
\"Default\"=\"value\"\n\
\"Dw\"=dword:00000601\n\
\"Bin\"=hex:00,01,ff\n\
\"Long\"=hex:aa,bb,cc,dd,ee,00,11,22,33,44\n\
\"Empty\"=hex:\n\
@=\"root-default\"\n\
\n\
[System\\\\CurrentControlSet] 1796490105\n\
#time=1dd84da4f0ed5ac\n\
#link\n\
\"SymbolicLinkValue\"=hex(6):5c,00,52,00,65,00,67,00,69,00,73,00,74,00,72,00,79,00,5c,00,4d,00,61,00,63,00,68,00,69,00,6e,00,65,00,5c,00,53,00,79,00,73,00,74,00,65,00,6d,00,5c,00,43,00,6f,00,6e,00,74,00,72,00,6f,00,6c,00,53,00,65,00,74,00,30,00,30,00,31,00\n\
\n\
[System\\\\ControlSet001\\\\Control] 1796490105\n\
#time=1dd84da4f0ed5ac\n\
\"Current\"=\"yes\"\n\
\n\
[System\\\\ControlSet001\\\\Hardware Profiles\\\\Current\\\\Control] 1796490105\n\
#time=1dd84da4f0ed5ac\n\
\"Current\"=\"yes\"\n\
",
        );
        write_file(
            &prefix.join("user.reg"),
            "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\User\\\\S-1-5-21-0-0-0-1000\n\
\n\
#arch=win64\n\
\n\
[Software\\\\Wine\\\\DllOverrides] 1796490105\n\
#time=1dd84da4f0ed5ac\n\
\"dxvk\"=\"native,builtin\"\n",
        );
        write_file(
            &prefix.join("userdef.reg"),
            "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\User\\\\.Default\n\
\n\
#arch=win64\n\
\n\
[Software\\\\Microsoft\\\\Windows\\\\CurrentVersion\\\\Explorer] 1796490105\n\
#time=1dd84da4f0ed5ac\n\
\"Desktop\"=\"C:\\\\users\\\\Default\\\\Desktop\"\n",
        );
        prefix
    }

    fn export_all(prefix: &Path, format: Option<&str>) -> ExportReport {
        let file = prefix.join("regedit.reg");
        export(&ExportOptions {
            prefix_dir: prefix.to_string_lossy().into_owned(),
            file: file.to_string_lossy().into_owned(),
            key: None,
            format: format.map(str::to_string),
        })
        .unwrap()
    }

    fn decode_export(path: &Path) -> String {
        crate::text::decode(&fs::read(path).unwrap(), Some("utf-16le"))
    }

    #[test]
    fn export_all_matches_regedit_layout_and_data() {
        let prefix = sample_prefix("all");
        let report = export_all(&prefix, None);
        assert!(report.exported);
        assert_eq!(report.format, "Windows Registry Editor Version 5.00");
        assert_eq!(report.encoding, "utf-16le");
        assert_eq!(report.roots, vec!["HKEY_LOCAL_MACHINE", "HKEY_USERS"]);
        assert_eq!(report.keys, 28);
        assert_eq!(report.values, 13);

        let text = decode_export(&prefix.join("regedit.reg"));
        assert!(
            text.starts_with(
                "Windows Registry Editor Version 5.00\r\n\
\r\n[HKEY_LOCAL_MACHINE]\r\n\
\r\n[HKEY_LOCAL_MACHINE\\Software]\r\n\
\r\n[HKEY_LOCAL_MACHINE\\Software\\Classes]\r\n\
\r\n[HKEY_LOCAL_MACHINE\\Software\\Classes\\*]\r\n\
\r\n[HKEY_LOCAL_MACHINE\\Software\\Classes\\.ai]\r\n\
\"Content Type\"=\"application/postscript\"\r\n\
\r\n[HKEY_LOCAL_MACHINE\\Software\\Test]\r\n\
@=\"root-default\"\r\n\
\"Bin\"=hex:00,01,ff\r\n\
\"Default\"=\"value\"\r\n\
\"Dw\"=dword:00000601\r\n\
\"Empty\"=hex:\r\n\
\"Long\"=hex:aa,bb,cc,dd,ee,00,11,22,33,44\r\n\
\r\n[HKEY_LOCAL_MACHINE\\System]\r\n\
\r\n[HKEY_LOCAL_MACHINE\\System\\ControlSet001]\r\n"
            ),
            "full export prefix: {text}"
        );
        // Дальше проверяем хвост: ControlSet001 и симлинк CurrentControlSet
        // выводятся как у Wine — содержимое цели под путём ссылки.
        assert!(text.contains(
            "[HKEY_LOCAL_MACHINE\\System\\ControlSet001\\Control]\r\n\"Current\"=\"yes\"\r\n"
        ));
        assert!(text.contains("[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet]\r\n"));
        assert!(text.contains(
            "[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control]\r\n\"Current\"=\"yes\"\r\n"
        ));
        assert!(!text.contains("SymbolicLinkValue"));
        assert!(text.ends_with("\r\n\r\n"));

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn hex_lines_wrap_like_regedit() {
        let prefix = temporary_prefix("hex-wrap");
        // 64 байта: при префиксе `"Long"=` + `hex:` перенос наступает после
        // 24-го байта; каждая строка не длиннее 77 WCHAR считая запятую.
        let data: String = (0u8..64)
            .map(|value| format!("{value:02x}"))
            .collect::<Vec<String>>()
            .join(",");
        write_file(
            &prefix.join("system.reg"),
            &format!(
                "WINE REGISTRY Version 2\n;; All keys relative to REGISTRY\\\\Machine\n\n\
[Software\\\\Wrap] 1\n\"Long\"=hex:{data}\n"
            ),
        );
        write_file(
            &prefix.join("user.reg"),
            "WINE REGISTRY Version 2\n;; All keys relative to REGISTRY\\\\User\\\\S-1-5-21-0-0-0-1000\n",
        );
        write_file(
            &prefix.join("userdef.reg"),
            "WINE REGISTRY Version 2\n;; All keys relative to REGISTRY\\\\User\\\\.Default\n",
        );

        let report = export(&ExportOptions {
            prefix_dir: prefix.to_string_lossy().into_owned(),
            file: prefix.join("regedit.reg").to_string_lossy().into_owned(),
            key: Some("HKEY_LOCAL_MACHINE\\Software\\Wrap".to_string()),
            format: None,
        })
        .unwrap();
        assert!(report.exported);

        let text = decode_export(&prefix.join("regedit.reg"));
        assert!(text.contains("\\\r\n  "), "no continuation: {text}");
        for line in crate::text::split_lines(&text) {
            assert!(
                line.encode_utf16().count() <= MAX_HEX_CHARS + 1,
                "line too long: {line:?}"
            );
        }

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn selected_keys_follow_roots_and_aliases() {
        let prefix = sample_prefix("selected");

        let cases = [
            (
                "HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides",
                "\r\n[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]\r\n\
\"dxvk\"=\"native,builtin\"\r\n\
\r\n",
            ),
            (
                "HKEY_USERS\\.Default\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer",
                "\r\n[HKEY_USERS\\.Default\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer]\r\n\
\"Desktop\"=\"C:\\\\users\\\\Default\\\\Desktop\"\r\n\
\r\n",
            ),
            (
                "HKEY_CLASSES_ROOT\\.ai",
                "\r\n[HKEY_CLASSES_ROOT\\.ai]\r\n\
\"Content Type\"=\"application/postscript\"\r\n\
\r\n",
            ),
            (
                "HKEY_CURRENT_CONFIG",
                "\r\n[HKEY_CURRENT_CONFIG]\r\n\
\r\n[HKEY_CURRENT_CONFIG\\Control]\r\n\
\"Current\"=\"yes\"\r\n\
\r\n",
            ),
        ];

        for (index, (key, expected)) in cases.into_iter().enumerate() {
            let file = prefix.join(format!("selected-{index}.reg"));
            let report = export(&ExportOptions {
                prefix_dir: prefix.to_string_lossy().into_owned(),
                file: file.to_string_lossy().into_owned(),
                key: Some(key.to_string()),
                format: None,
            })
            .unwrap();
            assert!(report.exported, "{key}: {:?}", report.problems);

            let text = decode_export(&file);
            let body = text
                .strip_prefix("Windows Registry Editor Version 5.00\r\n")
                .expect("header");
            assert_eq!(body, expected, "{key}");
        }

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn cp1252_matches_windows_codepage() {
        assert_eq!(cp1252_byte('A'), b'A');
        assert_eq!(cp1252_byte('é'), 0xe9);
        assert_eq!(cp1252_byte('€'), 0x80);
        assert_eq!(cp1252_byte('‘'), 0x91);
        assert_eq!(cp1252_byte('₽'), b'?');
        assert_eq!(ansi_utf16(&[0x41, 0x00, 0x00, 0x00]), vec![0x41, 0x00]);
    }

    #[test]
    fn regedit4_is_ansi_and_escapes_strings() {
        let prefix = temporary_prefix("regedit4");
        write_file(
            &prefix.join("system.reg"),
            "WINE REGISTRY Version 2\n;; All keys relative to REGISTRY\\\\Machine\n\n\
[Software\\\\Esc] 1\n\
\"Quote\"=\"a\\\"b\\\\c\\nd\\re\"\n\
\"Unicode\"=\"\\x20bd\"\n\
\"Expand\"=str(2):\"A\\0B\\0\\0\"\n\
\"Multi\"=str(7):\"X\\0Y\\0\\0\"\n",
        );
        write_file(
            &prefix.join("user.reg"),
            "WINE REGISTRY Version 2\n;; All keys relative to REGISTRY\\\\User\\\\S-1-5-21-0-0-0-1000\n",
        );
        write_file(
            &prefix.join("userdef.reg"),
            "WINE REGISTRY Version 2\n;; All keys relative to REGISTRY\\\\User\\\\.Default\n",
        );

        let report = export(&ExportOptions {
            prefix_dir: prefix.to_string_lossy().into_owned(),
            file: prefix.join("regedit4.reg").to_string_lossy().into_owned(),
            key: Some("HKEY_LOCAL_MACHINE\\Software\\Esc".to_string()),
            format: Some("REGEDIT4".to_string()),
        })
        .unwrap();
        assert!(report.exported);
        assert_eq!(report.encoding, "ansi");

        let raw = fs::read(prefix.join("regedit4.reg")).unwrap();
        assert!(!raw.starts_with(&[0xff, 0xfe]));
        let text = String::from_utf8(raw).unwrap();
        assert!(text.starts_with("REGEDIT4\r\n"));
        assert!(text.contains("\"Quote\"=\"a\\\"b\\\\c\\nd\\re\""));
        // ₽ нет в CP1252: Wine даёт `?`, а не `&#8383;`.
        assert!(text.contains("\"Unicode\"=\"?\""), "ansi unicode: {text}");
        // REGEDIT4 конвертирует WCHAR REG_EXPAND_SZ/REG_MULTI_SZ в ANSI до hex.
        assert!(
            text.contains("\"Expand\"=hex(2):41,00,42,00,00,00"),
            "expand: {text}"
        );
        assert!(
            text.contains("\"Multi\"=hex(7):58,00,59,00,00,00"),
            "multi: {text}"
        );
        assert!(text.ends_with("\r\n\r\n"));

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn corrupt_unrelated_hive_does_not_block_selected_export() {
        let prefix = sample_prefix("corrupt");
        fs::write(prefix.join("user.reg"), "WINE REGISTRY Version 1\n").unwrap();

        let machine = prefix.join("machine.reg");
        let report = export(&ExportOptions {
            prefix_dir: prefix.to_string_lossy().into_owned(),
            file: machine.to_string_lossy().into_owned(),
            key: Some("HKEY_LOCAL_MACHINE\\Software\\Classes\\.ai".to_string()),
            format: None,
        })
        .unwrap();
        assert!(report.exported, "{:?}", report.problems);
        assert!(
            report
                .problems
                .iter()
                .any(|problem| problem.contains("user.reg"))
        );
        assert!(decode_export(&machine).contains("\"Content Type\"=\"application/postscript\""));

        let user = prefix.join("user.reg.out");
        let report = export(&ExportOptions {
            prefix_dir: prefix.to_string_lossy().into_owned(),
            file: user.to_string_lossy().into_owned(),
            key: Some("HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides".to_string()),
            format: None,
        })
        .unwrap();
        assert!(!report.exported);
        assert!(!user.exists());

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn unknown_and_volatile_roots_report_instead_of_writing() {
        let prefix = sample_prefix("unknown");
        for key in ["HKEY_DYN_DATA", "HKEY_USERS\\S-1-5-21-9-9-9-9"] {
            let file = prefix.join("none.reg");
            let report = export(&ExportOptions {
                prefix_dir: prefix.to_string_lossy().into_owned(),
                file: file.to_string_lossy().into_owned(),
                key: Some(key.to_string()),
                format: None,
            })
            .unwrap();
            assert!(!report.exported, "{key}");
            assert!(!report.problems.is_empty());
            assert!(!file.exists(), "{key}");
        }

        fs::remove_dir_all(&prefix).unwrap();
    }

    fn query_report(prefix: &Path, key: Option<&str>) -> QueryReport {
        query(&QueryOptions {
            prefix_dir: prefix.to_string_lossy().into_owned(),
            key: key.map(str::to_string),
        })
        .unwrap()
    }

    fn find_value<'a>(report: &'a QueryReport, name: &str) -> &'a QueryValue {
        report
            .values
            .iter()
            .find(|value| value.name == name)
            .unwrap_or_else(|| panic!("value {name:?} not found: {:?}", report.values))
    }

    #[test]
    fn query_roots_lists_editor_roots() {
        let prefix = sample_prefix("query-roots");
        let report = query_report(&prefix, None);
        assert!(report.found);
        assert_eq!(report.key, "");
        assert_eq!(report.roots, EDITOR_ROOTS);
        assert!(report.subkeys.is_empty());
        assert!(report.values.is_empty());
        assert!(report.problems.is_empty());

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn query_key_lists_subkeys_and_typed_values() {
        let prefix = sample_prefix("query-key");
        let report = query_report(&prefix, Some("HKEY_LOCAL_MACHINE\\Software\\Test"));
        assert!(report.found);
        assert_eq!(report.key, "HKEY_LOCAL_MACHINE\\Software\\Test");
        assert!(report.subkeys.is_empty());
        assert_eq!(report.values.len(), 6);

        let default = find_value(&report, "");
        assert_eq!(default.type_name, "REG_SZ");
        assert_eq!(default.display, "root-default");
        assert_eq!(default.edit_value.as_deref(), Some("root-default"));
        assert!(default.editable);

        let dword = find_value(&report, "Dw");
        assert_eq!(dword.type_name, "REG_DWORD");
        assert_eq!(dword.display, "1537 (0x00000601)");
        assert_eq!(dword.edit_value.as_deref(), Some("1537"));
        assert!(dword.editable);

        let binary = find_value(&report, "Bin");
        assert_eq!(binary.type_name, "REG_BINARY");
        assert_eq!(binary.display, "0001ff");
        assert_eq!(binary.edit_value, None);
        assert!(!binary.editable);

        let empty = find_value(&report, "Empty");
        assert_eq!(empty.display, "");

        let long = find_value(&report, "Long");
        assert_eq!(long.display, "aabbccddee0011223344");

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn query_lists_subkeys_of_software() {
        let prefix = sample_prefix("query-software");
        let report = query_report(&prefix, Some("HKEY_LOCAL_MACHINE\\Software"));
        assert!(report.found);
        assert_eq!(report.subkeys, vec!["Classes", "Test"]);
        assert!(report.values.is_empty());

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn query_follows_cross_hive_user_symlink() {
        let prefix = sample_prefix("query-cross-link");
        let target = "\\Registry\\Machine\\Software\\Test";
        let bytes: String = target
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<String>>()
            .join(",");
        let mut user = fs::read_to_string(prefix.join("user.reg")).unwrap();
        user.push_str(&format!(
            "\n[Link] 1796490105\n#time=1dd84da4f0ed5ac\n#link\n\"SymbolicLinkValue\"=hex(6):{bytes}\n"
        ));
        write_file(&prefix.join("user.reg"), &user);

        // HKCU загружает только user.reg; ссылка ведёт в system.reg, поэтому
        // query обязан догрузить остальные ветви.
        let report = query_report(&prefix, Some("HKEY_CURRENT_USER\\Link"));
        assert!(report.found, "{:?}", report.problems);
        assert!(report.symlink);
        let default = find_value(&report, "");
        assert_eq!(default.display, "root-default");

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn query_follows_symlinked_current_control_set() {
        let prefix = sample_prefix("query-symlink");
        let link = query_report(
            &prefix,
            Some("HKEY_LOCAL_MACHINE\\System\\CurrentControlSet"),
        );
        assert!(link.found);
        assert!(link.symlink);
        assert_eq!(link.subkeys, vec!["Control", "Hardware Profiles"]);

        let report = query_report(
            &prefix,
            Some("HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control"),
        );
        assert!(report.found);
        assert!(!report.symlink);
        assert!(report.subkeys.is_empty());
        assert_eq!(report.values.len(), 1);
        assert_eq!(report.values[0].name, "Current");
        assert_eq!(report.values[0].display, "yes");

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn query_users_root_and_default_profile() {
        let prefix = sample_prefix("query-users");
        let users = query_report(&prefix, Some("HKEY_USERS"));
        assert!(users.found);
        assert!(users.values.is_empty());
        assert!(users.subkeys.iter().any(|name: &String| name == ".Default"));
        assert!(
            users
                .subkeys
                .iter()
                .any(|name: &String| name.starts_with("S-"))
        );

        let default = query_report(&prefix, Some("HKEY_USERS\\.Default"));
        assert!(default.found);
        assert_eq!(default.subkeys, vec!["Software"]);

        let explorer = query_report(
            &prefix,
            Some("HKEY_USERS\\.Default\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer"),
        );
        assert!(explorer.found);
        assert_eq!(explorer.values.len(), 1);
        assert_eq!(explorer.values[0].display, "C:\\users\\Default\\Desktop");

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn query_reads_only_needed_hives() {
        let prefix = sample_prefix("query-needed");
        fs::remove_file(prefix.join("system.reg")).unwrap();

        // HKCU живёт в user.reg: отсутствие system.reg не должно мешать.
        let user = query_report(
            &prefix,
            Some("HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides"),
        );
        assert!(user.found, "{:?}", user.problems);
        assert!(user.problems.is_empty(), "{:?}", user.problems);

        // HKLM требует system.reg и должен явно сообщить о пропаже.
        let machine = query_report(&prefix, Some("HKEY_LOCAL_MACHINE"));
        assert!(!machine.found);
        assert!(
            machine
                .problems
                .iter()
                .any(|problem: &String| problem.contains("system.reg"))
        );

        // Список корней не читает ветви вообще.
        let roots = query_report(&prefix, None);
        assert!(roots.found);
        assert!(roots.problems.is_empty());

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn query_missing_key_reports_problem() {
        let prefix = sample_prefix("query-missing");
        let report = query_report(&prefix, Some("HKEY_LOCAL_MACHINE\\Software\\NoSuchKey"));
        assert!(!report.found);
        assert!(
            report
                .problems
                .iter()
                .any(|problem: &String| problem.contains("cannot open key"))
        );

        fs::remove_dir_all(&prefix).unwrap();
    }

    #[test]
    fn query_multi_string_is_joined_read_only() {
        let prefix = sample_prefix("query-multi");
        write_file(
            &prefix.join("user.reg"),
            "WINE REGISTRY Version 2\n;; All keys relative to REGISTRY\\\\User\\\\S-1-5-21-0-0-0-1000\n\n#arch=win64\n\n[Software\\\\Multi] 1796490105\n#time=1dd84da4f0ed5ac\n\"List\"=hex(7):61,00,00,00,62,00,00,00,00,00\n",
        );

        let report = query_report(&prefix, Some("HKEY_CURRENT_USER\\Software\\Multi"));
        assert!(report.found);
        assert_eq!(report.values.len(), 1);
        assert_eq!(report.values[0].type_name, "REG_MULTI_SZ");
        assert_eq!(report.values[0].display, "a | b");
        assert_eq!(report.values[0].edit_value, None);
        assert!(!report.values[0].editable);

        fs::remove_dir_all(&prefix).unwrap();
    }

    /// Чтение настоящего prefix: реальный user.reg с SID и симлинк
    /// CurrentControlSet. Тест пропускается, если dist/prefix не собран.
    #[test]
    fn query_real_dist_prefix() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let prefix = root.join("dist/prefix");
        if !prefix.join("system.reg").exists()
            || !prefix.join("user.reg").exists()
            || !prefix.join("userdef.reg").exists()
        {
            eprintln!("dist/prefix отсутствует: тест query_real_dist_prefix пропущен");
            return;
        }

        let roots = query_report(&prefix, None);
        assert!(roots.found);
        assert_eq!(roots.roots, EDITOR_ROOTS);

        let overrides = query_report(
            &prefix,
            Some("HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides"),
        );
        assert!(overrides.found, "{:?}", overrides.problems);
        assert!(
            overrides
                .values
                .iter()
                .any(|value: &QueryValue| value.name.starts_with("*d3d"))
        );

        let link = query_report(
            &prefix,
            Some("HKEY_LOCAL_MACHINE\\System\\CurrentControlSet"),
        );
        assert!(link.found, "{:?}", link.problems);
        assert!(link.symlink);
        assert!(link.subkeys.iter().any(|name: &String| name == "Control"));

        let users = query_report(&prefix, Some("HKEY_USERS"));
        assert!(users.found);
        assert!(users.subkeys.iter().any(|name: &String| name == ".Default"));
    }

    /// Паритет с живым `wine regedit /E` на сохранённых ключах, где Wine не
    /// добавляет волатильные ветви. Тест пропускается без `dist/wine`/prefix.
    #[test]
    fn parity_with_wine_regedit_export_on_persistent_keys() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let source = root.join("dist/prefix");
        let wine = root.join("dist/wine/bin/wine");
        if !source.join("system.reg").exists()
            || !source.join("user.reg").exists()
            || !source.join("userdef.reg").exists()
            || !wine.exists()
        {
            eprintln!("dist/prefix или dist/wine отсутствуют: тест паритета пропущен");
            return;
        }

        // Wine поднимает wineserver и может переписать свои ветви на выходе.
        // Работаем с копиями реестра: dist/prefix остаётся нетронутым.
        let prefix =
            std::env::temp_dir().join(format!("protewine-parity-prefix-{}", std::process::id()));
        if prefix.exists() {
            fs::remove_dir_all(&prefix).unwrap();
        }
        fs::create_dir_all(&prefix).unwrap();
        for name in ["system.reg", "user.reg", "userdef.reg"] {
            fs::copy(source.join(name), prefix.join(name)).unwrap();
        }
        // Каталоги не копируем: Wine создал бы drive_c заново (~500 MB).
        // Симлинк на дерево исходного prefix оставляет файлы на месте.
        for name in ["drive_c", "dosdevices"] {
            let target = source.join(name);
            if target.exists() {
                std::os::unix::fs::symlink(&target, prefix.join(name)).unwrap();
            }
        }

        // Синтетические разделы делают тест детерминированным: не зависим от
        // того, какие программы установлены в dist/prefix. Проверяются все
        // типы экспорта, escapes и обёртка длинного hex.
        let quote = [u16::from(b'"'), u16::from(b'"')];
        let long_hex: String = (0u8..64)
            .map(|value| format!("{value:02x}"))
            .collect::<Vec<String>>()
            .join(",");
        let expand = hive::dump_str_w(&"C:\\users\0".encode_utf16().collect::<Vec<u16>>(), quote);
        let multi = hive::dump_str_w(&"a\0b\0\0".encode_utf16().collect::<Vec<u16>>(), quote);
        let escaped = hive::dump_str_w(
            &"a\"b\\c\nd\re\0".encode_utf16().collect::<Vec<u16>>(),
            quote,
        );

        let system_extra = format!(
            "\n[Software\\\\Parity\\\\LongHex] 1796490098\n\
#time=1dd84da4ac9c81c\n\
\"Hex\"=hex:{long_hex}\n\
\"Expand\"=str(2):\"{expand}\"\n\
@=\"default\"\n"
        );
        let user_extra = format!(
            "\n[Software\\\\Parity\\\\User] 1796490098\n\
#time=1dd84da4ac9c81c\n\
\"Multi\"=str(7):\"{multi}\"\n\
\"Dword\"=dword:0000002a\n"
        );
        let userdef_extra = format!(
            "\n[Software\\\\Parity\\\\Default] 1796490098\n\
#time=1dd84da4ac9c81c\n\
\"Quote\"=\"{escaped}\"\n\
\"Empty\"=hex:\n"
        );

        for (name, extra) in [
            ("system.reg", system_extra),
            ("user.reg", user_extra),
            ("userdef.reg", userdef_extra),
        ] {
            let path = prefix.join(name);
            let mut text = fs::read_to_string(&path).unwrap();
            text.push_str(&extra);
            fs::write(&path, text).unwrap();
        }

        let keys = [
            "HKEY_LOCAL_MACHINE\\Software\\Parity\\LongHex",
            "HKEY_CURRENT_USER\\Software\\Parity\\User",
            "HKEY_USERS\\.Default\\Software\\Parity\\Default",
        ];

        for (index, key) in keys.into_iter().enumerate() {
            let native_file = std::env::temp_dir().join(format!(
                "protewine-parity-native-{}-{index}.reg",
                std::process::id()
            ));
            let report = export(&ExportOptions {
                prefix_dir: prefix.to_string_lossy().into_owned(),
                file: native_file.to_string_lossy().into_owned(),
                key: Some(key.to_string()),
                format: None,
            })
            .unwrap();
            assert!(report.exported, "{key}: {:?}", report.problems);

            let wine_file = std::env::temp_dir().join(format!(
                "protewine-parity-wine-{}-{index}.reg",
                std::process::id()
            ));
            let status = std::process::Command::new(&wine)
                .args(["regedit", "/E", wine_file.to_string_lossy().as_ref(), key])
                .env("WINEPREFIX", &prefix)
                .env("WINEDEBUG", "-all")
                .env("WINESERVER", root.join("dist/wine/bin/wineserver"))
                .status()
                .expect("run wine regedit");
            assert!(status.success(), "{key}: wine regedit failed");

            let native = fs::read(&native_file).unwrap();
            let wine_bytes = fs::read(&wine_file).unwrap();
            assert_eq!(
                native, wine_bytes,
                "{key}: native export differs from wine regedit /E"
            );

            let _ = fs::remove_file(native_file);
            let _ = fs::remove_file(wine_file);
        }

        // Сервер сохраняет ветви при выходе: останавливаем его до удаления
        // копии prefix, иначе он пишет в уже удалённые файлы.
        let wineserver = root.join("dist/wine/bin/wineserver");
        if wineserver.exists() {
            let _ = std::process::Command::new(&wineserver)
                .arg("-k")
                .env("WINEPREFIX", &prefix)
                .status();
        }

        let _ = fs::remove_dir_all(&prefix);
    }
}
