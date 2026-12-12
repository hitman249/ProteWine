//! Кодировки: encoding_rs вместо iconv-lite.

use encoding_rs::{Encoding, UTF_16BE, UTF_16LE, UTF_8};

pub fn decode(bytes: &[u8], encoding: Option<&str>) -> String {
    if let Some(label) = encoding {
        if let Some(label_info) = Encoding::for_label(label.as_bytes()) {
            let (text, _, _) = label_info.decode(bytes);
            return text.into_owned();
        }
    }
    if is_utf16(bytes) {
        // Определяем порядок байтов по BOM; без BOM считаем little-endian,
        // как Windows-файлы, с которыми работает ProteWine.
        let (encoding, payload) = if bytes.starts_with(&[0xFF, 0xFE]) {
            (UTF_16LE, &bytes[2..])
        } else if bytes.starts_with(&[0xFE, 0xFF]) {
            (UTF_16BE, &bytes[2..])
        } else {
            (UTF_16LE, bytes)
        };
        let (text, _, _) = encoding.decode(payload);
        return text.into_owned();
    }
    let (text, _, _) = UTF_8.decode(bytes);
    text.into_owned()
}

pub fn encode(text: &str, encoding: Option<&str>) -> Vec<u8> {
    let Some(label) = encoding else {
        return text.as_bytes().to_vec();
    };
    let Some(label_info) = Encoding::for_label(label.as_bytes()) else {
        return text.as_bytes().to_vec();
    };
    let (bytes, _, _) = label_info.encode(text);
    bytes.into_owned()
}

/// UTF-16 определяется по BOM или по нулевым байтам в ASCII-тексте.
pub fn is_utf16(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    if bytes.len() < 4 {
        return false;
    }
    let sample = &bytes[..bytes.len().min(256)];
    let zeros_even = sample.iter().step_by(2).filter(|byte| **byte == 0).count();
    let zeros_odd = sample.iter().skip(1).step_by(2).filter(|byte| **byte == 0).count();
    let half = sample.len() / 2;
    zeros_even * 2 > half || zeros_odd * 2 > half
}

/// Разбивка текста на строки с той же семантикой, что у JS-регулярки
/// `/\n|\r\n?/`: разделителем считается `\n`, `\r\n` или одиночный `\r`.
/// Завершающий разделитель даёт пустую строку в конце, как `split` в JS.
pub fn split_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;

    while index < bytes.len() {
        match bytes[index] {
            b'\r' => {
                lines.push(&text[start..index]);
                index += if index + 1 < bytes.len() && bytes[index + 1] == b'\n' { 2 } else { 1 };
                start = index;
            }
            b'\n' => {
                lines.push(&text[start..index]);
                index += 1;
                start = index;
            }
            _ => index += 1,
        }
    }

    lines.push(&text[start..]);
    lines
}

pub fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub fn base64_decode(text: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(text.as_bytes())
        .unwrap_or_default()
}
