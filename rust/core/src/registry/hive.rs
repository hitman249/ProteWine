//! Текстовая форма реестра Wine: модель дерева, разбор и запись файла
//! `WINE REGISTRY Version 2`.
//!
//! Формат — не стандартный `.reg`, а внутреннее хранилище Wine
//! (`system.reg`/`user.reg`/`userdef.reg`). Строки и имена ключей используют
//! escapes `\x`, `\0`, `\\` и разделители `\\\\`, которых нет в regedit-файлах.
//! Разбор и запись повторяют `server/registry.c`/`dlls/ntdll/unix/registry.c`:
//! порядок ключей и значений — регистронезависимый, строковые типы пишутся
//! строкой только при корректном завершающем NUL.

use std::cmp::Ordering;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const REG_SZ: u32 = 1;
pub(crate) const REG_EXPAND_SZ: u32 = 2;
pub(crate) const REG_BINARY: u32 = 3;
pub(crate) const REG_DWORD: u32 = 4;
pub(crate) const REG_MULTI_SZ: u32 = 7;

/// Один тик — 100 нс. Wine хранит время ключа в тиках от 1601 года.
pub(crate) const TICKS_PER_SEC: u64 = 10_000_000;
pub(crate) const TICKS_1601_TO_1970: u64 = 116_444_736_000_000_000;

/// Имя значения в Wine: пустая строка — значение по умолчанию (`@`).
pub(crate) struct Value {
    pub name: String,
    pub ty: u32,
    pub data: Vec<u8>,
}

pub(crate) struct Key {
    pub name: String,
    pub class: Option<String>,
    pub symlink: bool,
    pub modif: u64,
    pub values: Vec<Value>,
    pub subkeys: Vec<Key>,
}

/// Ветвь реестра: корень плюс сохранённый заголовок файла.
pub(crate) struct Branch {
    /// Строка `;; All keys relative to ...` в том виде, как она была в файле.
    pub comment: Option<String>,
    /// Путь ветви от корня `\Registry` (`Registry`, `Machine`, ...).
    pub path: Vec<String>,
    /// `win32`/`win64` из `#arch=`.
    pub arch: Option<String>,
    pub root: Key,
}

#[derive(Debug)]
pub(crate) struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

pub(crate) fn now_ticks() -> u64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    secs.saturating_mul(TICKS_PER_SEC)
        .saturating_add(TICKS_1601_TO_1970)
}

impl Key {
    pub fn new(name: &str, modif: u64) -> Self {
        Self {
            name: name.to_string(),
            class: None,
            symlink: false,
            modif,
            values: Vec::new(),
            subkeys: Vec::new(),
        }
    }

    /// Регистронезависимый поиск подключа. Wine держит подключи в
    /// отсортированном массиве и ищет двоичным поиском.
    pub fn find_subkey(&self, name: &str) -> Option<usize> {
        self.subkeys
            .binary_search_by(|key| ci_cmp(&key.name, name))
            .ok()
    }

    /// Вставка подключа на позицию регистронезависимой сортировки.
    /// Возвращает индекс вставленного элемента.
    pub fn insert_subkey(&mut self, key: Key) -> usize {
        let position = self
            .subkeys
            .partition_point(|existing| ci_cmp(&existing.name, &key.name) == Ordering::Less);
        self.subkeys.insert(position, key);
        position
    }

    pub fn find_value(&self, name: &str) -> Option<usize> {
        self.values
            .binary_search_by(|value| ci_cmp(&value.name, name))
            .ok()
    }

    /// Вставка значения на позицию регистронезависимой сортировки.
    /// Возвращает индекс вставленного значения.
    pub fn insert_value(&mut self, value: Value) -> usize {
        let position = self
            .values
            .partition_point(|existing| ci_cmp(&existing.name, &value.name) == Ordering::Less);
        self.values.insert(position, value);
        position
    }

    /// Цель симлинка из значения `SymbolicLinkValue` (`REG_LINK`, UTF-16LE).
    /// Wine проверяет только первый символ `\` и чётную длину.
    pub fn symlink_target(&self) -> Option<String> {
        let index = self.find_value("SymbolicLinkValue")?;
        let value = &self.values[index];
        if value.data.len() < 2 {
            return None;
        }
        // Wine берёт `(len / sizeof(WCHAR)) * sizeof(WCHAR)`: хвостовой
        // нечётный байт отбрасывается.
        let units: Vec<u16> = value
            .data
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        if units[0] != u16::from(b'\\') {
            return None;
        }
        let trimmed: Vec<u16> = units.into_iter().take_while(|unit| *unit != 0).collect();
        Some(String::from_utf16_lossy(&trimmed))
    }
}

/// Регистронезависимое равенство в смысле `memicmp_strW`: Wine сворачивает
/// регистр через Unicode-таблицу. Для имён реестра достаточно `to_lowercase`.
pub(crate) fn ci_eq(first: &str, second: &str) -> bool {
    if first.is_ascii() && second.is_ascii() {
        return first.eq_ignore_ascii_case(second);
    }
    first.to_lowercase() == second.to_lowercase()
}

/// Регистронезависимое сравнение. Для ASCII работает без аллокаций: имена
/// ключей и значений реестра почти всегда ASCII, а `to_lowercase()` на
/// каждой вставке делал разбор `.reg` квадратично дорогим.
pub(crate) fn ci_cmp(first: &str, second: &str) -> Ordering {
    if first.is_ascii() && second.is_ascii() {
        return ascii_ci_cmp(first.as_bytes(), second.as_bytes());
    }
    first.to_lowercase().cmp(&second.to_lowercase())
}

fn ascii_ci_cmp(first: &[u8], second: &[u8]) -> Ordering {
    for (left, right) in first.iter().zip(second.iter()) {
        let left = left.to_ascii_lowercase();
        let right = right.to_ascii_lowercase();
        match left.cmp(&right) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    first.len().cmp(&second.len())
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

fn is_hex_digit(byte: u8) -> bool {
    byte.is_ascii_hexdigit()
}

fn hex_value(byte: u8) -> u16 {
    match byte {
        b'0'..=b'9' => u16::from(byte - b'0'),
        b'a'..=b'f' => u16::from(byte - b'a' + 10),
        b'A'..=b'F' => u16::from(byte - b'A' + 10),
        _ => 0,
    }
}

/// Escape-таблица Wine: индекс — код символа, `\a \b \t \n \v \f \r` и `\e`.
const ESCAPES: [u8; 32] = *b".......abtnvfr.............e....";

/// Запись строки в формате реестра Wine (`dump_strW`): escaped символы
/// `escape`, `\x` для не-ASCII, C-escape или octal для управляющих символов.
/// Последний `\0` не выводится — это терминатор строковых данных.
pub(crate) fn dump_str_w(units: &[u16], escape: [u16; 2]) -> String {
    let mut out = String::with_capacity(units.len());
    let len = units.len();

    for (index, unit) in units.iter().copied().enumerate() {
        if unit > 127 {
            let next_is_hex =
                index + 1 < len && units[index + 1] < 128 && is_hex_digit(units[index + 1] as u8);
            if next_is_hex {
                out.push_str(&format!("\\x{unit:04x}"));
            } else {
                out.push_str(&format!("\\x{unit:x}"));
            }
            continue;
        }

        if unit < 32 {
            if unit == 0 && index + 1 == len {
                continue;
            }
            let letter = ESCAPES[unit as usize];
            if letter != b'.' {
                out.push('\\');
                out.push(letter as char);
            } else {
                let next_is_octal =
                    index + 1 < len && (b'0'..=b'7').contains(&(units[index + 1] as u8));
                if next_is_octal {
                    out.push_str(&format!("\\{unit:03o}"));
                } else {
                    out.push_str(&format!("\\{unit:o}"));
                }
            }
            continue;
        }

        if unit == u16::from(b'\\') || unit == escape[0] || unit == escape[1] {
            out.push('\\');
        }
        out.push(char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'));
    }

    out
}

/// Разбор строки реестра Wine (`parse_strW`): `\a \b \e \f \n \r \t \v`,
/// `\x` (до 4 hex-цифр), octal (до 3 цифр) и обычные символы. `endchar`
/// ограничивает строку разделителем; `None` — до конца строки.
/// Возвращает текст без терминатора и байтовый индекс после разделителя.
pub(crate) fn parse_str_w(src: &str, endchar: Option<char>) -> Option<(String, usize)> {
    let mut out: Vec<u16> = Vec::new();
    let mut chars = src.char_indices().peekable();

    while let Some((index, current)) = chars.next() {
        if Some(current) == endchar {
            return Some((decode_units(&out), index + current.len_utf8()));
        }

        if current != '\\' {
            push_char(&mut out, current);
            continue;
        }

        let (_, escaped) = chars.next()?;
        match escaped {
            'a' => out.push(7),
            'b' => out.push(8),
            'e' => out.push(27),
            'f' => out.push(12),
            'n' => out.push(10),
            'r' => out.push(13),
            't' => out.push(9),
            'v' => out.push(11),
            'x' => {
                let mut value: u16 = 0;
                let mut digits: usize = 0;
                while digits < 4 {
                    let Some((_, next)) = chars.peek() else { break };
                    if !next.is_ascii_hexdigit() {
                        break;
                    }
                    value = value.wrapping_mul(16).wrapping_add(hex_value(*next as u8));
                    chars.next();
                    digits += 1;
                }
                if digits == 0 {
                    // Wine: `\x` без hex-цифры даёт литеральный `x`.
                    out.push(u16::from(b'x'));
                } else {
                    out.push(value);
                }
            }
            '0'..='7' => {
                // Первая цифра уже разобрана как значение 0..7.
                let mut value: u16 = u16::from(escaped as u8 - b'0');
                let mut extra: usize = 0;
                while extra < 2 {
                    let Some((_, next)) = chars.peek() else { break };
                    if !(b'0'..=b'7').contains(&(*next as u8)) {
                        break;
                    }
                    value = value
                        .wrapping_mul(8)
                        .wrapping_add(u16::from(*next as u8 - b'0'));
                    chars.next();
                    extra += 1;
                }
                out.push(value);
            }
            other => push_char(&mut out, other),
        }
    }

    match endchar {
        Some(_) => None,
        None => Some((decode_units(&out), src.len())),
    }
}

fn push_char(out: &mut Vec<u16>, character: char) {
    let mut buffer = [0u16; 2];
    out.extend_from_slice(character.encode_utf16(&mut buffer));
}

fn decode_units(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// Путь ветви в формате файла реестра: элементы через `\\\\`, escaped `[]`.
pub(crate) fn dump_path(path: &[String]) -> String {
    let mut out = String::new();
    for (index, segment) in path.iter().enumerate() {
        if index > 0 {
            out.push_str("\\\\");
        }
        let units: Vec<u16> = segment.encode_utf16().collect();
        out.push_str(&dump_str_w(&units, [u16::from(b'['), u16::from(b']')]));
    }
    out
}

/// Заголовочный комментарий для новой ветви.
pub(crate) fn comment_for(path: &[String]) -> String {
    format!(";; All keys relative to {}", dump_path(path))
}

/// Разбор файла реестра. Строки разделяются по `\n` (как `fgets` в Wine),
/// хвостовой `\r` срезается.
pub(crate) fn parse(text: &str) -> Result<Branch, ParseError> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();

    if lines.first().copied() != Some("WINE REGISTRY Version 2") {
        return Err(ParseError {
            line: 1,
            message: "not a WINE REGISTRY Version 2 file".to_string(),
        });
    }

    let now = now_ticks();
    let mut comment: Option<String> = None;
    let mut path: Vec<String> = Vec::new();
    let mut arch: Option<String> = None;
    let mut root = Key::new("", now);
    let mut current: Option<Vec<String>> = None;
    let mut index: usize = 1;

    while index < lines.len() {
        let line = lines[index];
        let line_number = index + 1;
        let trimmed = line.trim_start_matches(is_space_char);

        if trimmed.is_empty() || trimmed.starts_with(';') {
            if comment.is_none() {
                if let Some(rest) = trimmed.strip_prefix(";; All keys relative to ") {
                    if let Some((unescaped, _)) = parse_str_w(rest, None) {
                        comment = Some(line.to_string());
                        path = unescaped
                            .split('\\')
                            .filter(|segment| !segment.is_empty())
                            .map(str::to_string)
                            .collect();
                        root.name = path.last().cloned().unwrap_or_default();
                    }
                }
            }
            index += 1;
            continue;
        }

        if trimmed.starts_with('[') {
            let rest = &trimmed[1..];
            let Some((name, consumed)) = parse_str_w(rest, Some(']')) else {
                return Err(ParseError {
                    line: line_number,
                    message: "malformed key name".to_string(),
                });
            };
            let tail = &rest[consumed..];
            let modif = match parse_decimal(tail) {
                Some(seconds) => seconds
                    .saturating_mul(TICKS_PER_SEC)
                    .saturating_add(TICKS_1601_TO_1970),
                None => now,
            };
            let key_path: Vec<String> = name
                .split('\\')
                .filter(|segment| !segment.is_empty())
                .map(str::to_string)
                .collect();
            let key = ensure_key(&mut root, &key_path, now);
            key.modif = modif;
            current = Some(key_path);
            index += 1;
            continue;
        }

        if trimmed.starts_with('@') || trimmed.starts_with('"') {
            let Some(current_path) = current.clone() else {
                return Err(ParseError {
                    line: line_number,
                    message: "value without key".to_string(),
                });
            };
            let (name, ty, data) = parse_value_line(&lines, &mut index, line_number)?;
            let key = ensure_key(&mut root, &current_path, now);
            match key.find_value(name.as_deref().unwrap_or("")) {
                Some(position) => {
                    key.values[position].ty = ty;
                    key.values[position].data = data;
                }
                None => {
                    key.insert_value(Value {
                        name: name.unwrap_or_default(),
                        ty,
                        data,
                    });
                }
            }
            continue;
        }

        if trimmed.starts_with('#') {
            match current.clone() {
                None => {
                    if let Some(value) = trimmed.strip_prefix("#arch=") {
                        if value != "win32" && value != "win64" {
                            return Err(ParseError {
                                line: line_number,
                                message: "unknown architecture".to_string(),
                            });
                        }
                        arch = Some(value.to_string());
                    }
                }
                Some(current_path) => {
                    let key = ensure_key(&mut root, &current_path, now);
                    if let Some(value) = trimmed.strip_prefix("#time=") {
                        key.modif = parse_hex_u64(value);
                    } else if let Some(value) = trimmed.strip_prefix("#class=") {
                        let Some(value) = value.strip_prefix('"') else {
                            return Err(ParseError {
                                line: line_number,
                                message: "malformed key class".to_string(),
                            });
                        };
                        let Some((class, _)) = parse_str_w(value, Some('"')) else {
                            return Err(ParseError {
                                line: line_number,
                                message: "malformed key class".to_string(),
                            });
                        };
                        key.class = Some(class);
                    } else if trimmed.starts_with("#link") {
                        key.symlink = true;
                    }
                }
            }
            index += 1;
            continue;
        }

        return Err(ParseError {
            line: line_number,
            message: "unrecognized input".to_string(),
        });
    }

    Ok(Branch {
        comment,
        path,
        arch,
        root,
    })
}

fn is_space_char(value: char) -> bool {
    matches!(value, ' ' | '\t' | '\x0b' | '\x0c' | '\r')
}

/// `sscanf(buffer, " %u")`: пробелы, затем десятичное число.
fn parse_decimal(src: &str) -> Option<u64> {
    let src = src.trim_start_matches(|value: char| value == ' ' || value == '\t');
    let digits: String = src.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

/// `%x%08x` из `#time=`; Wine сдвигает на 4 бита на каждую hex-цифру.
fn parse_hex_u64(src: &str) -> u64 {
    let mut value: u64 = 0;
    for byte in src.bytes() {
        if !is_hex_digit(byte) {
            break;
        }
        value = value
            .wrapping_shl(4)
            .wrapping_add(u64::from(hex_value(byte)));
    }
    value
}

fn ensure_key<'a>(root: &'a mut Key, path: &[String], modif: u64) -> &'a mut Key {
    let mut key = root;
    for segment in path {
        match key.find_subkey(segment) {
            Some(position) => key = &mut key.subkeys[position],
            None => {
                let position = key.insert_subkey(Key::new(segment, modif));
                key = &mut key.subkeys[position];
            }
        }
    }
    key
}

/// Разбор строки значения, начиная с `@` или `"`. Может съесть следующие
/// строки (многострочный `hex:`), поэтому `index` передаётся изменяемым.
fn parse_value_line(
    lines: &[&str],
    index: &mut usize,
    line_number: usize,
) -> Result<(Option<String>, u32, Vec<u8>), ParseError> {
    let line = lines[*index];
    let trimmed = line.trim_start_matches(is_space_char);

    let (name, consumed): (Option<String>, usize) = if trimmed.starts_with('@') {
        (None, 1)
    } else {
        let Some((name, consumed)) = parse_str_w(&trimmed[1..], Some('"')) else {
            return Err(ParseError {
                line: line_number,
                message: "malformed value name".to_string(),
            });
        };
        (Some(name), consumed + 1)
    };

    let mut tail =
        trimmed[consumed..].trim_start_matches(|value: char| value == ' ' || value == '\t');
    let Some(rest) = tail.strip_prefix('=') else {
        return Err(ParseError {
            line: line_number,
            message: "missing '=' after value name".to_string(),
        });
    };
    tail = rest.trim_start_matches(|value: char| value == ' ' || value == '\t');
    tail = tail.trim_end_matches(|value: char| value == ' ' || value == '\t');

    let Some((ty, kind, consumed)) = parse_data_type(tail) else {
        return Err(ParseError {
            line: line_number,
            message: "unsupported value data".to_string(),
        });
    };
    let data_start = &tail[consumed..];

    let (ty, data) = match kind {
        DataKind::String => {
            let Some((text, consumed)) = parse_str_w(data_start, Some('"')) else {
                return Err(ParseError {
                    line: line_number,
                    message: "malformed string data".to_string(),
                });
            };
            let tail = data_start[consumed..].trim_start_matches(is_space_char);
            if !tail.is_empty() && !tail.starts_with(';') {
                return Err(ParseError {
                    line: line_number,
                    message: "malformed string data".to_string(),
                });
            }
            let mut units = text.encode_utf16().collect::<Vec<u16>>();
            units.push(0);
            (ty, units_to_bytes(&units))
        }
        DataKind::Dword => {
            let value = parse_dword(data_start).ok_or_else(|| ParseError {
                line: line_number,
                message: "malformed dword data".to_string(),
            })?;
            (ty, value.to_le_bytes().to_vec())
        }
        DataKind::Hex => {
            let data = parse_hex_lines(lines, index, data_start, line_number)?;
            (ty, data)
        }
    };

    *index += 1;
    Ok((name, ty, data))
}

enum DataKind {
    String,
    Dword,
    Hex,
}

/// Теги типов данных реестра Wine (`get_data_type`). `parse_type` строковых
/// `str(2)`/`str(7)` — REG_SZ: строка разбирается, а тип хранится отдельно.
fn parse_data_type(src: &str) -> Option<(u32, DataKind, usize)> {
    if src.starts_with('"') {
        return Some((REG_SZ, DataKind::String, 1));
    }
    if src.starts_with("str:\"") {
        return Some((REG_SZ, DataKind::String, 5));
    }
    if src.starts_with("str(2):\"") {
        return Some((REG_EXPAND_SZ, DataKind::String, 8));
    }
    if src.starts_with("str(7):\"") {
        return Some((REG_MULTI_SZ, DataKind::String, 8));
    }
    if src.starts_with("hex:") {
        return Some((REG_BINARY, DataKind::Hex, 4));
    }
    if src.starts_with("dword:") {
        return Some((REG_DWORD, DataKind::Dword, 6));
    }
    if let Some(rest) = src.strip_prefix("hex(") {
        // Wine: `hex(xx):` отвергается по второму символу после `hex(`.
        if rest.is_empty()
            || rest
                .chars()
                .nth(1)
                .is_some_and(|value| value.eq_ignore_ascii_case(&'x'))
        {
            return None;
        }
        let mut offset: usize = 0;
        while offset < rest.len() && is_space(rest.as_bytes()[offset]) {
            offset += 1;
        }
        let start = offset;
        while offset < rest.len() && is_hex_digit(rest.as_bytes()[offset]) {
            offset += 1;
        }
        let digits = &rest[start..offset];
        let value: u32 = if digits.is_empty() {
            0
        } else {
            u64::from_str_radix(digits, 16).ok()? as u32
        };
        if rest.as_bytes().get(offset) != Some(&b')')
            || rest.as_bytes().get(offset + 1) != Some(&b':')
        {
            return None;
        }
        return Some((value, DataKind::Hex, 4 + offset + 2));
    }
    None
}

/// `dword:` из `.reg` и из файла реестра: до 8 hex-цифр, затем пробелы и
/// конец строки или `;`.
fn parse_dword(src: &str) -> Option<u32> {
    let mut offset: usize = 0;
    let bytes = src.as_bytes();
    while offset < bytes.len() && is_space(bytes[offset]) {
        offset += 1;
    }
    let start = offset;
    while offset < bytes.len() && is_hex_digit(bytes[offset]) {
        offset += 1;
    }
    let digits = &src[start..offset];
    if digits.is_empty() || digits.len() > 8 {
        return None;
    }
    let mut tail = offset;
    while tail < bytes.len() && is_space(bytes[tail]) {
        tail += 1;
    }
    if tail < bytes.len() && bytes[tail] != b';' {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// Многострочные hex-данные файла реестра: первая строка обязана начинаться
/// с hex-цифры, строки после `\` — после срезания пробелов.
fn parse_hex_lines(
    lines: &[&str],
    index: &mut usize,
    first: &str,
    line_number: usize,
) -> Result<Vec<u8>, ParseError> {
    let mut data: Vec<u8> = Vec::new();
    let mut current = first;

    loop {
        let (consumed, bytes) = parse_hex_run(current).ok_or_else(|| ParseError {
            line: line_number,
            message: "malformed hex data".to_string(),
        })?;
        data.extend(bytes);

        let tail = current[consumed..].trim_start_matches(is_space_char);
        if tail.is_empty() {
            break;
        }
        if !tail.starts_with('\\') {
            return Err(ParseError {
                line: line_number,
                message: "malformed hex data".to_string(),
            });
        }

        *index += 1;
        if *index >= lines.len() {
            return Err(ParseError {
                line: line_number,
                message: "unexpected end of hex data".to_string(),
            });
        }
        let next = lines[*index];
        current = next.trim_start_matches(is_space_char);
    }

    Ok(data)
}

/// `parse_hex`: hex-байты через запятую; пробелы вокруг запятой допускаются.
fn parse_hex_run(src: &str) -> Option<(usize, Vec<u8>)> {
    let bytes = src.as_bytes();
    let mut offset: usize = 0;
    let mut data: Vec<u8> = Vec::new();

    while offset < bytes.len() && is_hex_digit(bytes[offset]) {
        let start = offset;
        while offset < bytes.len() && is_hex_digit(bytes[offset]) {
            offset += 1;
        }
        let value = u64::from_str_radix(&src[start..offset], 16).ok()?;
        if value > 0xff {
            return None;
        }
        data.push(value as u8);

        let mut tail = offset;
        while tail < bytes.len() && is_space(bytes[tail]) {
            tail += 1;
        }
        if tail < bytes.len() && bytes[tail] == b',' {
            tail += 1;
            while tail < bytes.len() && is_space(bytes[tail]) {
                tail += 1;
            }
            offset = tail;
        } else {
            offset = tail;
            break;
        }
    }

    Some((offset, data))
}

fn units_to_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

/// Запись файла реестра в формате Wine. Для незаголовочного комментария
/// генерируется путь ветви.
pub(crate) fn write(branch: &Branch) -> String {
    let mut out = String::new();
    out.push_str("WINE REGISTRY Version 2\n");
    match &branch.comment {
        Some(comment) => out.push_str(comment),
        None => out.push_str(&comment_for(&branch.path)),
    }
    out.push('\n');
    if let Some(arch) = &branch.arch {
        out.push('\n');
        out.push_str("#arch=");
        out.push_str(arch);
        out.push('\n');
    }
    write_subkeys(&branch.root, &[], &mut out);
    out
}

fn write_subkeys(key: &Key, path: &[String], out: &mut String) {
    if key.values.is_empty() && !key.subkeys.is_empty() && key.class.is_none() && !key.symlink {
        // Ключ без значений и с подключом сохраняется неявно: Wine пишет
        // только дочерние разделы.
    } else {
        out.push_str("\n[");
        out.push_str(&dump_path(path));
        out.push_str("] ");
        let seconds = key.modif.saturating_sub(TICKS_1601_TO_1970) / TICKS_PER_SEC;
        out.push_str(&seconds.to_string());
        out.push('\n');
        out.push_str(&format!(
            "#time={:x}{:08x}\n",
            key.modif >> 32,
            key.modif & 0xffff_ffff
        ));
        if let Some(class) = &key.class {
            let units: Vec<u16> = class.encode_utf16().collect();
            out.push_str("#class=\"");
            out.push_str(&dump_str_w(&units, [u16::from(b'"'), u16::from(b'"')]));
            out.push_str("\"\n");
        }
        if key.symlink {
            out.push_str("#link\n");
        }
        for value in &key.values {
            write_value(value, out);
        }
    }

    for subkey in &key.subkeys {
        let mut child_path = path.to_vec();
        child_path.push(subkey.name.clone());
        write_subkeys(subkey, &child_path, out);
    }
}

fn write_value(value: &Value, out: &mut String) {
    let mut count: usize = 0;

    if value.name.is_empty() {
        out.push_str("@=");
        count += 2;
    } else {
        let units: Vec<u16> = value.name.encode_utf16().collect();
        out.push('"');
        count += 1;
        let escaped = dump_str_w(&units, [u16::from(b'"'), u16::from(b'"')]);
        count += escaped.chars().count();
        out.push_str(&escaped);
        out.push_str("\"=");
        count += 2;
    }

    match value.ty {
        REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ => {
            if value.data.len() >= 2 && value.data.len() % 2 == 0 && is_terminated(&value.data) {
                if value.ty != REG_SZ {
                    out.push_str(&format!("str({:x}):", value.ty));
                }
                out.push('"');
                let units: Vec<u16> = value
                    .data
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .collect();
                let escaped = dump_str_w(&units, [u16::from(b'"'), u16::from(b'"')]);
                out.push_str(&escaped);
                out.push_str("\"\n");
                return;
            }
        }
        REG_DWORD => {
            if value.data.len() == 4 {
                let raw: [u8; 4] = [value.data[0], value.data[1], value.data[2], value.data[3]];
                out.push_str(&format!("dword:{:08x}\n", u32::from_le_bytes(raw)));
                return;
            }
        }
        _ => {}
    }

    let tag = if value.ty == REG_BINARY {
        "hex:".to_string()
    } else {
        format!("hex({:x}):", value.ty)
    };
    count += tag.len();
    out.push_str(&tag);

    let last = value.data.len().saturating_sub(1);
    for (index, byte) in value.data.iter().copied().enumerate() {
        out.push_str(&format!("{byte:02x}"));
        count += 2;
        if index == last {
            break;
        }
        out.push(',');
        count += 1;
        if count > 76 {
            out.push_str("\\\n  ");
            count = 2;
        }
    }
    out.push('\n');
}

/// Строковые данные пишутся строкой только при корректном завершающем NUL.
fn is_terminated(data: &[u8]) -> bool {
    data.len() % 2 == 0 && data[data.len() - 1] == 0 && data[data.len() - 2] == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn prefix_dir() -> Option<PathBuf> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let prefix = root.join("dist/prefix");
        prefix.exists().then_some(prefix)
    }

    /// Реальные файлы реестра Wine должны разбираться и писаться байт в байт.
    #[test]
    fn real_wine_registry_files_round_trip() {
        let Some(prefix) = prefix_dir() else {
            eprintln!("dist/prefix отсутствует: тест паритета пропущен");
            return;
        };

        for name in ["system.reg", "user.reg", "userdef.reg"] {
            let path = prefix.join(name);
            let raw = fs::read(&path).expect("read registry file");
            let text = String::from_utf8(raw.clone()).expect("registry file is UTF-8");
            let branch = parse(&text).expect("parse registry file");
            let written = write(&branch);

            assert_eq!(
                written, text,
                "{name}: запись реестра не совпадает с исходным файлом"
            );
            assert_eq!(
                written.as_bytes(),
                raw.as_slice(),
                "{name}: байты отличаются"
            );
        }
    }

    #[test]
    fn escaped_unicode_key_names_round_trip() {
        // В файле реестра разделитель — два обратных слэша, escape — один:
        // `Software\\Emoji\\\xd83c\xdf0e`.
        let text = "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\Machine\n\
\n\
#arch=win64\n\
\n\
[Software\\\\Emoji\\\\\\xd83c\\xdf0e] 1796490098\n\
#time=1dd84da4ac9c81c\n\
\"ruble\"=\"\\x20bd\"\n";
        let branch = parse(text).expect("parse");
        assert_eq!(write(&branch), text);

        let software = branch
            .root
            .subkeys
            .iter()
            .find(|key| ci_eq(&key.name, "Software"))
            .expect("Software");
        assert_eq!(software.subkeys[0].subkeys[0].name, "🌎");
        assert_eq!(
            software.subkeys[0].subkeys[0].values[0].data,
            "\u{20bd}\0"
                .encode_utf16()
                .flat_map(|unit| unit.to_le_bytes())
                .collect::<Vec<u8>>()
        );
    }

    #[test]
    fn multi_sz_uses_nul_escape_in_file() {
        let text = "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\Machine\n\
\n\
#arch=win64\n\
\n\
[Software\\\\Test] 1796490098\n\
#time=1dd84da4ac9c81c\n\
\"Clients\"=str(7):\":\\0\"\n";
        let branch = parse(text).expect("parse");
        assert_eq!(write(&branch), text);
        let value = &branch.root.subkeys[0].subkeys[0].values[0];
        assert_eq!(value.ty, REG_MULTI_SZ);
        assert_eq!(
            value.data,
            ":\0\0"
                .encode_utf16()
                .flat_map(|unit| unit.to_le_bytes())
                .collect::<Vec<u8>>()
        );
    }

    #[test]
    fn dword_and_binary_round_trip() {
        let text = r#"WINE REGISTRY Version 2
;; All keys relative to REGISTRY\\Machine

#arch=win64

[Software\\Test] 1796490098
#time=1dd84da4ac9c81c
"Big"=hex(1000):12,34,56
"Bin"=hex:00,01,ff
"Dw"=dword:00000601
"#;
        let branch = parse(text).expect("parse");
        assert_eq!(write(&branch), text);
    }

    #[test]
    fn symlink_section_round_trip() {
        let text = "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\Machine\n\
\n\
#arch=win64\n\
\n\
[System\\\\CurrentControlSet] 1796490098\n\
#time=1dd84da4ac9c81c\n\
#link\n\
\"SymbolicLinkValue\"=hex(6):5c,00,00\n";
        let branch = parse(text).expect("parse");
        assert_eq!(write(&branch), text);
        let key = &branch.root.subkeys[0].subkeys[0];
        assert!(key.symlink);
        assert_eq!(key.symlink_target().as_deref(), Some("\\"));
    }

    #[test]
    fn malformed_file_is_rejected() {
        assert!(parse("WINE REGISTRY Version 1\n").is_err());
        assert!(parse("WINE REGISTRY Version 2\n\"x\"=\"y\"\n").is_err());
        assert!(parse("WINE REGISTRY Version 2\n#arch=win16\n").is_err());
    }
}
