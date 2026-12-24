//! Кодировки: encoding_rs вместо iconv-lite.

use encoding_rs::{Encoding, UTF_16BE, UTF_16LE, UTF_8};

pub fn decode(bytes: &[u8], encoding: Option<&str>) -> String {
    if let Some(label) = encoding {
        if let Some(label_info) = Encoding::for_label(label.trim().as_bytes()) {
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
    let normalized = label.trim().to_ascii_lowercase();

    // encoding_rs не умеет кодировать в UTF-16 (output_encoding для UTF-16 —
    // UTF-8), поэтому UTF-16 пишем вручную. Ярлык `utf-16` включает BOM, как
    // iconv-lite/TextEncoder-совместимые API; `utf-16le/be` — без BOM.
    match normalized.as_str() {
        "utf-16" | "utf16" => return encode_utf16(text, true, false),
        "utf-16le" | "utf16le" | "utf-16-le" => return encode_utf16(text, false, false),
        "utf-16be" | "utf16be" | "utf-16-be" => return encode_utf16(text, false, true),
        _ => {}
    }

    let Some(label_info) = Encoding::for_label(label.trim().as_bytes()) else {
        return text.as_bytes().to_vec();
    };
    if label_info == UTF_16LE {
        return encode_utf16(text, false, false);
    }
    if label_info == UTF_16BE {
        return encode_utf16(text, false, true);
    }
    let (bytes, _, _) = label_info.encode(text);
    bytes.into_owned()
}

fn encode_utf16(text: &str, with_bom: bool, big_endian: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() * 2 + usize::from(with_bom) * 2);
    if with_bom {
        if big_endian {
            bytes.extend_from_slice(&[0xFE, 0xFF]);
        } else {
            bytes.extend_from_slice(&[0xFF, 0xFE]);
        }
    }
    for unit in text.encode_utf16() {
        if big_endian {
            bytes.extend_from_slice(&unit.to_be_bytes());
        } else {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes
}

/// Строгая проверка UTF-8 (без замен невалидных последовательностей).
pub fn is_utf8(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok()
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


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_validation_and_cyrillic() {
        let text = "Готика 2 — 🎮 Игры";
        let bytes = text.as_bytes();
        assert!(is_utf8(bytes));
        assert_eq!(decode(bytes, None), text);
        assert_eq!(decode(bytes, Some("utf-8")), text);
        assert!(!is_utf8(&[0xD0, 0x93, 0xFF]));
    }

    #[test]
    fn utf16_encode_roundtrip() {
        let text = "Привет, Готика 🎮";
        let with_bom = encode(text, Some("utf-16"));
        assert_eq!(&with_bom[..2], &[0xFF, 0xFE]);
        assert_eq!(decode(&with_bom, Some("utf-16")), text);
        assert_eq!(decode(&with_bom, None), text);

        let le = encode(text, Some("utf-16le"));
        assert_ne!(&le[..2], &[0xFF, 0xFE]);
        assert_eq!(decode(&le, Some("utf-16le")), text);

        let be = encode(text, Some("utf-16be"));
        assert_eq!(decode(&be, Some("utf-16be")), text);
    }

    #[test]
    fn legacy_encode_still_works() {
        let bytes = encode("Привет", Some("windows-1251"));
        assert_eq!(bytes, vec![0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]);
        assert_eq!(decode(&bytes, Some("windows-1251")), "Привет");
    }

    #[test]
    fn utf8_bom_is_removed() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("Привет".as_bytes());
        assert_eq!(decode(&bytes, None), "Привет");
        assert_eq!(decode(&bytes, Some("utf-8")), "Привет");
    }
}
