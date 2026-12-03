//! Хеши: md5 для совместимости с md5-file и sha256 для новых проверок.

use md5::{Digest as _, Md5};
use sha2::Sha256;
use std::io::Read;
use std::path::Path;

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
