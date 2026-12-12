//! Хеши: md5 для совместимости с md5-file и sha256 для новых проверок.

use md5::{Digest as _, Md5};
use sha2::Sha256;
use std::io::Read;
use std::path::Path;

/// Быстрый 64-битный хеш содержимого файла для снапшота prefix.
///
/// MD5 здесь был лишним: снапшот сравнивает файлы между собой после игровой
/// операции, а не проверяет подпись. seahash в разы быстрее и даёт 64 бита:
/// вероятность коллизии между десятками тысяч файлов ≈ 5·10⁻¹⁰. Размер
/// остаётся рядом с хешем в строке снапшота, поэтому даже коллизия между
/// файлами разного размера не скрыла бы изменение.
pub fn fast_file(path: &str) -> anyhow::Result<u64> {
    use std::hash::Hasher as _;

    let mut hasher = seahash::SeaHasher::new();
    let mut reader = std::io::BufReader::with_capacity(256 * 1024, std::fs::File::open(Path::new(path))?);
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.write(&buffer[..read]);
    }
    Ok(hasher.finish())
}

pub fn md5_bytes(data: &[u8]) -> String {
    let mut hasher = Md5::new();
    hasher.update(data);
    hex(&hasher.finalize())
}

pub fn md5_file(path: &str) -> anyhow::Result<String> {
    let mut hasher = Md5::new();
    let mut reader = std::io::BufReader::new(std::fs::File::open(Path::new(path))?);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

pub fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex(&hasher.finalize())
}

pub fn sha256_file(path: &str) -> anyhow::Result<String> {
    let mut hasher = Sha256::new();
    let mut reader = std::io::BufReader::new(std::fs::File::open(Path::new(path))?);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
