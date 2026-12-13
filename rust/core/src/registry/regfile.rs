//! Стандартный формат `.reg` (`REGEDIT4` / `Windows Registry Editor Version
//! 5.00`) в семантике импорта regedit из Wine/Proton.
//!
//! Разбор повторяет `programs/regedit/regproc.c`: заголовок, строки ключей,
//! значения по умолчанию и с escapes, удаление ключей `[-...]` и значений
//! `=-`, `hex:`, `dword:`, `hex(xx):` с многострочным продолжением через `\`,
//! а также старый формат Windows 3.1 (`REGEDIT`).

use std::fmt;

use super::hive::{REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ};

/// Корневые ключи regedit в порядке `reg_class_namesW`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Root {
    Machine,
    Users,
    ClassesRoot,
    CurrentConfig,
    CurrentUser,
    DynData,
}

pub(crate) enum RegOp {
    /// Открыть или создать ключ (`[...]`); значения после него пишутся сюда.
    Open { root: Root, path: Vec<String> },
    /// Удалить ключ со всем поддеревом (`[-...]`).
    DeleteKey { root: Root, path: Vec<String> },
    /// Записать значение; `name: None` — значение по умолчанию (`@`).
    SetValue {
        root: Root,
        path: Vec<String>,
        name: Option<String>,
        ty: u32,
        data: Vec<u8>,
    },
    /// Удалить значение (`=-`).
    DeleteValue {
        root: Root,
        path: Vec<String>,
        name: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegFormat {
    Win31,
    Version4,
    Version5,
    /// Заголовок начинается с `REGEDIT`, но не совпадает ни с одним
    /// известным: Windows считает файл валидным, но ничего не импортирует.
    Fuzzy,
    Invalid,
}

impl RegFormat {
    pub fn label(self) -> Option<&'static str> {
        match self {
            RegFormat::Win31 => Some("REGEDIT"),
            RegFormat::Version4 => Some("REGEDIT4"),
            RegFormat::Version5 => Some("Windows Registry Editor Version 5.00"),
            RegFormat::Fuzzy => Some("REGEDIT (fuzzy)"),
            RegFormat::Invalid => None,
        }
    }
}

pub(crate) struct RegFile {
    pub format: RegFormat,
    pub ops: Vec<RegOp>,
    pub problems: Vec<String>,
    /// regedit завершается (`error_exit`) на невалидном корне при удалении
    /// или на удалении корня ветви: импорт останавливается.
    pub stopped: bool,
}

pub(crate) fn parse(bytes: &[u8]) -> RegFile {
    let (text, unicode) = decode_text(bytes);
    let lines = crate::text::split_lines(&text);

    let mut parser = Parser {
        lines,
        unicode,
        ops: Vec::new(),
        problems: Vec::new(),
        current: None,
        stopped: false,
        format: RegFormat::Invalid,
    };

    if bytes.len() < 2 {
        parser.push_problem(1, "file is too short");
        return parser.finish();
    }

    let header = parser.lines.first().copied().unwrap_or_default();
    parser.format = parse_header(header);

    match parser.format {
        RegFormat::Invalid => {
            parser.push_problem(1, "invalid registry file header");
        }
        RegFormat::Fuzzy => {
            parser.push_problem(1, "fuzzy REGEDIT header: nothing is imported");
        }
        RegFormat::Win31 => parser.parse_win31(),
        RegFormat::Version4 | RegFormat::Version5 => parser.parse_regedit(),
    }

    parser.finish()
}

fn parse_header(line: &str) -> RegFormat {
    let trimmed = line.trim_start_matches(|value: char| value == ' ' || value == '\t');
    if trimmed == "REGEDIT" {
        RegFormat::Win31
    } else if trimmed == "REGEDIT4" {
        RegFormat::Version4
    } else if trimmed == "Windows Registry Editor Version 5.00" {
        RegFormat::Version5
    } else if trimmed.starts_with("REGEDIT") {
        RegFormat::Fuzzy
    } else {
        RegFormat::Invalid
    }
}

/// Декодирование `.reg`: BOM `FF FE` — UTF-16LE (как у экспорта regedit),
/// иначе ANSI-файл: UTF-8, при невалидном UTF-8 — CP1252 (ближайшее к
/// `CP_ACP` для западных локалей).
fn decode_text(bytes: &[u8]) -> (String, bool) {
    if bytes.starts_with(&[0xff, 0xfe]) {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        (text.into_owned(), true)
    } else {
        (decode_ansi(bytes), false)
    }
}

pub(crate) fn decode_ansi(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let (text, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
            text.into_owned()
        }
    }
}

struct Parser<'a> {
    lines: Vec<&'a str>,
    /// Импорт не-Unicode файла: hex-данные строковых типов трактуются как
    /// ANSI-байты и конвертируются в UTF-16.
    unicode: bool,
    ops: Vec<RegOp>,
    problems: Vec<String>,
    current: Option<(Root, Vec<String>)>,
    stopped: bool,
    format: RegFormat,
}

impl<'a> Parser<'a> {
    fn finish(self) -> RegFile {
        RegFile {
            format: self.format,
            ops: self.ops,
            problems: self.problems,
            stopped: self.stopped,
        }
    }

    fn push_problem(&mut self, line: usize, message: impl fmt::Display) {
        self.problems.push(format!("line {line}: {message}"));
    }

    fn parse_regedit(&mut self) {
        let mut index: usize = 1;
        while index < self.lines.len() && !self.stopped {
            let Some((token, start)) = first_token(self.lines[index]) else {
                index += 1;
                continue;
            };
            let line_number = index + 1;

            match token {
                '[' => {
                    self.key_line(index, start + 1, line_number);
                    index += 1;
                }
                '@' => {
                    self.value_line(&mut index, start, false, line_number);
                }
                '"' => {
                    self.value_line(&mut index, start + 1, true, line_number);
                }
                _ => index += 1,
            }
        }
    }

    /// `parse_win31_line_state`: строки старого формата Windows 3.1
    /// `HKEY_CLASSES_ROOT\foo=bar`.
    fn parse_win31(&mut self) {
        for index in 1..self.lines.len() {
            if self.stopped {
                break;
            }
            let line = self.lines[index];
            let line_number = index + 1;
            if !line.starts_with("HKEY_CLASSES_ROOT") {
                continue;
            }

            let key_end = line
                .char_indices()
                .find(|(_, character)| character.is_whitespace())
                .map(|(position, _)| position)
                .unwrap_or(line.len());
            let key_name = &line[..key_end];
            let mut value = &line[key_end..];
            value =
                value.trim_start_matches(|character: char| character == ' ' || character == '\t');
            if let Some(rest) = value.strip_prefix('=') {
                value = rest;
            }
            if let Some(rest) = value.strip_prefix(' ') {
                value = rest;
            }

            let Some((root, path)) = parse_reg_path(key_name) else {
                self.current = None;
                self.push_problem(line_number, "unknown registry root");
                continue;
            };

            self.current = Some((root, path.clone()));
            self.ops.push(RegOp::Open {
                root,
                path: path.clone(),
            });

            let mut units: Vec<u16> = value.encode_utf16().collect();
            units.push(0);
            self.ops.push(RegOp::SetValue {
                root,
                path,
                name: None,
                ty: REG_SZ,
                data: units_to_bytes(&units),
            });
        }
    }

    /// `key_name_state` + `delete_key_state`.
    fn key_line(&mut self, index: usize, start: usize, line_number: usize) {
        let line = self.lines[index];
        let rest = &line[start..];

        let first = rest.chars().next();
        let malformed = match first {
            None => true,
            Some(' ') | Some('\t') => true,
            Some(_) => false,
        };
        if malformed {
            // `goto done`: текущий ключ остаётся открытым.
            return;
        }
        let Some(end) = rest.rfind(']') else {
            return;
        };
        let name = &rest[..end];

        let Some(target) = name.strip_prefix('-') else {
            match parse_reg_path(name) {
                Some((root, path)) => {
                    self.current = Some((root, path.clone()));
                    self.ops.push(RegOp::Open { root, path });
                }
                None => {
                    // open_key() закрывает предыдущий ключ до разбора пути.
                    self.current = None;
                    self.push_problem(line_number, "unknown registry root");
                }
            }
            return;
        };

        // delete_key_state закрывает текущий ключ до удаления.
        self.current = None;
        if !(target.starts_with('H') || target.starts_with('h')) {
            return;
        }

        let Some((root, path)) = parse_reg_path(target) else {
            // regedit: STRING_INVALID_SYSTEM_KEY + error_exit().
            self.push_problem(line_number, "invalid system key in delete");
            self.stopped = true;
            return;
        };
        if path.is_empty() {
            // regedit: STRING_DELETE_FAILED + error_exit().
            self.push_problem(line_number, "cannot delete hive root");
            self.stopped = true;
            return;
        }
        self.ops.push(RegOp::DeleteKey { root, path });
    }

    /// `quoted_value_name_state`/`default_value_name_state` + `data_start_state`
    /// + разбор данных. Может съесть следующие строки (многострочный hex).
    fn value_line(&mut self, index: &mut usize, start: usize, quoted: bool, line_number: usize) {
        let line = self.lines[*index];

        let (name, consumed) = if quoted {
            let Some(unescaped) = unescape_reg(&line[start..]) else {
                // REGPROC_unescape_string провалился: строка пропускается.
                *index += 1;
                return;
            };
            for warning in &unescaped.warnings {
                self.push_problem(line_number, format!("escape sequence \\{warning}"));
            }
            (Some(unescaped.text), unescaped.consumed)
        } else {
            // Сам `@` — один байт токена.
            (None, 1)
        };

        // Для `@` байт самого токена уже пропущен через `start`.
        let name_end = start + consumed;

        let mut tail = line[name_end..]
            .trim_start_matches(|character: char| character == ' ' || character == '\t');
        let Some(rest) = tail.strip_prefix('=') else {
            *index += 1;
            return;
        };
        tail = rest.trim_start_matches(|character: char| character == ' ' || character == '\t');
        tail = tail.trim_end_matches(|character: char| character == ' ' || character == '\t');
        if tail.is_empty() {
            *index += 1;
            return;
        }

        if let Some(after) = tail.strip_prefix('-') {
            let rest =
                after.trim_start_matches(|character: char| character == ' ' || character == '\t');
            *index += 1;
            if !rest.is_empty() && !rest.starts_with(';') {
                return;
            }
            match self.current.clone() {
                Some((root, path)) => self.ops.push(RegOp::DeleteValue { root, path, name }),
                None => self.push_problem(line_number, "value without key"),
            }
            return;
        }

        let Some((ty, kind, consumed)) = parse_data_type(tail) else {
            self.push_problem(line_number, "unsupported value data");
            *index += 1;
            return;
        };
        let data_start = &tail[consumed..];

        let data = match kind {
            DataKind::String => {
                let Some(unescaped) = unescape_reg(data_start) else {
                    *index += 1;
                    return;
                };
                for warning in &unescaped.warnings {
                    self.push_problem(line_number, format!("escape sequence \\{warning}"));
                }
                let rest = data_start[unescaped.consumed..]
                    .trim_start_matches(|character: char| character == ' ' || character == '\t');
                if !rest.is_empty() && !rest.starts_with(';') {
                    *index += 1;
                    return;
                }
                let mut units: Vec<u16> = unescaped.text.encode_utf16().collect();
                units.push(0);
                units_to_bytes(&units)
            }
            DataKind::Dword => {
                let Some(value) = parse_dword(data_start) else {
                    *index += 1;
                    return;
                };
                value.to_le_bytes().to_vec()
            }
            DataKind::Hex => {
                let Some(data) = self.parse_hex(index, data_start, ty) else {
                    *index += 1;
                    return;
                };
                data
            }
        };

        *index += 1;
        match self.current.clone() {
            Some((root, path)) => self.ops.push(RegOp::SetValue {
                root,
                path,
                name,
                ty,
                data,
            }),
            None => self.push_problem(line_number, "value without key"),
        }
    }

    /// `hex_data_state` + `eol_backslash_state` + `hex_multiline_state` +
    /// `prepare_hex_string_data`.
    fn parse_hex(&mut self, index: &mut usize, src: &str, ty: u32) -> Option<Vec<u8>> {
        let mut data: Vec<u8> = Vec::new();

        // Первая строка: пустые данные допустимы (`"a"=hex:`).
        if !src.is_empty() {
            let (step, bytes) = hex_csv(src)?;
            data.extend(bytes);
            if let HexStep::Continue = step {
                if !self.hex_continuation(index, &mut data) {
                    return None;
                }
            }
        }

        Some(prepare_hex_string_data(data, ty, self.unicode))
    }

    fn hex_continuation(&mut self, index: &mut usize, data: &mut Vec<u8>) -> bool {
        loop {
            *index += 1;
            if *index >= self.lines.len() {
                // HEX_MULTILINE на EOF завершает значение.
                return true;
            }
            let line = self.lines[*index]
                .trim_start_matches(|character: char| character == ' ' || character == '\t');
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            let Some(first) = line.chars().next() else {
                continue;
            };
            if !first.is_ascii_hexdigit() {
                return false;
            }
            let Some((step, bytes)) = hex_csv(line) else {
                return false;
            };
            data.extend(bytes);
            if let HexStep::Done = step {
                return true;
            }
        }
    }
}

enum HexStep {
    Done,
    Continue,
}

/// `convert_hex_csv_to_hex`: байты через запятую. Продолжение (`\`) — это
/// отдельный токен после запятой: так Wine различает `5c,\` и `5c\`
/// (второе невалидно).
fn hex_csv(src: &str) -> Option<(HexStep, Vec<u8>)> {
    let bytes = src.as_bytes();
    let mut offset: usize = 0;
    let mut data: Vec<u8> = Vec::new();

    while offset < bytes.len() {
        // `wcstoul`: пробелы, затем hex-цифры.
        let start = offset;
        while offset < bytes.len() && is_space(bytes[offset]) {
            offset += 1;
        }
        let mut negative = false;
        if offset < bytes.len() && bytes[offset] == b'+' {
            offset += 1;
        } else if offset < bytes.len() && bytes[offset] == b'-' {
            negative = true;
            offset += 1;
        }
        let digits_start = offset;
        while offset < bytes.len() && is_hex_digit(bytes[offset]) {
            offset += 1;
        }
        let digits = &src[digits_start..offset];

        if digits.is_empty() {
            // Преобразования нет: `endptr` остаётся на начале токена
            // (до пробелов), поэтому пробелы срезаются заново.
            let mut tail = start;
            while tail < bytes.len() && is_space(bytes[tail]) {
                tail += 1;
            }
            match bytes.get(tail) {
                Some(b'\\') => {
                    let after = src[tail + 1..].trim_start_matches(|character: char| {
                        character == ' ' || character == '\t'
                    });
                    if !after.is_empty() && !after.starts_with(';') {
                        return None;
                    }
                    return Some((HexStep::Continue, data));
                }
                Some(b';') => return Some((HexStep::Done, data)),
                _ => return None,
            }
        }

        let mut value: u64 = 0;
        for byte in digits.bytes() {
            value = value
                .wrapping_shl(4)
                .wrapping_add(u64::from(hex_value(byte)));
        }
        if negative {
            // strtoul на отрицательном числе даёт огромное unsigned-значение.
            value = 0u64.wrapping_sub(value);
        }
        if value > 0xff {
            return None;
        }
        data.push(value as u8);

        if offset < bytes.len() && bytes[offset] != b',' {
            let mut tail = offset;
            while tail < bytes.len() && (bytes[tail] == b' ' || bytes[tail] == b'\t') {
                tail += 1;
            }
            if tail < bytes.len() && bytes[tail] != b';' {
                return None;
            }
            return Some((HexStep::Done, data));
        }
        if offset < bytes.len() {
            offset += 1;
        }
    }

    Some((HexStep::Done, data))
}

enum DataKind {
    String,
    Dword,
    Hex,
}

/// `parse_data_type` из regedit. Тег `hex(xx):` задаёт произвольный тип
/// (в т.ч. `REG_NONE`, `REG_EXPAND_SZ`, `REG_MULTI_SZ`, `REG_QWORD`), но данные
/// разбираются как набор байтов.
fn parse_data_type(src: &str) -> Option<(u32, DataKind, usize)> {
    if src.starts_with('"') {
        return Some((REG_SZ, DataKind::String, 1));
    }
    if src.starts_with("hex:") {
        return Some((REG_BINARY, DataKind::Hex, 4));
    }
    if src.starts_with("dword:") {
        return Some((REG_DWORD, DataKind::Dword, 6));
    }
    if let Some(rest) = src.strip_prefix("hex(") {
        // Wine отвергает `hex(xx):` по второму символу после `hex(`.
        if rest.is_empty() {
            return None;
        }
        if rest
            .chars()
            .nth(1)
            .is_some_and(|value| value.eq_ignore_ascii_case(&'x'))
        {
            return None;
        }

        let bytes = rest.as_bytes();
        let mut offset: usize = 0;
        while offset < bytes.len() && is_space(bytes[offset]) {
            offset += 1;
        }
        if offset < bytes.len() && bytes[offset] == b'+' {
            offset += 1;
        }
        let digits_start = offset;
        while offset < bytes.len() && is_hex_digit(bytes[offset]) {
            offset += 1;
        }
        let mut value: u32 = 0;
        for byte in rest[digits_start..offset].bytes() {
            value = value
                .wrapping_shl(4)
                .wrapping_add(u32::from(hex_value(byte)));
        }
        if bytes.get(offset) != Some(&b')') || bytes.get(offset + 1) != Some(&b':') {
            return None;
        }
        return Some((value, DataKind::Hex, 4 + offset + 2));
    }
    None
}

/// `convert_hex_to_dword`: до 8 hex-цифр, затем пробелы и конец строки или `;`.
fn parse_dword(src: &str) -> Option<u32> {
    let bytes = src.as_bytes();
    let mut offset: usize = 0;
    while offset < bytes.len() && (bytes[offset] == b' ' || bytes[offset] == b'\t') {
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
    while tail < bytes.len() && (bytes[tail] == b' ' || bytes[tail] == b'\t') {
        tail += 1;
    }
    if tail < bytes.len() && bytes[tail] != b';' {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// `prepare_hex_string_data`: строковые типы из `hex(xx):` завершаются NUL.
/// В Unicode-файле данные уже UTF-16; в ANSI-файле байты конвертируются в
/// UTF-16 через ANSI-кодировку.
fn prepare_hex_string_data(mut data: Vec<u8>, ty: u32, unicode: bool) -> Vec<u8> {
    if !matches!(ty, REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ) || data.is_empty() {
        return data;
    }

    if unicode {
        if data.len() % 2 != 0 {
            return data;
        }
        // Wine проверяет последний WCHAR целиком (`((WCHAR *)data)[len - 1]`).
        let units = data.len() / 2;
        let last = u16::from_le_bytes([data[(units - 1) * 2], data[(units - 1) * 2 + 1]]);
        if last != 0 {
            data.push(0);
            data.push(0);
        }
        return data;
    }

    if *data.last().unwrap_or(&0) != 0 {
        data.push(0);
    }
    let text = decode_ansi(&data);
    text.encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect()
}

struct UnescapedValue {
    text: String,
    /// Байтовый индекс после закрывающей кавычки.
    consumed: usize,
    /// Неизвестные escape-последовательности (`\t` остаётся `t`).
    warnings: Vec<char>,
}

/// `REGPROC_unescape_string`: `\n`, `\r`, `\\`, `\"`; `\0` и оборванный escape
/// — ошибка; неизвестный escape даёт литеральный символ.
fn unescape_reg(src: &str) -> Option<UnescapedValue> {
    let mut text = String::new();
    let mut warnings: Vec<char> = Vec::new();
    let mut chars = src.char_indices().peekable();

    while let Some((index, current)) = chars.next() {
        if current != '\\' {
            if current == '"' {
                return Some(UnescapedValue {
                    text,
                    consumed: index + current.len_utf8(),
                    warnings,
                });
            }
            text.push(current);
            continue;
        }

        let (_, escaped) = chars.next()?;
        match escaped {
            'n' => text.push('\n'),
            'r' => text.push('\r'),
            '0' => return None,
            '\\' => text.push('\\'),
            '"' => text.push('"'),
            other => {
                warnings.push(other);
                text.push(other);
            }
        }
    }

    None
}

fn units_to_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

/// Первый не-пробельный символ строки и его байтовый индекс.
fn first_token(line: &str) -> Option<(char, usize)> {
    for (index, character) in line.char_indices() {
        if character == ' ' || character == '\t' {
            continue;
        }
        return Some((character, index));
    }
    None
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

fn is_hex_digit(byte: u8) -> bool {
    byte.is_ascii_hexdigit()
}

fn hex_value(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => 0,
    }
}

/// `parse_key_name` из regedit: корневой ключ (регистронезависимо) и путь
/// после первого `\`; пустые сегменты отбрасываются как у wineserver.
pub(crate) fn parse_reg_path(name: &str) -> Option<(Root, Vec<String>)> {
    const ROOTS: [(Root, &str); 6] = [
        (Root::Machine, "HKEY_LOCAL_MACHINE"),
        (Root::Users, "HKEY_USERS"),
        (Root::ClassesRoot, "HKEY_CLASSES_ROOT"),
        (Root::CurrentConfig, "HKEY_CURRENT_CONFIG"),
        (Root::CurrentUser, "HKEY_CURRENT_USER"),
        (Root::DynData, "HKEY_DYN_DATA"),
    ];

    for (root, prefix) in ROOTS {
        if !ascii_prefix_eq(name, prefix) {
            continue;
        }
        let rest = &name[prefix.len()..];
        if !rest.is_empty() && !rest.starts_with('\\') {
            continue;
        }
        let path = rest
            .trim_start_matches('\\')
            .split('\\')
            .filter(|segment| !segment.is_empty())
            .map(str::to_string)
            .collect();
        return Some((root, path));
    }
    None
}

fn ascii_prefix_eq(name: &str, prefix: &str) -> bool {
    name.len() >= prefix.len()
        && name.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn describe(ops: &[RegOp]) -> Vec<String> {
        ops.iter()
            .map(|op| match op {
                RegOp::Open { root, path } => format!("open {root:?} {:?}", path),
                RegOp::DeleteKey { root, path } => format!("delete {root:?} {:?}", path),
                RegOp::SetValue {
                    root,
                    path,
                    name,
                    ty,
                    data,
                } => {
                    format!("set {root:?} {:?} {name:?} {ty} {} bytes", path, data.len())
                }
                RegOp::DeleteValue { root, path, name } => {
                    format!("delvalue {root:?} {:?} {name:?}", path)
                }
            })
            .collect()
    }

    #[test]
    fn version5_all_value_types_and_deletes() {
        let text = "Windows Registry Editor Version 5.00\r\n\r\n\
; комментарий\r\n\
[HKEY_LOCAL_MACHINE\\Software\\Wine\\DllOverrides]\r\n\
\"dxvk\"=\"native,builtin\"\r\n\
@=\"default\"\r\n\
\"dword\"=dword:00000601\r\n\
\"bin\"=hex:00,01,ff\r\n\
\"expand\"=hex(2):25,00,00,00\r\n\
\"multi\"=hex(7):61,00,00,00,62,00,00,00,00,00\r\n\
\"qword\"=hex(b):01,02,03,04,05,06,07,08\r\n\
\"gone\"=-\r\n\
\r\n\
[HKEY_CURRENT_USER\\Software\\Test]\r\n\
\"a\"=\"1\" ; хвостовой комментарий\r\n\
\r\n\
[-HKEY_CURRENT_USER\\Software\\Old]\r\n\
\r\n\
[HKEY_CLASSES_ROOT\\.test]\r\n\
@=\"testfile\"\r\n";
        let parsed = parse(text.as_bytes());
        assert_eq!(parsed.format, RegFormat::Version5);
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        assert!(!parsed.stopped);

        let ops = describe(&parsed.ops);
        assert_eq!(
            ops,
            vec![
                "open Machine [\"Software\", \"Wine\", \"DllOverrides\"]".to_string(),
                "set Machine [\"Software\", \"Wine\", \"DllOverrides\"] Some(\"dxvk\") 1 30 bytes"
                    .to_string(),
                "set Machine [\"Software\", \"Wine\", \"DllOverrides\"] None 1 16 bytes"
                    .to_string(),
                "set Machine [\"Software\", \"Wine\", \"DllOverrides\"] Some(\"dword\") 4 4 bytes"
                    .to_string(),
                "set Machine [\"Software\", \"Wine\", \"DllOverrides\"] Some(\"bin\") 3 3 bytes"
                    .to_string(),
                "set Machine [\"Software\", \"Wine\", \"DllOverrides\"] Some(\"expand\") 2 8 bytes"
                    .to_string(),
                "set Machine [\"Software\", \"Wine\", \"DllOverrides\"] Some(\"multi\") 7 20 bytes"
                    .to_string(),
                "set Machine [\"Software\", \"Wine\", \"DllOverrides\"] Some(\"qword\") 11 8 bytes"
                    .to_string(),
                "delvalue Machine [\"Software\", \"Wine\", \"DllOverrides\"] Some(\"gone\")"
                    .to_string(),
                "open CurrentUser [\"Software\", \"Test\"]".to_string(),
                "set CurrentUser [\"Software\", \"Test\"] Some(\"a\") 1 4 bytes".to_string(),
                "delete CurrentUser [\"Software\", \"Old\"]".to_string(),
                "open ClassesRoot [\".test\"]".to_string(),
                "set ClassesRoot [\".test\"] None 1 18 bytes".to_string(),
            ]
        );

        let bin = parsed
            .ops
            .iter()
            .find_map(|op| match op {
                RegOp::SetValue { name, data, .. } if name.as_deref() == Some("bin") => Some(data),
                _ => None,
            })
            .expect("bin");
        assert_eq!(bin, &vec![0x00, 0x01, 0xff]);
    }

    #[test]
    fn regedit4_ansi_and_utf16_bom() {
        let ansi = "REGEDIT4\n\n[HKEY_CURRENT_USER\\Software\\Cyrillic]\n\"Имя\"=\"Значение\"\n";
        let parsed = parse(ansi.as_bytes());
        assert_eq!(parsed.format, RegFormat::Version4);
        assert_eq!(parsed.ops.len(), 2);

        let mut unicode: Vec<u8> = vec![0xff, 0xfe];
        for unit in "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\Cyrillic]\r\n\"Имя\"=\"Значение\"\r\n".encode_utf16() {
            unicode.extend_from_slice(&unit.to_le_bytes());
        }
        let parsed = parse(&unicode);
        assert_eq!(parsed.format, RegFormat::Version5);
        let name = parsed.ops.iter().find_map(|op| match op {
            RegOp::SetValue { name, .. } => name.clone(),
            _ => None,
        });
        assert_eq!(name.as_deref(), Some("Имя"));
    }

    #[test]
    fn multiline_hex_requires_comma_before_backslash() {
        let ok = "REGEDIT4\n[HKEY_CURRENT_USER\\Software\\X]\n\"v\"=hex:5c,\\\n  00\n";
        let parsed = parse(ok.as_bytes());
        let data = parsed
            .ops
            .iter()
            .find_map(|op| match op {
                RegOp::SetValue { data, .. } => Some(data.clone()),
                _ => None,
            })
            .expect("value");
        assert_eq!(data, vec![0x5c, 0x00]);
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);

        // Wine считает `5c\` без запятой невалидным продолжением.
        let bad = "REGEDIT4\n[HKEY_CURRENT_USER\\Software\\X]\n\"v\"=hex:5c\\\n  00\n";
        let parsed = parse(bad.as_bytes());
        assert!(parsed
            .ops
            .iter()
            .all(|op| !matches!(op, RegOp::SetValue { .. })));
    }

    #[test]
    fn escapes_and_errors() {
        let text = "REGEDIT4\n[HKEY_CURRENT_USER\\Software\\X]\n\"v\"=\"a\\tb\\n\\\"q\\\"\"\n\"bad\"=\"x\\0y\"\n";
        let parsed = parse(text.as_bytes());
        let value = parsed
            .ops
            .iter()
            .find_map(|op| match op {
                RegOp::SetValue { name, data, .. } if name.as_deref() == Some("v") => Some(data),
                _ => None,
            })
            .expect("v");
        assert_eq!(
            value,
            &"atb\n\"q\""
                .encode_utf16()
                .chain([0u16])
                .flat_map(|unit| unit.to_le_bytes())
                .collect::<Vec<u8>>()
        );
        assert!(parsed
            .problems
            .iter()
            .any(|problem| problem.contains("escape sequence")));
        assert!(parsed
            .ops
            .iter()
            .all(|op| !matches!(op, RegOp::SetValue { name: Some(name), .. } if name == "bad")));
    }

    #[test]
    fn win31_format() {
        let text = "REGEDIT\nHKEY_CLASSES_ROOT\\txtfile = text\nHKEY_CLASSES_ROOT\\txtfile\\shell\\open = cmd\n";
        let parsed = parse(text.as_bytes());
        assert_eq!(parsed.format, RegFormat::Win31);
        let ops = describe(&parsed.ops);
        assert_eq!(
            ops,
            vec![
                "open ClassesRoot [\"txtfile\"]".to_string(),
                "set ClassesRoot [\"txtfile\"] None 1 10 bytes".to_string(),
                "open ClassesRoot [\"txtfile\", \"shell\", \"open\"]".to_string(),
                "set ClassesRoot [\"txtfile\", \"shell\", \"open\"] None 1 8 bytes".to_string(),
            ]
        );
    }

    #[test]
    fn fuzzy_and_invalid_headers() {
        let fuzzy = parse(b"REGEDIT9\n[HKEY_CURRENT_USER\\Software\\X]\n\"v\"=\"1\"\n");
        assert_eq!(fuzzy.format, RegFormat::Fuzzy);
        assert!(fuzzy.ops.is_empty());

        let invalid = parse(b"Windows Registry Editor Version 6.00\n");
        assert_eq!(invalid.format, RegFormat::Invalid);
        assert!(invalid.ops.is_empty());
        assert_eq!(invalid.problems.len(), 1);
    }

    #[test]
    fn delete_hive_root_stops_import() {
        let text =
            "REGEDIT4\n[-HKEY_CURRENT_USER]\n[HKEY_CURRENT_USER\\Software\\X]\n\"v\"=\"1\"\n";
        let parsed = parse(text.as_bytes());
        assert!(parsed.stopped);
        assert!(parsed.ops.is_empty());
    }

    #[test]
    fn path_mapping_and_empty_segments() {
        assert_eq!(
            parse_reg_path("HKEY_CURRENT_USER\\Software\\\\Wine\\"),
            Some((
                Root::CurrentUser,
                vec!["Software".to_string(), "Wine".to_string()]
            ))
        );
        assert_eq!(
            parse_reg_path("hkey_local_machine"),
            Some((Root::Machine, vec![]))
        );
        assert_eq!(parse_reg_path("HKEY_LOCAL_MACHINEFOO\\x"), None);
        assert_eq!(
            parse_reg_path("HKEY_DYN_DATA\\x"),
            Some((Root::DynData, vec!["x".to_string()]))
        );
    }
}
