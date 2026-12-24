//! Разбор Windows `.lnk` (MS-SHLLINK): пути и аргументы возвращаются как
//! UTF-8-строки.
//!
//! Парсер воспроизводит поведение liblnk для используемых полей: ANSI-строки
//! декодируются выбранной однобайтовой кодировкой, Unicode-строки — как
//! UTF-16LE в UTF-8 (включая любые не-BMP символы). Нестандартные структуры
//! (пустой/повреждённый LinkInfo, 32-байтный заголовок LinkInfo, строки без
//! NUL-терминатора) разбираются без отказа от всего ярлыка.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use serde::Serialize;

const HEADER_SIZE: u32 = 0x4C;
const FLAG_HAS_LINK_TARGET_ID_LIST: u32 = 0x01;
const FLAG_HAS_LINK_INFO: u32 = 0x02;
const FLAG_HAS_NAME: u32 = 0x04;
const FLAG_HAS_RELATIVE_PATH: u32 = 0x08;
const FLAG_HAS_WORKING_DIR: u32 = 0x10;
const FLAG_HAS_ARGUMENTS: u32 = 0x20;
const FLAG_HAS_ICON_LOCATION: u32 = 0x40;
const FLAG_IS_UNICODE: u32 = 0x80;

const LINK_INFO_VOLUME_ID_AND_LOCAL_BASE_PATH: u32 = 0x01;

/// Разобранные поля ярлыка. `path` — локальный путь из LinkInfo (с
/// CommonPathSuffix), `arguments` — Command line arguments из StringData.
/// `ansi` показывает, что путь/аргументы декодированы однобайтовой ANSI
/// кодировкой (тогда вызывающий код может попробовать другую кодировку).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutInfo {
    pub path: Option<String>,
    pub arguments: Option<String>,
    pub working_directory: Option<String>,
    pub relative_path: Option<String>,
    pub name: Option<String>,
    pub ansi: bool,
}

pub fn parse_file(path: &str, ansi_encoding: Option<&str>) -> Result<ShortcutInfo> {
    let bytes = fs::read(Path::new(path)).with_context(|| format!("read shortcut {path}"))?;
    parse_bytes(&bytes, ansi_encoding)
}

pub fn parse_bytes(data: &[u8], ansi_encoding: Option<&str>) -> Result<ShortcutInfo> {
    if data.len() < HEADER_SIZE as usize {
        bail!("shortcut is shorter than ShellLinkHeader");
    }

    let header_size = u32_at(data, 0)
        .ok_or_else(|| anyhow::anyhow!("shortcut: truncated header"))?;
    if header_size < HEADER_SIZE {
        bail!("shortcut: bad header size {header_size:#x}");
    }

    let flags = u32_at(data, 20)
        .ok_or_else(|| anyhow::anyhow!("shortcut: truncated LinkFlags"))?;
    let decoder = AnsiDecoder::new(ansi_encoding);

    let mut pos = header_size as usize;
    if pos > data.len() {
        bail!("shortcut: header size exceeds file");
    }

    // IDListSize — размер только следующего ItemIDList (без самого поля).
    if flags & FLAG_HAS_LINK_TARGET_ID_LIST != 0 {
        let size = u16_at(data, pos)
            .ok_or_else(|| anyhow::anyhow!("shortcut: truncated IDListSize"))? as usize;
        pos = checked_end(pos + 2, size, data.len(), "IDList")?;
    }

    let mut info = ShortcutInfo::default();

    if flags & FLAG_HAS_LINK_INFO != 0 {
        let size = u32_at(data, pos)
            .ok_or_else(|| anyhow::anyhow!("shortcut: truncated LinkInfoSize"))? as usize;
        // liblnk считает LinkInfo размером <= 4 пустым: пропускает только
        // четырёхбайтовый размер и продолжает читать StringData.
        if size <= 4 {
            pos = checked_end(pos, 4, data.len(), "LinkInfo")?;
        } else {
            let end = checked_end(pos, size, data.len(), "LinkInfo")?;
            let (path, ansi) = parse_link_info(&data[pos..end], &decoder)?;
            info.path = path;
            info.ansi = ansi;
            pos = end;
        }
    }

    if flags & (FLAG_HAS_NAME | FLAG_HAS_RELATIVE_PATH | FLAG_HAS_WORKING_DIR | FLAG_HAS_ARGUMENTS | FLAG_HAS_ICON_LOCATION) != 0 {
        let unicode = flags & FLAG_IS_UNICODE != 0;
        if flags & FLAG_HAS_NAME != 0 {
            let (value, next) = parse_string_data(data, pos, unicode, &decoder)?;
            pos = next;
            info.name = Some(value);
        }
        if flags & FLAG_HAS_RELATIVE_PATH != 0 {
            let (value, next) = parse_string_data(data, pos, unicode, &decoder)?;
            pos = next;
            info.relative_path = Some(value);
        }
        if flags & FLAG_HAS_WORKING_DIR != 0 {
            let (value, next) = parse_string_data(data, pos, unicode, &decoder)?;
            pos = next;
            info.working_directory = Some(value);
        }
        if flags & FLAG_HAS_ARGUMENTS != 0 {
            let (value, next) = parse_string_data(data, pos, unicode, &decoder)?;
            pos = next;
            info.arguments = Some(value);
            info.ansi |= !unicode;
        }
        if flags & FLAG_HAS_ICON_LOCATION != 0 {
            let (_value, _next) = parse_string_data(data, pos, unicode, &decoder)?;
        }
    }

    Ok(info)
}

/// Разбирает структуру LinkInfo (включая четырёхбайтовый размер в начале).
fn parse_link_info(li: &[u8], decoder: &AnsiDecoder) -> Result<(Option<String>, bool)> {
    if li.len() < 0x1C {
        bail!("shortcut: bad LinkInfo size");
    }
    let header_size = u32_at(li, 4)
        .ok_or_else(|| anyhow::anyhow!("shortcut: truncated LinkInfo header"))? as usize;
    let flags = u32_at(li, 8)
        .ok_or_else(|| anyhow::anyhow!("shortcut: truncated LinkInfo flags"))?;

    if header_size < 0x1C || header_size > li.len() {
        bail!("shortcut: bad LinkInfo header");
    }

    // Смещения считаются от начала структуры LinkInfo.
    let local_off = u32_at(li, 16).unwrap_or(0) as usize;
    let suffix_off = u32_at(li, 24).unwrap_or(0) as usize;
    // liblnk читает Unicode-смещение local path уже при 32-байтном заголовке,
    // а Unicode-смещение common suffix — при заголовке больше 32 байт.
    let local_unicode = if header_size > 28 {
        u32_at(li, 28).unwrap_or(0) as usize
    } else {
        0
    };
    let suffix_unicode = if header_size > 32 {
        u32_at(li, 32).unwrap_or(0) as usize
    } else {
        0
    };

    if flags & LINK_INFO_VOLUME_ID_AND_LOCAL_BASE_PATH == 0 {
        return Ok((None, false));
    }

    let mut ansi = false;

    // liblnk допускает смещение, равное длине структуры (пустая строка), и не
    // требует NUL-терминатора: сканирование идёт до конца LinkInfo.
    let local = if local_unicode > 0 {
        if local_unicode > li.len() {
            bail!("shortcut: LocalBasePathUnicode out of bounds");
        }
        Some(read_utf16_cstr(li, local_unicode))
    } else if local_off > 0 {
        if local_off > li.len() {
            bail!("shortcut: LocalBasePath out of bounds");
        }
        ansi = true;
        Some(decoder.decode_cstr(li, local_off))
    } else {
        None
    };

    let suffix = if suffix_unicode > 0 {
        if suffix_unicode > li.len() {
            bail!("shortcut: CommonPathSuffixUnicode out of bounds");
        }
        read_utf16_cstr(li, suffix_unicode)
    } else if suffix_off > 0 {
        if suffix_off > li.len() {
            bail!("shortcut: CommonPathSuffix out of bounds");
        }
        ansi = true;
        decoder.decode_cstr(li, suffix_off)
    } else {
        String::new()
    };

    let path = match local {
        Some(mut value) => {
            if !suffix.is_empty() {
                value.push_str(&suffix);
            }
            Some(value)
        }
        None => None,
    };

    Ok((path, ansi))
}

/// Читает `CountCharacters`-строку StringData. Возвращает значение и новую
/// позицию после строки.
fn parse_string_data(
    data: &[u8],
    pos: usize,
    unicode: bool,
    decoder: &AnsiDecoder,
) -> Result<(String, usize)> {
    let count = u16_at(data, pos)
        .ok_or_else(|| anyhow::anyhow!("shortcut: truncated string length"))? as usize;
    let start = pos + 2;
    let byte_len = if unicode {
        count
            .checked_mul(2)
            .ok_or_else(|| anyhow::anyhow!("shortcut: string length overflow"))?
    } else {
        count
    };
    let end = start
        .checked_add(byte_len)
        .ok_or_else(|| anyhow::anyhow!("shortcut: string length overflow"))?;

    if end > data.len() {
        bail!("shortcut: StringData exceeds file");
    }

    let raw = &data[start..end];
    // liblnk трактует StringData как C-строку: символы после первого NUL
    // (в Unicode — после первого U+0000) в аргументы не попадают.
    let value = if unicode {
        decode_utf16_units(raw)
    } else {
        let bytes = &raw[..raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len())];
        decoder.decode_bytes(bytes)
    };

    Ok((value, end))
}

fn read_utf16_cstr(data: &[u8], start: usize) -> String {
    decode_utf16_units(data.get(start..).unwrap_or(&[]))
}

fn decode_utf16_units(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn checked_end(start: usize, length: usize, limit: usize, what: &str) -> Result<usize> {
    let end = start
        .checked_add(length)
        .ok_or_else(|| anyhow::anyhow!("shortcut: {what} overflow"))?;
    if end > limit {
        bail!("shortcut: {what} exceeds file");
    }
    Ok(end)
}

struct AnsiDecoder {
    encoding: &'static Encoding,
    explicit: bool,
}

impl AnsiDecoder {
    fn new(label: Option<&str>) -> Self {
        if let Some(label) = label {
            if let Some(encoding) = Encoding::for_label(label.trim().as_bytes()) {
                return Self { encoding, explicit: true };
            }
        }
        Self {
            encoding: locale_ansi_encoding(),
            explicit: false,
        }
    }

    fn decode_bytes(&self, bytes: &[u8]) -> String {
        // Явно запрошенный UTF-8 декодируем как UTF-8; однобайтовые кодировки
        // (cp1251/1252/...) — штатным декодером encoding_rs.
        if self.encoding == UTF_8 {
            return UTF_8.decode(bytes).0.into_owned();
        }
        // Без явной кодировки валидный UTF-8 предпочитаем системной ANSI:
        // это поддерживает ярлыки с UTF-8 в ANSI-полях, не ломая CP1251/1252
        // (их байты >0x7F не являются валидным UTF-8).
        if !self.explicit {
            if let Ok(text) = std::str::from_utf8(bytes) {
                return text.to_string();
            }
        }
        self.encoding.decode(bytes).0.into_owned()
    }

    fn decode_cstr(&self, data: &[u8], start: usize) -> String {
        let end = data[start..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|offset| start + offset)
            .unwrap_or(data.len());
        self.decode_bytes(&data[start..end])
    }
}

/// ANSI-кодировка Windows по текущей локали (LANG/LC_ALL). Нужна только для
/// старых ANSI-ярлыков; Unicode-пути декодируются как UTF-16LE независимо от
/// неё.
fn locale_ansi_encoding() -> &'static Encoding {
    let locale = std::env::var("LC_ALL")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var("LC_MESSAGES").ok().filter(|value| !value.is_empty()))
        .or_else(|| std::env::var("LANG").ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "C".to_string());
    ansi_encoding_for_locale(&locale)
}

fn ansi_encoding_for_locale(locale: &str) -> &'static Encoding {
    let lower = locale.to_ascii_lowercase();
    let lang = lower
        .split(['_', '-', '.', '@'])
        .next()
        .unwrap_or_default();

    let label = match lang {
        "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk" | "ky" | "tt" | "mn" | "ba" | "tg" | "ab"
        | "os" | "cv" => "windows-1251",
        "pl" | "cs" | "sk" | "hu" | "sl" | "hr" | "bs" | "sq" => "windows-1250",
        "el" => "windows-1253",
        "tr" => "windows-1254",
        "he" | "iw" => "windows-1255",
        "ar" | "fa" | "ur" => "windows-1256",
        "et" | "lv" | "lt" => "windows-1257",
        "vi" => "windows-1258",
        "th" => "windows-874",
        "ja" => "shift_jis",
        "ko" => "euc-kr",
        "zh" => {
            if lower.contains("tw") || lower.contains("hk") || lower.contains("mo") {
                "big5"
            } else {
                "gbk"
            }
        }
        _ => "windows-1252",
    };

    Encoding::for_label(label.as_bytes()).unwrap_or(WINDOWS_1252)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap_lnk(flags: u32, body: &[u8]) -> Vec<u8> {
        let clsid = [
            0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x46,
        ];
        let mut data = Vec::new();
        data.extend_from_slice(&HEADER_SIZE.to_le_bytes());
        data.extend_from_slice(&clsid);
        data.extend_from_slice(&flags.to_le_bytes());
        data.extend_from_slice(&0x20u32.to_le_bytes());
        data.extend_from_slice(&[0u8; 24]);
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(data.len(), 76);
        data.extend_from_slice(body);
        data
    }

    fn ansi_cstr(text: &[u8]) -> Vec<u8> {
        let mut out = text.to_vec();
        out.push(0);
        out
    }

    fn utf16_cstr(text: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
        out
    }

    fn link_info(local_unicode: Option<&str>, local_ansi: Option<&[u8]>) -> Vec<u8> {
        let label = b"C:\\\0";
        let mut volume = Vec::new();
        volume.extend_from_slice(&((16 + label.len()) as u32).to_le_bytes());
        volume.extend_from_slice(&3u32.to_le_bytes());
        volume.extend_from_slice(&0x12345678u32.to_le_bytes());
        volume.extend_from_slice(&0x10u32.to_le_bytes());
        volume.extend_from_slice(label);

        let local_ansi_bytes =
            ansi_cstr(local_ansi.unwrap_or(b"C:\\Games\\????\\game.exe"));
        let suffix_ansi = [0u8];

        let header_size: u32 = if local_unicode.is_some() { 0x24 } else { 0x1C };
        let vol_off = header_size;
        let local_off = vol_off + volume.len() as u32;
        let common_off = 0u32;
        let suffix_off = local_off + local_ansi_bytes.len() as u32;

        if let Some(path) = local_unicode {
            let local_unicode_bytes = utf16_cstr(path);
            let suffix_unicode = [0u8, 0];
            let local_w_off = suffix_off + suffix_ansi.len() as u32;
            let suffix_w_off = local_w_off + local_unicode_bytes.len() as u32;
            let total = suffix_w_off + suffix_unicode.len() as u32;

            let mut li = Vec::new();
            for value in [
                total,
                header_size,
                LINK_INFO_VOLUME_ID_AND_LOCAL_BASE_PATH,
                vol_off,
                local_off,
                common_off,
                suffix_off,
                local_w_off,
                suffix_w_off,
            ] {
                li.extend_from_slice(&value.to_le_bytes());
            }
            li.extend_from_slice(&volume);
            li.extend_from_slice(&local_ansi_bytes);
            li.extend_from_slice(&suffix_ansi);
            li.extend_from_slice(&local_unicode_bytes);
            li.extend_from_slice(&suffix_unicode);
            assert_eq!(li.len(), total as usize);
            li
        } else {
            let total = suffix_off + suffix_ansi.len() as u32;
            let mut li = Vec::new();
            for value in [
                total,
                header_size,
                LINK_INFO_VOLUME_ID_AND_LOCAL_BASE_PATH,
                vol_off,
                local_off,
                common_off,
                suffix_off,
            ] {
                li.extend_from_slice(&value.to_le_bytes());
            }
            li.extend_from_slice(&volume);
            li.extend_from_slice(&local_ansi_bytes);
            li.extend_from_slice(&suffix_ansi);
            assert_eq!(li.len(), total as usize);
            li
        }
    }

    fn string_data(text: &str, unicode: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if unicode {
            out.extend_from_slice(&(text.encode_utf16().count() as u16).to_le_bytes());
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
        } else {
            out.extend_from_slice(&(text.as_bytes().len() as u16).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        out
    }

    #[test]
    fn parses_unicode_path_with_surrogate_pairs() {
        let path = "C:\\Games\\🎮 Игры 🕹️\\Готика.exe";
        let data = wrap_lnk(
            FLAG_HAS_LINK_INFO | FLAG_IS_UNICODE,
            &link_info(Some(path), None),
        );
        let info = parse_bytes(&data, None).unwrap();
        assert_eq!(info.path.as_deref(), Some(path));
        assert!(!info.ansi);
        assert_eq!(info.arguments, None);
    }

    #[test]
    fn parses_ansi_path_in_requested_encoding() {
        let text = "C:\\Games\\Готика 2\\Gothic2.exe";
        let mut bytes = Vec::new();
        // windows-1251 вручную: encoding_rs не имеет энкодера для legacy-меток
        // через encode (он возвращает UTF-8), поэтому берём таблицу байтов.
        for ch in text.chars() {
            if ch.is_ascii() {
                bytes.push(ch as u8);
            } else {
                bytes.push(match ch {
                    'Г' => 0xC3,
                    'о' => 0xEE,
                    'т' => 0xF2,
                    'и' => 0xE8,
                    'к' => 0xEA,
                    'а' => 0xE0,
                    other => panic!("нет байта для {other}"),
                });
            }
        }

        let data = wrap_lnk(FLAG_HAS_LINK_INFO, &link_info(None, Some(&bytes)));
        let info = parse_bytes(&data, Some("windows-1251")).unwrap();
        assert_eq!(info.path.as_deref(), Some(text));
        assert!(info.ansi);
    }

    #[test]
    fn accepts_valid_utf8_in_ansi_fields() {
        let text = "C:\\Games\\Готика 2\\Gothic2.exe";
        let data = wrap_lnk(
            FLAG_HAS_LINK_INFO,
            &link_info(None, Some(text.as_bytes())),
        );
        let info = parse_bytes(&data, None).unwrap();
        assert_eq!(info.path.as_deref(), Some(text));
        assert!(info.ansi);
    }

    #[test]
    fn parses_string_data_arguments_and_idlist() {
        let path = "C:\\Games\\Готика 2\\Готика.exe";
        let mut body = Vec::new();
        // IDList: один ItemID (4 байта) + терминатор 2 байта.
        let idlist = [4u16.to_le_bytes(), *b"ab", [0, 0]].concat();
        body.extend_from_slice(&(idlist.len() as u16).to_le_bytes());
        body.extend_from_slice(&idlist);
        body.extend_from_slice(&link_info(Some(path), None));
        body.extend_from_slice(&string_data("  -windowed", true));

        let data = wrap_lnk(
            FLAG_HAS_LINK_TARGET_ID_LIST | FLAG_HAS_LINK_INFO | FLAG_HAS_ARGUMENTS | FLAG_IS_UNICODE,
            &body,
        );
        let info = parse_bytes(&data, None).unwrap();
        assert_eq!(info.path.as_deref(), Some(path));
        assert_eq!(info.arguments.as_deref(), Some("  -windowed"));
    }

    fn utf16_bytes(text: &str, terminated: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        if terminated {
            out.extend_from_slice(&[0, 0]);
        }
        out
    }

    /// 32-байтный LinkInfo: Unicode local path читается уже в этом формате
    /// (как в liblnk), а Unicode common suffix — ещё нет.
    #[test]
    fn parses_unicode_local_path_in_32_byte_link_info() {
        let path = "C:\\Games\\Игра\\game.exe";
        let path_bytes = utf16_bytes(path, true);
        let header: u32 = 0x20;
        let total = header + path_bytes.len() as u32;
        let mut li = Vec::new();
        for value in [total, header, 1, 0, 0, 0, 0, header] {
            li.extend_from_slice(&value.to_le_bytes());
        }
        li.extend_from_slice(&path_bytes);

        let data = wrap_lnk(FLAG_HAS_LINK_INFO, &li);
        let info = parse_bytes(&data, None).unwrap();
        assert_eq!(info.path.as_deref(), Some(path));
        assert!(!info.ansi);
    }

    #[test]
    fn parses_unterminated_unicode_local_path() {
        let path = "C:\\Games\\Игра\\game.exe";
        let path_bytes = utf16_bytes(path, false);
        let header: u32 = 0x24;
        let total = header + path_bytes.len() as u32;
        let mut li = Vec::new();
        for value in [total, header, 1, 0, 0, 0, 0, header, 0] {
            li.extend_from_slice(&value.to_le_bytes());
        }
        li.extend_from_slice(&path_bytes);

        let data = wrap_lnk(FLAG_HAS_LINK_INFO, &li);
        let info = parse_bytes(&data, None).unwrap();
        assert_eq!(info.path.as_deref(), Some(path));
        assert!(!info.ansi);
    }

    #[test]
    fn parses_string_data_after_empty_link_info() {
        let mut body = 0u32.to_le_bytes().to_vec();
        body.extend_from_slice(&string_data(" -console", true));

        let data = wrap_lnk(
            FLAG_HAS_LINK_INFO | FLAG_HAS_ARGUMENTS | FLAG_IS_UNICODE,
            &body,
        );
        let info = parse_bytes(&data, None).unwrap();
        assert_eq!(info.path, None);
        assert_eq!(info.arguments.as_deref(), Some(" -console"));
    }

    #[test]
    fn truncates_string_data_at_first_nul() {
        let body = string_data("line-1\0tail", true);
        let data = wrap_lnk(FLAG_HAS_ARGUMENTS | FLAG_IS_UNICODE, &body);
        let info = parse_bytes(&data, None).unwrap();
        assert_eq!(info.arguments.as_deref(), Some("line-1"));
    }
}
