//! SteamPipe: официальные Proton-сборки Valve напрямую с серверов Steam.
//!
//! Steam-клиент получает содержимое депо через CM (TCP + protobuf) и CDN.
//! Здесь реализован минимальный анонимный CM-сеанс: ChannelEncrypt
//! (RSA-OAEP + AES-CBC/HMAC), ClientLogon, PICS, ключ депо и код запроса
//! манифеста. Сами манифесты и чанки скачиваются обычным HTTP с CDN.
//!
//! Анонимный доступ Valve выдаёт только к публичным tool-приложениям
//! (Proton 6.3 и Proton Experimental). Остальные версии Proton (`ownersonly`)
//! требуют лицензию Steam-аккаунта, поэтому их нет в списке.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aes::Aes256;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use cbc::{Decryptor, Encryptor};
use cipher::block_padding::Pkcs7;
use cipher::generic_array::GenericArray;
use cipher::{BlockDecrypt, BlockEncrypt, BlockDecryptMut, BlockEncryptMut, KeyInit, KeyIvInit};
use crc32fast::Hasher as Crc32;
use hmac::{Hmac, KeyInit as HmacKeyInit, Mac};
use rsa::rand_core::{Infallible, TryCryptoRng, TryRng};
use rsa::{BoxedUint, Oaep, PublicKey};
use serde::Serialize;
use sha1::{Digest, Sha1};

use crate::progress::Progress;

/// Сколько CM-серверов пробуем, прежде чем сдаться.
const CM_ATTEMPTS: usize = 8;
/// Таймаут простоя TCP CM. Это граница мёртвого соединения, не логика.
const CM_TIMEOUT: Duration = Duration::from_secs(15);
/// Попытки скачать один манифест/чанк с разных CDN-хостов.
const CDN_ATTEMPTS: usize = 6;
/// Параллельные загрузки чанков: один чанк — один HTTP-запрос.
const CHUNK_WORKERS: usize = 8;
/// Версия протокола и клиента, которые принимает Valve.
const PROTOCOL_VERSION: u32 = 65580;
const CLIENT_PACKAGE_VERSION: u32 = 1561159470;
/// SteamID анонимного пользователя: universe Public (1), type AnonUser (10).
const ANON_STEAM_ID: u64 = 0x01a0_0000_0000_0000;

/// Публичный ключ вселенной Steam (RSA 1024, e=0x11).
const UNIVERSE_MODULUS: [u8; 128] = [
    0xdf, 0xec, 0x1a, 0xd6, 0x2c, 0x10, 0x66, 0x2c, 0x17, 0x35, 0x3a, 0x14, 0xb0, 0x7c, 0x59, 0x11,
    0x7f, 0x9d, 0xd3, 0xd8, 0x2b, 0x7a, 0xe3, 0xe0, 0x15, 0xcd, 0x19, 0x1e, 0x46, 0xe8, 0x7b, 0x87,
    0x74, 0xa2, 0x18, 0x46, 0x31, 0xa9, 0x03, 0x14, 0x79, 0x82, 0x8e, 0xe9, 0x45, 0xa2, 0x49, 0x12,
    0xa9, 0x23, 0x68, 0x73, 0x89, 0xcf, 0x69, 0xa1, 0xb1, 0x61, 0x46, 0xbd, 0xc1, 0xbe, 0xbf, 0xd6,
    0x01, 0x1b, 0xd8, 0x81, 0xd4, 0xdc, 0x90, 0xfb, 0xfe, 0x4f, 0x52, 0x73, 0x66, 0xcb, 0x95, 0x70,
    0xd7, 0xc5, 0x8e, 0xba, 0x1c, 0x7a, 0x33, 0x75, 0xa1, 0x62, 0x34, 0x46, 0xbb, 0x60, 0xb7, 0x80,
    0x68, 0xfa, 0x13, 0xa7, 0x7a, 0x8a, 0x37, 0x4b, 0x9e, 0xc6, 0xf4, 0x5d, 0x5f, 0x3a, 0x99, 0xf9,
    0x9e, 0xc4, 0x3a, 0xe9, 0x63, 0xa2, 0xbb, 0x88, 0x19, 0x28, 0xe0, 0xe7, 0x14, 0xc0, 0x42, 0x89,
];

/// Приложения, которые Valve отдаёт анонимному клиенту.
pub const ANONYMOUS_APPS: [u32; 2] = [1493710, 1580130];

/// Запись списка сборок для UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Build {
    pub app_id: u32,
    pub name: String,
    pub branch: String,
    pub build_id: u64,
    pub time_updated: u64,
    pub size: u64,
}

/// Строка appinfo, разобранная в дерево VDF.
#[derive(Debug, Clone)]
enum Vdf {
    Value(String),
    Section(BTreeMap<String, Vdf>),
}

impl Vdf {
    fn section(&self) -> Option<&BTreeMap<String, Vdf>> {
        match self {
            Self::Section(map) => Some(map),
            Self::Value(_) => None,
        }
    }

    fn value(&self) -> Option<&str> {
        match self {
            Self::Value(value) => Some(value),
            Self::Section(_) => None,
        }
    }
}

fn vdf_get<'a>(section: &'a BTreeMap<String, Vdf>, key: &str) -> Option<&'a Vdf> {
    section.get(key)
}

fn vdf_u64(section: &BTreeMap<String, Vdf>, key: &str) -> Option<u64> {
    vdf_get(section, key)?.value()?.parse::<u64>().ok()
}

fn vdf_str<'a>(section: &'a BTreeMap<String, Vdf>, key: &str) -> Option<&'a str> {
    vdf_get(section, key)?.value()
}

/// Разбор текстового VDF из PICS. Буфер заканчивается NUL, поэтому
/// терминатор отбрасывается до токенизации.
fn parse_vdf(text: &str) -> Result<BTreeMap<String, Vdf>> {
    let mut tokens = VdfTokens::new(text);
    let result = parse_vdf_section(&mut tokens)?;

    if tokens.next().is_some() {
        bail!("steam: trailing VDF tokens");
    }

    Ok(result)
}

struct VdfTokens<'a> {
    data: &'a [u8],
    pos: usize,
}

enum VdfToken {
    Str(String),
    Open,
    Close,
}

impl<'a> VdfTokens<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            data: text.as_bytes(),
            pos: 0,
        }
    }

    fn skip_space(&mut self) {
        loop {
            while self.pos < self.data.len() && self.data[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }

            if self.data.get(self.pos) == Some(&b'/') && self.data.get(self.pos + 1) == Some(&b'/') {
                self.pos += 2;
                while self.pos < self.data.len() && self.data[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }

            break;
        }
    }

    fn next(&mut self) -> Option<VdfToken> {
        self.skip_space();
        let byte = *self.data.get(self.pos)?;

        match byte {
            b'{' => {
                self.pos += 1;
                Some(VdfToken::Open)
            }
            b'}' => {
                self.pos += 1;
                Some(VdfToken::Close)
            }
            b'"' => {
                self.pos += 1;
                let mut value = String::new();
                while let Some(&current) = self.data.get(self.pos) {
                    self.pos += 1;
                    if current == b'\\' {
                        if let Some(&escaped) = self.data.get(self.pos) {
                            self.pos += 1;
                            value.push(escaped as char);
                        }
                        continue;
                    }
                    if current == b'"' {
                        break;
                    }
                    value.push(current as char);
                }
                Some(VdfToken::Str(value))
            }
            _ => {
                // Некоторые поля Valve пишет без кавычек. Читаем до пробела.
                let start = self.pos;
                while self.pos < self.data.len() && !self.data[self.pos].is_ascii_whitespace() {
                    self.pos += 1;
                }
                Some(VdfToken::Str(String::from_utf8_lossy(&self.data[start..self.pos]).into_owned()))
            }
        }
    }
}

fn parse_vdf_section(tokens: &mut VdfTokens<'_>) -> Result<BTreeMap<String, Vdf>> {
    let mut result = BTreeMap::new();

    loop {
        let Some(token) = tokens.next() else {
            return Ok(result);
        };

        match token {
            VdfToken::Close => return Ok(result),
            VdfToken::Open => bail!("steam: unexpected '{{' in VDF"),
            VdfToken::Str(key) => match tokens.next() {
                Some(VdfToken::Str(value)) => {
                    result.insert(key, Vdf::Value(value));
                }
                Some(VdfToken::Open) => {
                    let section = parse_vdf_section(tokens)?;
                    result.insert(key, Vdf::Section(section));
                }
                Some(VdfToken::Close) => bail!("steam: key {key:?} has no value"),
                None => bail!("steam: unterminated VDF key {key:?}"),
            },
        }
    }
}

// ───────────────────────────── protobuf ─────────────────────────────

struct ProtoWriter {
    data: Vec<u8>,
}

impl ProtoWriter {
    fn new() -> Self {
        Self { data: Vec::new() }
    }

    fn varint(&mut self, mut value: u64) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                self.data.push(byte);
                return;
            }
            self.data.push(byte | 0x80);
        }
    }

    fn tag(&mut self, field: u32, wire: u32) {
        self.varint(u64::from(field) << 3 | u64::from(wire));
    }

    fn u64(&mut self, field: u32, value: u64) {
        self.tag(field, 0);
        self.varint(value);
    }

    fn fixed64(&mut self, field: u32, value: u64) {
        self.tag(field, 1);
        self.data.extend_from_slice(&value.to_le_bytes());
    }

    fn bytes(&mut self, field: u32, value: &[u8]) {
        self.tag(field, 2);
        self.varint(value.len() as u64);
        self.data.extend_from_slice(value);
    }

    fn string(&mut self, field: u32, value: &str) {
        self.bytes(field, value.as_bytes());
    }

    fn message(&mut self, field: u32, message: &ProtoWriter) {
        self.bytes(field, &message.data);
    }
}

struct ProtoReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ProtoReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn done(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn varint(&mut self) -> Result<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *self.data.get(self.pos).ok_or_else(|| anyhow!("steam: truncated varint"))?;
            self.pos += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        bail!("steam: varint too long")
    }

    fn tag(&mut self) -> Result<(u32, u32)> {
        let key = self.varint()?;
        if key == 0 {
            bail!("steam: invalid protobuf tag");
        }
        Ok(((key >> 3) as u32, (key & 7) as u32))
    }

    fn fixed64(&mut self) -> Result<u64> {
        let end = self.pos + 8;
        let chunk = self.data.get(self.pos..end).ok_or_else(|| anyhow!("steam: truncated fixed64"))?;
        self.pos = end;
        Ok(u64::from_le_bytes(chunk.try_into().map_err(|_| anyhow!("steam: bad fixed64"))?))
    }

    fn fixed32(&mut self) -> Result<u32> {
        let end = self.pos + 4;
        let chunk = self.data.get(self.pos..end).ok_or_else(|| anyhow!("steam: truncated fixed32"))?;
        self.pos = end;
        Ok(u32::from_le_bytes(chunk.try_into().map_err(|_| anyhow!("steam: bad fixed32"))?))
    }

    fn bytes(&mut self) -> Result<&'a [u8]> {
        let length = self.varint()? as usize;
        let end = self.pos + length;
        let chunk = self.data.get(self.pos..end).ok_or_else(|| anyhow!("steam: truncated bytes"))?;
        self.pos = end;
        Ok(chunk)
    }

    fn string(&mut self) -> Result<String> {
        Ok(String::from_utf8_lossy(self.bytes()?).into_owned())
    }

    fn skip(&mut self, wire: u32) -> Result<()> {
        match wire {
            0 => {
                self.varint()?;
            }
            1 => {
                self.fixed64()?;
            }
            2 => {
                self.bytes()?;
            }
            5 => {
                self.fixed32()?;
            }
            other => bail!("steam: unsupported protobuf wire type {other}"),
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct ProtoHeader {
    steam_id: u64,
    session_id: u32,
    job_source: u64,
    job_target: u64,
    target_job_name: String,
    eresult: i32,
    error_message: String,
}

fn parse_proto_header(data: &[u8]) -> Result<ProtoHeader> {
    let mut result = ProtoHeader::default();
    let mut reader = ProtoReader::new(data);

    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (1, 1) => result.steam_id = reader.fixed64()?,
            (2, 0) => result.session_id = reader.varint()? as u32,
            (10, 1) => result.job_source = reader.fixed64()?,
            (11, 1) => result.job_target = reader.fixed64()?,
            (12, 2) => result.target_job_name = reader.string()?,
            (13, 0) => result.eresult = reader.varint()? as i32,
            (14, 2) => result.error_message = reader.string()?,
            _ => reader.skip(wire)?,
        }
    }

    Ok(result)
}

fn encode_proto_header(
    steam_id: u64,
    session_id: u32,
    job_source: Option<u64>,
    target_job_name: Option<&str>,
) -> Vec<u8> {
    let mut writer = ProtoWriter::new();

    if steam_id != 0 {
        writer.fixed64(1, steam_id);
    }
    if session_id != 0 {
        writer.u64(2, u64::from(session_id));
    }
    if let Some(job) = job_source {
        writer.fixed64(10, job);
    }
    if let Some(name) = target_job_name {
        writer.string(12, name);
    }

    writer.data
}

// ───────────────────────────── AES / RSA ─────────────────────────────

/// Системный RNG в терминах rand_core 0.10, который ожидает rsa.
struct SysRng;

impl TryRng for SysRng {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut bytes = [0u8; 4];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut bytes = [0u8; 8];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
        getrandom::fill(dest).expect("steam: OS RNG unavailable");
        Ok(())
    }
}

impl TryCryptoRng for SysRng {}

fn random_bytes(length: usize) -> Vec<u8> {
    let mut result = vec![0u8; length];
    SysRng.try_fill_bytes(&mut result).expect("steam: OS RNG unavailable");
    result
}

fn aes_ecb_block(key: &[u8], block: &mut [u8; 16], encrypt: bool) -> Result<()> {
    let cipher = Aes256::new_from_slice(key).map_err(|error| anyhow!("steam: AES key: {error}"))?;
    let mut value = GenericArray::clone_from_slice(block);

    if encrypt {
        cipher.encrypt_block(&mut value);
    } else {
        cipher.decrypt_block(&mut value);
    }

    block.copy_from_slice(&value);
    Ok(())
}

fn aes_cbc_encrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let encryptor = Encryptor::<Aes256>::new_from_slices(key, iv)
        .map_err(|error| anyhow!("steam: AES-CBC init: {error}"))?;
    Ok(encryptor.encrypt_padded_vec_mut::<Pkcs7>(data))
}

fn aes_cbc_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let decryptor = Decryptor::<Aes256>::new_from_slices(key, iv)
        .map_err(|error| anyhow!("steam: AES-CBC init: {error}"))?;
    decryptor
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|error| anyhow!("steam: AES-CBC decrypt: {error}"))
}

fn encrypt_packet(key: &[u8], hmac_secret: Option<&[u8]>, message: &[u8]) -> Result<Vec<u8>> {
    let iv: [u8; 16] = if let Some(secret) = hmac_secret {
        let mut prefix = [0u8; 3];
        prefix.copy_from_slice(&random_bytes(3));

        let mut mac = <Hmac<Sha1> as HmacKeyInit>::new_from_slice(secret)
            .map_err(|error| anyhow!("steam: HMAC init: {error}"))?;
        mac.update(&prefix);
        mac.update(message);
        let tag = mac.finalize().into_bytes();

        let mut iv = [0u8; 16];
        iv[..13].copy_from_slice(&tag[..13]);
        iv[13..].copy_from_slice(&prefix);
        iv
    } else {
        let mut iv = [0u8; 16];
        iv.copy_from_slice(&random_bytes(16));
        iv
    };

    let mut encrypted_iv = iv;
    aes_ecb_block(key, &mut encrypted_iv, true)?;
    let payload = aes_cbc_encrypt(key, &iv, message)?;

    let mut result = Vec::with_capacity(16 + payload.len());
    result.extend_from_slice(&encrypted_iv);
    result.extend_from_slice(&payload);
    Ok(result)
}

fn decrypt_packet(key: &[u8], hmac_secret: Option<&[u8]>, packet: &[u8]) -> Result<Vec<u8>> {
    if packet.len() < 32 || packet.len() % 16 != 0 {
        bail!("steam: malformed encrypted CM packet");
    }

    let mut iv: [u8; 16] = packet[..16]
        .try_into()
        .map_err(|_| anyhow!("steam: bad CM IV"))?;
    aes_ecb_block(key, &mut iv, false)?;

    let message = aes_cbc_decrypt(key, &iv, &packet[16..])?;

    if let Some(secret) = hmac_secret {
        let mut mac = <Hmac<Sha1> as HmacKeyInit>::new_from_slice(secret)
            .map_err(|error| anyhow!("steam: HMAC init: {error}"))?;
        mac.update(&iv[13..]);
        mac.update(&message);
        let tag = mac.finalize().into_bytes();

        if tag[..13] != iv[..13] {
            bail!("steam: CM packet HMAC mismatch");
        }
    }

    Ok(message)
}

fn rsa_encrypt(data: &[u8]) -> Result<Vec<u8>> {
    let modulus = BoxedUint::from_be_slice(&UNIVERSE_MODULUS, 2048)
        .map_err(|error| anyhow!("steam: RSA modulus: {error}"))?;
    let exponent = BoxedUint::from_be_slice(&[0x11], 32)
        .map_err(|error| anyhow!("steam: RSA exponent: {error}"))?;
    let key = PublicKey::new(modulus, exponent)
        .map_err(|error| anyhow!("steam: RSA key: {error}"))?;
    let mut rng = SysRng;

    key.encrypt(&mut rng, Oaep::<Sha1>::new(), data)
        .map_err(|error| anyhow!("steam: RSA-OAEP encrypt: {error}"))
}

fn crc32(data: &[u8]) -> u32 {
    let mut hasher = Crc32::new();
    hasher.update(data);
    hasher.finalize()
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02x}")).collect()
}


fn sha1_bytes(data: &[u8]) -> Vec<u8> {
    Sha1::digest(data).to_vec()
}

// ───────────────────────────── CM protocol ─────────────────────────────

enum EMsg {
    Multi = 1,
    ServiceMethodResponse = 147,
    ServiceMethodCallFromClient = 151,
    ClientLogOnResponse = 751,
    ChannelEncryptRequest = 1303,
    ChannelEncryptResponse = 1304,
    ChannelEncryptResult = 1305,
    ClientGetDepotDecryptionKey = 5438,
    ClientGetDepotDecryptionKeyResponse = 5439,
    ClientLogon = 5514,
    ClientPICSProductInfoRequest = 8903,
    ClientPICSProductInfoResponse = 8904,
}

struct CmMessage {
    emsg: u32,
    header: ProtoHeader,
    body: Vec<u8>,
    proto: bool,
}

impl CmMessage {
    fn eresult(&self) -> i32 {
        if self.header.eresult != 0 {
            self.header.eresult
        } else if self.proto {
            parse_eresult(&self.body).unwrap_or(2)
        } else {
            2
        }
    }
}

/// `eresult` protobuf-поля: первое поле в ответах почти всегда результат.
fn parse_eresult(body: &[u8]) -> Option<i32> {
    let mut reader = ProtoReader::new(body);
    let mut result = None;

    while !reader.done() {
        let (field, wire) = reader.tag().ok()?;
        match (field, wire) {
            (1, 0) => result = Some(reader.varint().ok()? as i32),
            _ => reader.skip(wire).ok()?,
        }
    }

    result
}

struct CmSession {
    stream: TcpStream,
    key: Vec<u8>,
    hmac: Option<Vec<u8>>,
    steam_id: u64,
    session_id: u32,
    next_job: u64,
}

impl CmSession {
    fn send_raw(&mut self, message: &[u8]) -> Result<()> {
        let encrypted = if self.key.is_empty() {
            message.to_vec()
        } else {
            encrypt_packet(&self.key, self.hmac.as_deref(), message)?
        };

        let mut packet = Vec::with_capacity(8 + encrypted.len());
        packet.extend_from_slice(&(encrypted.len() as u32).to_le_bytes());
        packet.extend_from_slice(b"VT01");
        packet.extend_from_slice(&encrypted);
        self.stream
            .write_all(&packet)
            .context("steam: CM write failed")?;
        self.stream.flush().ok();
        Ok(())
    }

    fn send_proto(
        &mut self,
        emsg: u32,
        body: &[u8],
        job_source: Option<u64>,
        target_job_name: Option<&str>,
    ) -> Result<()> {
        let header = encode_proto_header(self.steam_id, self.session_id, job_source, target_job_name);
        let mut message = Vec::with_capacity(8 + header.len() + body.len());
        message.extend_from_slice(&(emsg | 0x8000_0000).to_le_bytes());
        message.extend_from_slice(&(header.len() as u32).to_le_bytes());
        message.extend_from_slice(&header);
        message.extend_from_slice(body);
        self.send_raw(&message)
    }

    fn send_struct(&mut self, emsg: u32, body: &[u8]) -> Result<()> {
        let mut message = Vec::with_capacity(16 + body.len());
        message.extend_from_slice(&emsg.to_le_bytes());
        message.extend_from_slice(&(-1i64).to_le_bytes());
        message.extend_from_slice(&(-1i64).to_le_bytes());
        message.extend_from_slice(body);
        self.send_raw(&message)
    }

    fn next_job(&mut self) -> u64 {
        self.next_job = (self.next_job + 1) % 10_000;
        if self.next_job == 0 {
            self.next_job = 1;
        }
        self.next_job
    }

    fn read_raw(&mut self) -> Result<Vec<u8>> {
        let mut frame = [0u8; 8];
        self.stream
            .read_exact(&mut frame)
            .context("steam: CM read failed")?;

        if &frame[4..] != b"VT01" {
            bail!("steam: bad CM packet magic");
        }

        let length = u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize;
        if length == 0 || length > 64 * 1024 * 1024 {
            bail!("steam: implausible CM packet length {length}");
        }

        let mut payload = vec![0u8; length];
        self.stream
            .read_exact(&mut payload)
            .context("steam: CM payload read failed")?;

        if self.key.is_empty() {
            return Ok(payload);
        }

        decrypt_packet(&self.key, self.hmac.as_deref(), &payload)
    }

    /// Разобрать один CM packet; Multi разворачивается в набор вложенных
    /// сообщений. Вложенные сообщения уже расшифрованы внешним пакетом.
    fn read_messages(&mut self) -> Result<Vec<CmMessage>> {
        let raw = self.read_raw()?;
        let mut result = Vec::new();
        parse_message(&raw, true, &mut result)?;
        Ok(result)
    }

    fn read_until(
        &mut self,
        mut predicate: impl FnMut(&CmMessage) -> bool,
    ) -> Result<CmMessage> {
        let started = Instant::now();

        loop {
            if started.elapsed() > Duration::from_secs(60) {
                bail!("steam: CM response timeout");
            }

            for message in self.read_messages()? {
                if predicate(&message) {
                    return Ok(message);
                }
            }
        }
    }

    fn product_info(&mut self, apps: &[u32]) -> Result<Vec<PicsApp>> {
        let job = self.next_job();
        let mut body = ProtoWriter::new();

        for app_id in apps {
            let mut app = ProtoWriter::new();
            app.u64(1, u64::from(*app_id));
            body.message(2, &app);
        }
        body.u64(5, 1); // supports_package_tokens

        self.send_proto(EMsg::ClientPICSProductInfoRequest as u32, &body.data, Some(job), None)?;

        let mut result = Vec::new();

        loop {
            let message = self.read_until(|message| {
                message.emsg == EMsg::ClientPICSProductInfoResponse as u32
                    && message.header.job_target == job
            })?;

            // Для PICS Valve не пишет eresult при успехе; ошибки видны по
            // пустому буферу приложения и missing_token.
            let (apps, pending) = parse_pics_response(&message.body)?;
            result.extend(apps);

            if !pending {
                break;
            }
        }

        Ok(result)
    }

    fn depot_key(&mut self, app_id: u32, depot_id: u32) -> Result<Vec<u8>> {
        let job = self.next_job();
        let mut body = ProtoWriter::new();
        body.u64(1, u64::from(depot_id));
        body.u64(2, u64::from(app_id));

        self.send_proto(EMsg::ClientGetDepotDecryptionKey as u32, &body.data, Some(job), None)?;

        let message = self.read_until(|message| {
            message.emsg == EMsg::ClientGetDepotDecryptionKeyResponse as u32
                && message.header.job_target == job
        })?;

        if message.eresult() != 1 {
            bail!("steam: depot {depot_id} key access denied (eresult {})", message.eresult());
        }

        let mut reader = ProtoReader::new(&message.body);
        let mut key = Vec::new();

        while !reader.done() {
            let (field, wire) = reader.tag()?;
            match (field, wire) {
                (3, 2) => key = reader.bytes()?.to_vec(),
                _ => reader.skip(wire)?,
            }
        }

        if key.len() != 32 {
            bail!("steam: depot {depot_id} returned malformed key");
        }

        Ok(key)
    }

    fn manifest_request_code(
        &mut self,
        app_id: u32,
        depot_id: u32,
        manifest_id: u64,
        branch: &str,
    ) -> Result<u64> {
        let job = self.next_job();
        let mut body = ProtoWriter::new();
        body.u64(1, u64::from(app_id));
        body.u64(2, u64::from(depot_id));
        body.u64(3, manifest_id);
        if branch != "public" {
            body.string(4, branch);
        }

        self.send_proto(
            EMsg::ServiceMethodCallFromClient as u32,
            &body.data,
            Some(job),
            Some("ContentServerDirectory.GetManifestRequestCode#1"),
        )?;

        let message = self.read_until(|message| {
            message.emsg == EMsg::ServiceMethodResponse as u32 && message.header.job_target == job
        })?;

        if message.eresult() != 1 {
            bail!(
                "steam: manifest code failed for depot {depot_id} (eresult {}, {})",
                message.eresult(),
                message.header.error_message
            );
        }

        let mut reader = ProtoReader::new(&message.body);
        let mut result = None;

        while !reader.done() {
            let (field, wire) = reader.tag()?;
            match (field, wire) {
                (1, 0) => result = Some(reader.varint()?),
                _ => reader.skip(wire)?,
            }
        }

        result.ok_or_else(|| anyhow!("steam: empty manifest code for depot {depot_id}"))
    }
}

fn parse_message(data: &[u8], encrypted: bool, result: &mut Vec<CmMessage>) -> Result<()> {
    if data.len() < 4 {
        bail!("steam: truncated CM message");
    }

    let raw_emsg = u32::from_le_bytes(data[..4].try_into().unwrap());
    let proto = raw_emsg & 0x8000_0000 != 0;
    let emsg = raw_emsg & 0x7fff_ffff;

    let (header, body) = if proto {
        if data.len() < 8 {
            bail!("steam: truncated protobuf header");
        }
        let header_len = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let end = 8 + header_len;
        let header_bytes = data.get(8..end).ok_or_else(|| anyhow!("steam: truncated CM header"))?;
        let header = parse_proto_header(header_bytes)?;
        (header, data.get(end..).unwrap_or_default().to_vec())
    } else {
        if data.len() < 20 {
            bail!("steam: truncated CM struct header");
        }
        (
            ProtoHeader::default(),
            data[20..].to_vec(),
        )
    };

    if emsg == EMsg::Multi as u32 {
        let mut reader = ProtoReader::new(&body);
        let mut unzipped = 0u64;
        let mut payload = Vec::new();

        while !reader.done() {
            let (field, wire) = reader.tag()?;
            match (field, wire) {
                (1, 0) => unzipped = reader.varint()?,
                (2, 2) => payload = reader.bytes()?.to_vec(),
                _ => reader.skip(wire)?,
            }
        }

        let data = if unzipped > 0 {
            let mut decoder = flate2::read::GzDecoder::new(Cursor::new(payload));
            let mut decoded = Vec::new();
            decoder.read_to_end(&mut decoded)?;
            decoded
        } else {
            payload
        };

        let mut pos = 0;
        while pos + 4 <= data.len() {
            let length = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
            let end = pos + length;
            if end > data.len() {
                bail!("steam: truncated Multi packet");
            }
            parse_message(&data[pos..end], false, result)?;
            pos = end;
        }

        return Ok(());
    }

    let _ = encrypted;
    result.push(CmMessage {
        emsg,
        header,
        body,
        proto,
    });
    Ok(())
}

#[derive(Debug, Clone)]
struct PicsApp {
    app_id: u32,
    missing_token: bool,
    buffer: String,
}

fn parse_pics_response(body: &[u8]) -> Result<(Vec<PicsApp>, bool)> {
    let mut apps = Vec::new();
    let mut pending = false;
    let mut reader = ProtoReader::new(body);

    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (1, 2) => {
                let app_bytes = reader.bytes()?;
                apps.push(parse_pics_app(app_bytes)?);
            }
            (6, 0) => pending = reader.varint()? != 0,
            _ => reader.skip(wire)?,
        }
    }

    Ok((apps, pending))
}

fn parse_pics_app(data: &[u8]) -> Result<PicsApp> {
    let mut result = PicsApp {
        app_id: 0,
        missing_token: false,
        buffer: String::new(),
    };
    let mut reader = ProtoReader::new(data);

    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (1, 0) => result.app_id = reader.varint()? as u32,
            (3, 0) => result.missing_token = reader.varint()? != 0,
            (5, 2) => {
                let buffer = reader.bytes()?;
                result.buffer = String::from_utf8_lossy(buffer).into_owned();
            }
            _ => reader.skip(wire)?,
        }
    }

    Ok(result)
}

fn open_session() -> Result<CmSession> {
    let servers = cm_servers()?;
    let mut last_error = None;

    for address in servers.into_iter().take(CM_ATTEMPTS) {
        match open_session_at(address) {
            Ok(session) => return Ok(session),
            Err(error) => {
                log::warn!("steam: CM {address} failed: {error:#}");
                last_error = Some(error);
            }
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow!("steam: no CM servers available")))
}

fn open_session_at(address: SocketAddr) -> Result<CmSession> {
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(10))
        .with_context(|| format!("steam: connect to CM {address}"))?;
    stream.set_read_timeout(Some(CM_TIMEOUT))?;
    stream.set_write_timeout(Some(CM_TIMEOUT))?;

    let mut session = CmSession {
        stream,
        key: Vec::new(),
        hmac: None,
        steam_id: 0,
        session_id: 0,
        next_job: 0,
    };

    let request = session.read_until(|message| message.emsg == EMsg::ChannelEncryptRequest as u32)?;

    if request.body.len() < 8 {
        bail!("steam: malformed ChannelEncryptRequest");
    }

    let protocol_version = u32::from_le_bytes(request.body[..4].try_into().unwrap());
    let universe = u32::from_le_bytes(request.body[4..8].try_into().unwrap());
    let challenge = request.body.get(8..).unwrap_or_default();

    if protocol_version != 1 || universe != 1 {
        bail!("steam: unsupported ChannelEncryptRequest ({protocol_version}, {universe})");
    }

    let session_key = random_bytes(32);
    let mut payload = session_key.clone();
    payload.extend_from_slice(challenge);
    let encrypted_key = rsa_encrypt(&payload)?;

    if encrypted_key.len() != 128 {
        bail!("steam: RSA response has unexpected length");
    }

    let mut response = Vec::with_capacity(144);
    response.extend_from_slice(&1u32.to_le_bytes());
    response.extend_from_slice(&128u32.to_le_bytes());
    response.extend_from_slice(&encrypted_key);
    response.extend_from_slice(&crc32(&encrypted_key).to_le_bytes());
    response.extend_from_slice(&0u32.to_le_bytes());
    session.send_struct(EMsg::ChannelEncryptResponse as u32, &response)?;

    let result = session.read_until(|message| message.emsg == EMsg::ChannelEncryptResult as u32)?;
    let eresult = result
        .body
        .get(..4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
        .unwrap_or(2);

    if eresult != 1 {
        bail!("steam: ChannelEncryptResult eresult {eresult}");
    }

    session.hmac = if challenge.is_empty() {
        None
    } else {
        Some(session_key[..16].to_vec())
    };
    session.key = session_key;

    let mut logon = ProtoWriter::new();
    logon.u64(1, u64::from(PROTOCOL_VERSION));
    logon.u64(5, u64::from(CLIENT_PACKAGE_VERSION));

    session.steam_id = ANON_STEAM_ID;
    session.send_proto(EMsg::ClientLogon as u32, &logon.data, None, None)?;

    let response = session.read_until(|message| message.emsg == EMsg::ClientLogOnResponse as u32)?;

    if response.eresult() != 1 {
        bail!(
            "steam: anonymous logon failed (eresult {}, {})",
            response.eresult(),
            response.header.error_message
        );
    }

    session.session_id = response.header.session_id;
    session.steam_id = response.header.steam_id;

    Ok(session)
}

fn cm_servers() -> Result<Vec<SocketAddr>> {
    let agent = http_agent()?;
    let body = http_get_string(
        &agent,
        "https://api.steampowered.com/ISteamDirectory/GetCMList/v1/?cellid=0&maxcount=20",
    )?;
    let json: serde_json::Value = serde_json::from_str(&body).context("steam: bad CM list JSON")?;
    let mut addresses = Vec::new();

    if let Some(list) = json
        .get("response")
        .and_then(|response| response.get("serverlist"))
        .and_then(|list| list.as_array())
    {
        for entry in list {
            let Some(value) = entry.as_str() else { continue };
            if let Ok(address) = value.parse::<SocketAddr>() {
                addresses.push(address);
            }
        }
    }

    if addresses.is_empty() {
        // Резервный адрес: Valve всегда держит этот DNS-алиас.
        addresses.push("162.254.197.54:27017".parse().unwrap());
        use std::net::ToSocketAddrs;
        if let Ok(resolved) = ("cm0.steampowered.com", 27017u16).to_socket_addrs() {
            addresses.extend(resolved);
        }
    }

    addresses.sort();
    addresses.dedup();
    Ok(addresses)
}

// ───────────────────────────── HTTP / CDN ─────────────────────────────

fn http_agent() -> Result<ureq::Agent> {
    Ok(ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .build())
}

fn http_get_bytes(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>> {
    match agent.get(url).call() {
        Ok(response) => {
            let mut bytes = Vec::new();
            response
                .into_reader()
                .read_to_end(&mut bytes)
                .with_context(|| format!("steam: read {url}"))?;
            Ok(bytes)
        }
        Err(ureq::Error::Status(code, response)) => {
            let text = response.into_string().unwrap_or_default();
            bail!("steam: HTTP {code} for {url}: {}", text.chars().take(120).collect::<String>())
        }
        Err(error) => bail!("steam: HTTP failure for {url}: {error}"),
    }
}

fn http_get_string(agent: &ureq::Agent, url: &str) -> Result<String> {
    let bytes = http_get_bytes(agent, url)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(Debug, Clone)]
struct CdnHost {
    scheme: &'static str,
    host: String,
}

fn cdn_hosts() -> Vec<CdnHost> {
    let fallback = [
        ("https", "steampipe.akamaized.net"),
        ("https", "fastly.cdn.steampipe.steamcontent.com"),
        ("http", "edgenext.cdn.steampipe.steamcontent.com"),
    ];

    let mut result = Vec::new();
    if let Ok(agent) = http_agent()
        && let Ok(body) = http_get_string(
            &agent,
            "https://api.steampowered.com/IContentServerDirectoryService/GetServersForSteamPipe/v1/?cell_id=0&max_servers=10",
        )
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&body)
        && let Some(servers) = json
            .get("response")
            .and_then(|response| response.get("servers"))
            .and_then(|servers| servers.as_array())
    {
        for server in servers {
            let Some(host) = server.get("host").and_then(|host| host.as_str()) else {
                continue;
            };
            let scheme = if server.get("https_support").and_then(|value| value.as_str()) == Some("mandatory") {
                "https"
            } else {
                "http"
            };
            result.push(CdnHost { scheme, host: host.to_string() });
        }
    }

    for (scheme, host) in fallback {
        result.push(CdnHost { scheme, host: host.to_string() });
    }

    result.dedup_by(|left, right| left.host == right.host);
    result
}

fn download_manifest(
    agent: &ureq::Agent,
    hosts: &[CdnHost],
    depot_id: u32,
    manifest_id: u64,
    request_code: u64,
) -> Result<Vec<u8>> {
    let mut last_error = None;

    for host in hosts.iter().take(CDN_ATTEMPTS) {
        let url = format!(
            "{}://{}/depot/{}/manifest/{}/5/{}",
            host.scheme, host.host, depot_id, manifest_id, request_code
        );
        match http_get_bytes(agent, &url) {
            Ok(bytes) => return Ok(bytes),
            Err(error) => last_error = Some(error),
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow!("steam: no CDN for depot {depot_id}")))
}

fn download_chunk(
    agent: &ureq::Agent,
    hosts: &[CdnHost],
    depot_id: u32,
    sha: &str,
    dest: &Path,
) -> Result<()> {
    let mut last_error = None;

    for host in hosts.iter().take(CDN_ATTEMPTS) {
        let url = format!("{}://{}/depot/{}/chunk/{}", host.scheme, host.host, depot_id, sha);
        match http_get_bytes(agent, &url) {
            Ok(bytes) => {
                let mut file = File::create(dest)
                    .with_context(|| format!("steam: create chunk cache {}", dest.display()))?;
                file.write_all(&bytes)?;
                return Ok(());
            }
            Err(error) => last_error = Some(error),
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow!("steam: chunk {sha} unavailable")))
}

// ───────────────────────────── manifests ─────────────────────────────

#[derive(Debug, Clone)]
struct Chunk {
    sha: Vec<u8>,
    offset: u64,
    cb_original: u32,
    cb_compressed: u32,
}

#[derive(Debug, Clone)]
struct FileMapping {
    filename: String,
    size: u64,
    flags: u32,
    chunks: Vec<Chunk>,
    linktarget: String,
}

#[derive(Debug, Clone)]
struct Manifest {
    depot_id: u32,
    files: Vec<FileMapping>,
}

const MANIFEST_PAYLOAD_MAGIC: u32 = 0x71f617d0;
const MANIFEST_METADATA_MAGIC: u32 = 0x1f4812be;
const MANIFEST_SIGNATURE_MAGIC: u32 = 0x1b81b817;
const MANIFEST_END_MAGIC: u32 = 0x32c415ab;

fn decode_manifest(data: &[u8], depot_key: &[u8]) -> Result<Manifest> {
    let mut payload = data.to_vec();

    // Valve может отдать манифест zip-архивом с одним файлом.
    if payload.starts_with(b"PK\x03\x04") {
        let mut archive = zip::ZipArchive::new(Cursor::new(payload))
            .context("steam: manifest zip is malformed")?;
        let mut first = archive
            .by_index(0)
            .context("steam: manifest zip is empty")?;
        let mut decoded = Vec::new();
        first.read_to_end(&mut decoded)?;
        payload = decoded;
    }

    let mut pos = 0;
    let magic = read_u32(&payload, &mut pos)?;
    if magic != MANIFEST_PAYLOAD_MAGIC {
        bail!("steam: manifest payload magic mismatch");
    }
    let payload_len = read_u32(&payload, &mut pos)? as usize;
    let payload_bytes = payload
        .get(pos..pos + payload_len)
        .ok_or_else(|| anyhow!("steam: truncated manifest payload"))?;
    pos += payload_len;
    let mut files = parse_manifest_payload(payload_bytes, depot_key)?;

    let magic = read_u32(&payload, &mut pos)?;
    if magic != MANIFEST_METADATA_MAGIC {
        bail!("steam: manifest metadata magic mismatch");
    }
    let metadata_len = read_u32(&payload, &mut pos)? as usize;
    let metadata_bytes = payload
        .get(pos..pos + metadata_len)
        .ok_or_else(|| anyhow!("steam: truncated manifest metadata"))?;
    pos += metadata_len;
    let (depot_id, filenames_encrypted) = parse_manifest_metadata(metadata_bytes)?;

    let magic = read_u32(&payload, &mut pos)?;
    if magic != MANIFEST_SIGNATURE_MAGIC {
        bail!("steam: manifest signature magic mismatch");
    }
    let signature_len = read_u32(&payload, &mut pos)? as usize;
    pos += signature_len;
    let magic = read_u32(&payload, &mut pos)?;
    if magic != MANIFEST_END_MAGIC {
        bail!("steam: manifest end magic mismatch");
    }

    if filenames_encrypted {
        for file in &mut files {
            file.filename = decrypt_manifest_name(&file.filename, depot_key)?;
            if !file.linktarget.is_empty() {
                file.linktarget = decrypt_manifest_name(&file.linktarget, depot_key)?;
            }
        }
    }

    Ok(Manifest { depot_id, files })
}

fn read_u32(data: &[u8], pos: &mut usize) -> Result<u32> {
    let end = *pos + 4;
    let bytes = data.get(*pos..end).ok_or_else(|| anyhow!("steam: truncated manifest"))?;
    *pos = end;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

fn decrypt_manifest_name(value: &str, key: &[u8]) -> Result<String> {
    // Valve дописывает `\n`/NUL в base64-строку имени; декодер принимает
    // только символы алфавита, остальные (переносы, терминаторы) отбрасываем.
    let cleaned: String = value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '='))
        .collect();
    let encrypted = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .map_err(|error| anyhow!("steam: manifest name base64: {error}"))?;
    let decrypted = aes_cbc_decrypt(key, &decrypt_iv(key, &encrypted)?, &encrypted[16..])?;
    Ok(String::from_utf8_lossy(&decrypted).into_owned())
}

fn decrypt_iv(key: &[u8], data: &[u8]) -> Result<[u8; 16]> {
    let mut iv: [u8; 16] = data
        .get(..16)
        .ok_or_else(|| anyhow!("steam: manifest name has no IV"))?
        .try_into()
        .map_err(|_| anyhow!("steam: bad manifest name IV"))?;
    aes_ecb_block(key, &mut iv, false)?;
    Ok(iv)
}

fn parse_manifest_payload(data: &[u8], depot_key: &[u8]) -> Result<Vec<FileMapping>> {
    let mut files = Vec::new();
    let mut reader = ProtoReader::new(data);

    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (1, 2) => files.push(parse_file_mapping(reader.bytes()?, depot_key)?),
            _ => reader.skip(wire)?,
        }
    }

    Ok(files)
}

fn parse_file_mapping(data: &[u8], _depot_key: &[u8]) -> Result<FileMapping> {
    let mut result = FileMapping {
        filename: String::new(),
        size: 0,
        flags: 0,
        chunks: Vec::new(),
        linktarget: String::new(),
    };
    let mut reader = ProtoReader::new(data);

    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (1, 2) => result.filename = reader.string()?,
            (2, 0) => result.size = reader.varint()?,
            (3, 0) => result.flags = reader.varint()? as u32,
            (6, 2) => result.chunks.push(parse_chunk(reader.bytes()?)?),
            (7, 2) => result.linktarget = reader.string()?,
            _ => reader.skip(wire)?,
        }
    }

    result.chunks.sort_by_key(|chunk| chunk.offset);
    Ok(result)
}

fn parse_chunk(data: &[u8]) -> Result<Chunk> {
    let mut result = Chunk {
        sha: Vec::new(),
        offset: 0,
        cb_original: 0,
        cb_compressed: 0,
    };
    let mut reader = ProtoReader::new(data);

    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (1, 2) => result.sha = reader.bytes()?.to_vec(),
            (3, 0) => result.offset = reader.varint()?,
            (4, 0) => result.cb_original = reader.varint()? as u32,
            (5, 0) => result.cb_compressed = reader.varint()? as u32,
            _ => reader.skip(wire)?,
        }
    }

    if result.sha.is_empty() {
        bail!("steam: chunk without SHA");
    }

    Ok(result)
}

fn parse_manifest_metadata(data: &[u8]) -> Result<(u32, bool)> {
    let mut depot_id = 0;
    let mut encrypted = false;
    let mut reader = ProtoReader::new(data);

    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (1, 0) => depot_id = reader.varint()? as u32,
            (4, 0) => encrypted = reader.varint()? != 0,
            _ => reader.skip(wire)?,
        }
    }

    Ok((depot_id, encrypted))
}

/// Steam чанк после AES: `VZa` (raw LZMA1) или `VSZa` (zstd), либо zip.
fn decode_chunk(data: &[u8], expected_size: u32) -> Result<Vec<u8>> {
    let decrypted = data;

    if decrypted.starts_with(b"VSZa") {
        if decrypted.len() < 8 + 15 {
            bail!("steam: truncated VSZa chunk");
        }
        let footer = &decrypted[decrypted.len() - 15..];
        let expected_crc = u32::from_le_bytes(footer[..4].try_into().unwrap());
        let footer_size = u32::from_le_bytes(footer[4..8].try_into().unwrap()) as usize;
        let body = &decrypted[8..decrypted.len() - 15];
        let mut decoder = zstd::stream::read::Decoder::new(Cursor::new(body))?;
        let mut output = Vec::with_capacity(footer_size);
        decoder.read_to_end(&mut output)?;
        if output.len() != footer_size || output.len() != expected_size as usize {
            bail!("steam: VSZa chunk size mismatch");
        }
        if crc32(&output) != expected_crc {
            bail!("steam: VSZa chunk CRC mismatch");
        }
        return Ok(output);
    }

    if decrypted.starts_with(b"VZa") {
        if decrypted.len() < 12 + 10 {
            bail!("steam: truncated VZa chunk");
        }
        let props = &decrypted[7..12];
        let expected_crc = u32::from_le_bytes(decrypted[3..7].try_into().unwrap());
        let body = &decrypted[12..decrypted.len() - 10];
        let stream = xz2::stream::Stream::new_lzma_decoder(u64::MAX)
            .map_err(|error| anyhow!("steam: LZMA init: {error}"))?;
        // xz2 ждёт формат .lzma: 5 байт свойств + 8 байт размера.
        let mut alone = Vec::with_capacity(13 + body.len());
        alone.extend_from_slice(props);
        // .lzma-заголовок = 5 байт свойств + 8 байт несжатого размера.
        alone.extend_from_slice(&u64::from(expected_size).to_le_bytes());
        alone.extend_from_slice(body);
        let mut decoder = xz2::read::XzDecoder::new_stream(Cursor::new(alone), stream);
        let mut output = Vec::new();
        decoder.read_to_end(&mut output)?;
        if crc32(&output) != expected_crc {
            bail!("steam: VZa chunk CRC mismatch");
        }
        return Ok(output);
    }

    if decrypted.starts_with(b"PK\x03\x04") {
        let mut archive = zip::ZipArchive::new(Cursor::new(decrypted))
            .context("steam: chunk zip is malformed")?;
        let mut first = archive.by_index(0).context("steam: chunk zip is empty")?;
        let mut output = Vec::new();
        first.read_to_end(&mut output)?;
        return Ok(output);
    }

    Err(anyhow!("steam: unknown chunk format"))
}

fn decrypt_chunk(data: &[u8], depot_key: &[u8]) -> Result<Vec<u8>> {
    // Чанк шифруется AES-CBC с IV в первых 16 байтах и PKCS#7.
    let iv = decrypt_iv(depot_key, data)?;
    aes_cbc_decrypt(depot_key, &iv, &data[16..])
}

// ───────────────────────────── сборка списка ─────────────────────────────

pub fn list(app_ids: &[u32]) -> Result<Vec<Build>> {
    let mut session = open_session()?;
    let apps = session.product_info(app_ids)?;
    drop(session);
    log::info!("steam: PICS returned {} apps", apps.len());

    let mut result = Vec::new();

    for app in apps {
        log::info!(
            "steam: app {} missing_token={} buffer={}",
            app.app_id,
            app.missing_token,
            app.buffer.len()
        );
        if app.buffer.is_empty() {
            log::warn!(
                "steam: app {} is not available anonymously{}",
                app.app_id,
                if app.missing_token { " (missing token)" } else { "" }
            );
            continue;
        }

        let root = match parse_vdf(app.buffer.trim_end_matches('\0')) {
            Ok(root) => root,
            Err(error) => {
                log::warn!("steam: app {} appinfo is malformed: {error:#}", app.app_id);
                continue;
            }
        };
        let Some(appinfo) = vdf_get(&root, "appinfo").and_then(Vdf::section) else {
            continue;
        };
        let Some(common) = vdf_get(appinfo, "common").and_then(Vdf::section) else {
            continue;
        };
        let app_name = vdf_str(common, "name").unwrap_or("Steam Proton").to_string();

        let Some(depots) = vdf_get(appinfo, "depots").and_then(Vdf::section) else {
            continue;
        };
        let Some(branches) = vdf_get(depots, "branches").and_then(Vdf::section) else {
            continue;
        };


        // Основной депо приложения (не shared) содержит манифесты веток.
        let mut primary: Option<&BTreeMap<String, Vdf>> = None;

        for (depot_id, depot) in depots {
            if !depot_id.chars().all(|ch| ch.is_ascii_digit()) {
                continue;
            }
            let Some(depot) = depot.section() else { continue };
            if depot.contains_key("depotfromapp") {
                continue;
            }
            let Some(manifests) = vdf_get(depot, "manifests").and_then(Vdf::section) else {
                continue;
            };
            primary = Some(manifests);
            break;
        }

        let Some(manifests) = primary else {
            continue;
        };

        for (branch, branch_node) in branches {
            let Some(branch_node) = branch_node.section() else { continue };
            // Debug-сборки Proton весят 5+ GB и не нужны как обычный runner.
            if branch.contains("debug") {
                continue;
            }
            let Some(manifest) = manifests
                .get(branch.as_str())
                .and_then(Vdf::section)
            else {
                continue;
            };
            if vdf_u64(manifest, "gid").is_none() {
                continue;
            }
            let size = vdf_u64(manifest, "size").unwrap_or(0);
            let build_id = vdf_u64(branch_node, "buildid").unwrap_or(0);
            let time_updated = vdf_u64(branch_node, "timeupdated").unwrap_or(0);
            let suffix = branch_label(branch);
            let name = if suffix.is_empty() {
                app_name.clone()
            } else {
                format!("{app_name} {suffix}")
            };
            result.push(Build {
                app_id: app.app_id,
                name,
                branch: branch.clone(),
                build_id,
                time_updated,
                size,
            });
        }
    }

    Ok(result)
}

fn branch_label(branch: &str) -> String {
    if branch == "public" {
        return String::new();
    }

    let mut words: Vec<String> = Vec::new();

    for part in branch.split(['-', '_']) {
        if part.is_empty() || part == "experimental" {
            continue;
        }

        if part.chars().all(|ch| ch.is_ascii_digit()) {
            words.push(part.to_string());
            continue;
        }

        // `issue5102` → `Issue 5102`: разделяем буквенную и цифровую части.
        let mut current = String::new();
        let mut was_digit = false;
        for ch in part.chars() {
            let digit = ch.is_ascii_digit();
            if !current.is_empty() && digit != was_digit {
                words.push(current);
                current = String::new();
            }
            current.push(ch);
            was_digit = digit;
        }
        if !current.is_empty() {
            words.push(current);
        }
    }

    words
        .into_iter()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) if first.is_ascii_alphabetic() => {
                    format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
                }
                _ => word,
            }
        })
        .collect::<Vec<String>>()
        .join(" ")
}

// ───────────────────────────── установка ─────────────────────────────

/// Один уникальный чанк для параллельной загрузки.
#[derive(Debug)]
struct ChunkJob {
    sha: String,
    depot_id: u32,
    compressed_size: u32,
    path: PathBuf,
}

enum ChunkEvent {
    Progress { depot_id: u32, compressed_size: u32 },
    Error(String),
}

#[derive(Debug, Clone)]
struct DepotPlan {
    depot_id: u32,
    manifest_id: u64,
    request_code: u64,
    depot_key: Vec<u8>,
}

pub fn install(
    app_id: u32,
    branch: &str,
    dest: &str,
    temp: &str,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    let dest_path = Path::new(dest);
    let temp_path = Path::new(temp);

    fs::create_dir_all(dest_path)
        .with_context(|| format!("steam: create destination {dest}"))?;
    fs::create_dir_all(temp_path)
        .with_context(|| format!("steam: create cache {temp}"))?;

    let mut session = open_session()?;
    let requested = session.product_info(&[app_id])?;
    let Some(app) = requested.iter().find(|app| app.app_id == app_id) else {
        bail!("steam: app {app_id} not found");
    };
    if app.buffer.is_empty() {
        bail!("steam: app {app_id} is not available anonymously");
    }

    let root = parse_vdf(app.buffer.trim_end_matches('\0'))?;
    let appinfo = vdf_get(&root, "appinfo")
        .and_then(Vdf::section)
        .ok_or_else(|| anyhow!("steam: app {app_id} appinfo has no appinfo section"))?;
    let depots = vdf_get(appinfo, "depots")
        .and_then(Vdf::section)
        .ok_or_else(|| anyhow!("steam: app {app_id} has no depots"))?;
    // Valve кладёт `branches` внутрь секции `depots`, а не в корень appinfo.
    let branches = vdf_get(depots, "branches")
        .and_then(Vdf::section)
        .ok_or_else(|| anyhow!("steam: app {app_id} has no branches"))?;
    if !branches.contains_key(branch) {
        bail!("steam: app {app_id} has no branch {branch}");
    }

    let mut donor_apps: Vec<u32> = Vec::new();
    for depot in depots.values().filter_map(Vdf::section) {
        if let Some(donor) = vdf_str(depot, "depotfromapp").and_then(|value| value.parse::<u32>().ok()) {
            donor_apps.push(donor);
        }
    }
    donor_apps.sort();
    donor_apps.dedup();

    let donor_infos = if donor_apps.is_empty() {
        Vec::new()
    } else {
        session.product_info(&donor_apps)?
    };
    let mut donor_roots: HashMap<u32, BTreeMap<String, Vdf>> = HashMap::new();
    for info in donor_infos {
        if info.buffer.is_empty() {
            continue;
        }
        if let Ok(root) = parse_vdf(info.buffer.trim_end_matches('\0')) {
            donor_roots.insert(info.app_id, root);
        }
    }

    let mut plans: Vec<DepotPlan> = Vec::new();

    for (depot_id, depot) in depots {
        if !depot_id.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let Some(depot) = depot.section() else { continue };
        let depot_id: u32 = depot_id.parse()?;
        let donor = vdf_str(depot, "depotfromapp")
            .and_then(|value| value.parse::<u32>().ok());
        let key_app_id = donor.unwrap_or(app_id);

        let manifest_id = match donor {
            Some(_donor) => {
                // У shared depot манифест берётся из записи целевого приложения,
                // а ключ и код — с appid донора.
                vdf_get(depot, "manifests")
                    .and_then(Vdf::section)
                    .and_then(|manifests| manifests.get(branch))
                    .and_then(Vdf::section)
                    .and_then(|manifest| vdf_u64(manifest, "gid"))
            }
            None => vdf_get(depot, "manifests")
                .and_then(Vdf::section)
                .and_then(|manifests| manifests.get(branch))
                .and_then(Vdf::section)
                .and_then(|manifest| vdf_u64(manifest, "gid")),
        };

        let Some(manifest_id) = manifest_id else {
            continue;
        };

        let depot_key = match session.depot_key(key_app_id, depot_id) {
            Ok(key) => key,
            Err(error) if donor.is_some() => {
                // Shared contrib-depot Valve отдаёт только аккаунту с лицензией.
                // Он не нужен для запуска Proton, поэтому пропускаем.
                log::warn!("steam: optional depot {depot_id} skipped: {error:#}");
                continue;
            }
            Err(error) => return Err(error),
        };

        let request_code = session.manifest_request_code(key_app_id, depot_id, manifest_id, branch)?;
        plans.push(DepotPlan {
            depot_id,
            manifest_id,
            request_code,
            depot_key,
        });
    }

    if plans.is_empty() {
        bail!("steam: app {app_id} branch {branch} has no downloadable depots");
    }

    drop(session);

    let agent = http_agent()?;
    let hosts = cdn_hosts();

    let mut manifests: Vec<Manifest> = Vec::new();
    for plan in &plans {
        let raw = download_manifest(&agent, &hosts, plan.depot_id, plan.manifest_id, plan.request_code)
            .with_context(|| format!("steam: manifest for depot {}", plan.depot_id))?;
        let manifest = decode_manifest(&raw, &plan.depot_key)?;
        if manifest.depot_id != plan.depot_id {
            bail!(
                "steam: manifest depot mismatch: expected {}, got {}",
                plan.depot_id,
                manifest.depot_id
            );
        }
        log::info!(
            "steam: depot {} manifest {}: {} files",
            plan.depot_id,
            plan.manifest_id,
            manifest.files.len()
        );
        manifests.push(manifest);
    }

    // Уникальные чанки: одинаковые SHA в разных файлах качаем один раз.
    let mut unique: HashMap<String, u32> = HashMap::new();
    for manifest in &manifests {
        for file in &manifest.files {
            for chunk in &file.chunks {
                unique.insert(hex(&chunk.sha), chunk.cb_compressed);
            }
        }
    }

    let total_download = unique.values().map(|size| u64::from(*size)).sum::<u64>();
    let mut transferred = 0u64;
    let mut last_percent = u32::MAX;

    // `items_count` — это файлы, а не чанки; во время скачивания чанков
    // счётчик файлов ещё неизвестен, поэтому не выдаём его как Files.
    let mut payload = Progress::new("download").with_bytes(total_download, 0);
    payload.name = Some("Steam depot".to_string());
    progress(payload);

    let mut chunk_dirs: HashMap<u32, PathBuf> = HashMap::new();
    let mut chunk_paths: HashMap<String, PathBuf> = HashMap::new();
    let mut jobs: Vec<ChunkJob> = Vec::with_capacity(unique.len());

    for (sha, compressed_size) in &unique {
        let depot_id = manifests
            .iter()
            .find(|manifest| {
                manifest.files.iter().any(|file| {
                    file.chunks.iter().any(|chunk| hex(&chunk.sha) == *sha)
                })
            })
            .map(|manifest| manifest.depot_id)
            .ok_or_else(|| anyhow!("steam: chunk {sha} is not present in any manifest"))?;

        let dir = chunk_dirs
            .entry(depot_id)
            .or_insert_with(|| {
                let path = temp_path.join(format!("depot-{depot_id}"));
                fs::create_dir_all(&path).ok();
                path
            });
        let path = dir.join(sha);
        chunk_paths.insert(sha.clone(), path.clone());
        jobs.push(ChunkJob {
            sha: sha.clone(),
            depot_id,
            compressed_size: *compressed_size,
            path,
        });
    }

    // Крупные чанки первыми: они выравнивают загрузку между воркерами.
    jobs.sort_by(|left, right| right.compressed_size.cmp(&left.compressed_size));

    let workers: usize = CHUNK_WORKERS.min(jobs.len()).max(1);
    let mut first_error: Option<String> = None;

    std::thread::scope(|scope| -> Result<()> {
        let (sender, receiver) = mpsc::channel::<ChunkEvent>();

        for index in 0..workers {
            let sender = sender.clone();
            let jobs = &jobs;
            let hosts = &hosts;

            scope.spawn(move || {
                let agent = match http_agent() {
                    Ok(agent) => agent,
                    Err(error) => {
                        let _ = sender.send(ChunkEvent::Error(format!("{error:#}")));
                        return;
                    }
                };

                for job in jobs.iter().skip(index).step_by(workers) {
                    match download_chunk(&agent, hosts, job.depot_id, &job.sha, &job.path) {
                        Ok(()) => {
                            if sender
                                .send(ChunkEvent::Progress {
                                    depot_id: job.depot_id,
                                    compressed_size: job.compressed_size,
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                        Err(error) => {
                            let _ = sender.send(ChunkEvent::Error(format!("{error:#}")));
                            return;
                        }
                    }
                }
            });
        }

        drop(sender);

        for event in receiver {
            match event {
                ChunkEvent::Progress { depot_id, compressed_size } => {
                    transferred += u64::from(compressed_size);
                    let percent = if total_download == 0 {
                        100
                    } else {
                        (transferred as f64 / total_download as f64 * 100.0) as u32
                    };

                    if percent != last_percent {
                        last_percent = percent;
                        let mut payload = Progress::new("download").with_bytes(total_download, transferred);
                        payload.name = Some(format!("depot {depot_id}"));
                        progress(payload);
                    }
                }
                ChunkEvent::Error(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }

        Ok(())
    })?;

    if let Some(error) = first_error {
        bail!("steam: chunk download failed: {error}");
    }

    // Запись файлов: каталоги, symlink'и, обычные файлы.
    let total_files = manifests.iter().map(|manifest| manifest.files.len() as u64).sum::<u64>();
    let mut files_complete = 0u64;

    for manifest in &manifests {
        for file in &manifest.files {
            let relative = sanitize_filename(&file.filename)?;
            let target = dest_path.join(&relative);
            let flags = file.flags;

            if flags & 64 != 0 {
                fs::create_dir_all(&target)?;
            } else if flags & 512 != 0 {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let link = file.linktarget.trim_end_matches(['\0', ' ', '\n', '\t', '\r']).replace('\\', "/");
                if link.is_empty() {
                    bail!("steam: symlink {} has empty target", file.filename);
                }
                if fs::symlink_metadata(&target).is_ok() {
                    let metadata = fs::symlink_metadata(&target)?;
                    if metadata.is_dir() {
                        fs::remove_dir_all(&target)?;
                    } else {
                        fs::remove_file(&target)?;
                    }
                }
                std::os::unix::fs::symlink(&link, &target)
                    .with_context(|| format!("steam: symlink {}", target.display()))?;
            } else {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut output = File::create(&target)
                    .with_context(|| format!("steam: create {}", target.display()))?;

                for chunk in &file.chunks {
                    let sha = hex(&chunk.sha);
                    let path = chunk_paths
                        .get(&sha)
                        .ok_or_else(|| anyhow!("steam: missing cached chunk {sha}"))?;
                    let encrypted = fs::read(path)?;
                    let decrypted = decrypt_chunk(&encrypted, &plan_key(&plans, manifest.depot_id)?)?;
                    let data = decode_chunk(&decrypted, chunk.cb_original)?;
                    if sha1_bytes(&data) != chunk.sha {
                        bail!("steam: chunk {sha} SHA-1 mismatch");
                    }
                    let length = data.len();
                    if length != chunk.cb_original as usize {
                        bail!("steam: chunk {sha} size mismatch");
                    }
                    output.write_all(&data)?;
                }

                if flags & 32 != 0 {
                    use std::os::unix::fs::PermissionsExt;
                    let mut permissions = fs::metadata(&target)?.permissions();
                    permissions.set_mode(0o755);
                    fs::set_permissions(&target, permissions)?;
                }
            }

            files_complete += 1;

            let percent = if total_files == 0 {
                100.0
            } else {
                files_complete as f64 / total_files as f64 * 100.0
            };
            let mut payload = Progress::new("extract");
            payload.progress = percent;
            payload.items_count = Some(total_files);
            payload.items_complete = Some(files_complete);
            payload.name = Some(relative);
            payload.path = Some(dest.to_string());
            progress(payload);
        }
    }

    // Proton 6.3 кладёт дистрибутив в `proton_dist.tar`; распаковываем его
    // поверх дерева и удаляем архив, иначе в `wine/` останется 1.1 GB тара.
    let distribution_tar = dest_path.join("proton_dist.tar");
    if distribution_tar.is_file() {
        log::info!("steam: extracting proton_dist.tar");
        crate::archive::extract(
            &distribution_tar.to_string_lossy(),
            dest,
            &mut |payload: Progress| progress(payload),
        )?;
        fs::remove_file(&distribution_tar)?;
    }

    let mut payload = Progress::new("download").with_bytes(total_download, total_download);
    payload.success = true;
    payload.progress = 100.0;
    payload.name = Some("Steam depot".to_string());
    progress(payload);

    fs::remove_dir_all(temp_path).ok();
    Ok(())
}

fn plan_key<'a>(plans: &'a [DepotPlan], depot_id: u32) -> Result<&'a [u8]> {
    plans
        .iter()
        .find(|plan| plan.depot_id == depot_id)
        .map(|plan| plan.depot_key.as_slice())
        .ok_or_else(|| anyhow!("steam: no key for depot {depot_id}"))
}

fn sanitize_filename(raw: &str) -> Result<String> {
    let trimmed = raw.trim_end_matches(['\0', ' ', '\n', '\t', '\r']);
    let relative = trimmed.replace('\\', "/");

    if relative.is_empty() {
        bail!("steam: empty manifest path");
    }
    if relative.starts_with('/') {
        bail!("steam: absolute manifest path {relative}"
        );
    }
    if relative.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
        bail!("steam: unsafe manifest path {relative}");
    }

    Ok(relative)
}
