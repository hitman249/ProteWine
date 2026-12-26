//! SteamPipe: официальные Proton-сборки Valve напрямую с серверов Steam.
//!
//! Steam-клиент получает содержимое депо через CM (WebSocket + protobuf) и CDN.
//! Valve отключил старые TCP-порты CM (27017), поэтому анонимный сеанс идёт
//! через `wss://host:port/cmsocket/`, как у актуального SteamCMD. Здесь
//! реализован минимальный анонимный CM-сеанс: WebSocket, ClientHello,
//! ClientLogon, PICS, ключ депо и код запроса манифеста. Сами манифесты и
//! чанки скачиваются обычным HTTP с CDN (депо расшифровывается AES-CBC).
//!
//! HTTP-запросы Steam API и CDN уходят через ту же прокси-политику, что и
//! `core.net`: прямой путь, при блокировке — повтор через локальный SOCKS5.
//!
//! Анонимный доступ Valve выдаёт только к публичным tool-приложениям
//! (Proton 6.3 и Proton Experimental). Остальные версии Proton (`ownersonly`)
//! требуют лицензию Steam-аккаунта, поэтому их нет в списке.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

use aes::Aes256;
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use cbc::Decryptor;
use cipher::block_padding::Pkcs7;
use cipher::generic_array::GenericArray;
use cipher::{BlockDecrypt, BlockDecryptMut, BlockEncrypt, KeyInit, KeyIvInit};
use crc32fast::Hasher as Crc32;
use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};
use serde::Serialize;
use sha1::{Digest, Sha1};

use crate::progress::Progress;
use crate::proxy::{self, Route};

/// Сколько CM-серверов пробуем, прежде чем сдаться.
const CM_ATTEMPTS: usize = 8;
/// Таймаут простоя CM. Это граница мёртвого соединения, не логика.
const CM_TIMEOUT: Duration = Duration::from_secs(15);
/// Таймаут установки TCP/TLS/WebSocket до CM.
const CM_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Таймаут рукопожатия локального SOCKS5: сервер сам ждёт upstream/сканер.
const CM_PROXY_TIMEOUT: Duration = Duration::from_secs(20);
/// Попытки скачать один манифест/чанк с разных CDN-хостов.
const CDN_ATTEMPTS: usize = 6;
/// Параллельные загрузки чанков: один чанк — один HTTP-запрос.
const CHUNK_WORKERS: usize = 8;
/// Версия протокола и клиента, которые принимает Valve.
const PROTOCOL_VERSION: u32 = 65581;
/// Запасная версия клиента, если манифест Steam CDN недоступен.
const DEFAULT_CLIENT_PACKAGE_VERSION: u32 = 1794537082;
/// Манифест SteamCMD на Steam CDN: поле `version` — актуальная версия клиента.
const CLIENT_MANIFEST_URL: &str = "https://client-update.steamstatic.com/steam_cmd_steamrt64";
/// Список WebSocket CM: старый `GetCMList` отдаёт TCP-порты, которые Valve
/// уже не обслуживает для анонимного входа.
const CM_LIST_URL: &str = "https://api.steampowered.com/ISteamDirectory/GetCMListForConnect/v1/?cellid=0&cmtype=public&maxcount=20";
/// Путь WebSocket-сокета CM (так же подключается SteamKit/SteamCMD).
const CM_SOCKET_PATH: &str = "/cmsocket/";
/// GUID из RFC 6455 для проверки `Sec-WebSocket-Accept`.
const WEBSOCKET_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Резервные WebSocket-CM, если Steam API недоступен.
const FALLBACK_CM_ENDPOINTS: [(&str, u16); 6] = [
    ("cmp1-fra1.steamserver.net", 27018),
    ("cmp2-fra1.steamserver.net", 27018),
    ("cmp1-fra2.steamserver.net", 27018),
    ("cmp2-fra2.steamserver.net", 27018),
    ("cmp1-ams1.steamserver.net", 27018),
    ("cmp1-waw2.steamserver.net", 27018),
];
/// Бюджет одного HTTP-запроса Steam API/манифеста: маленькие ответы не должны
/// висеть минутами на принятом, но молчащем соединении.
const STEAM_HTTP_BUDGET: Duration = Duration::from_secs(30);
/// Сколько ждём готовности прокси после транспортного сбоя Steam API/CDN.
const STEAM_PROXY_WAIT: Duration = Duration::from_secs(12);
/// SteamID анонимного пользователя: universe Public (1), type AnonUser (10).
const ANON_STEAM_ID: u64 = 0x01a0_0000_0000_0000;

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

            if self.data.get(self.pos) == Some(&b'/') && self.data.get(self.pos + 1) == Some(&b'/')
            {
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
                Some(VdfToken::Str(
                    String::from_utf8_lossy(&self.data[start..self.pos]).into_owned(),
                ))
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
            let byte = *self
                .data
                .get(self.pos)
                .ok_or_else(|| anyhow!("steam: truncated varint"))?;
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
        let chunk = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| anyhow!("steam: truncated fixed64"))?;
        self.pos = end;
        Ok(u64::from_le_bytes(
            chunk
                .try_into()
                .map_err(|_| anyhow!("steam: bad fixed64"))?,
        ))
    }

    fn fixed32(&mut self) -> Result<u32> {
        let end = self.pos + 4;
        let chunk = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| anyhow!("steam: truncated fixed32"))?;
        self.pos = end;
        Ok(u32::from_le_bytes(
            chunk
                .try_into()
                .map_err(|_| anyhow!("steam: bad fixed32"))?,
        ))
    }

    fn bytes(&mut self) -> Result<&'a [u8]> {
        let length = self.varint()? as usize;
        let end = self.pos + length;
        let chunk = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| anyhow!("steam: truncated bytes"))?;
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

// ───────────────────────────── AES / утилиты ─────────────────────────────

fn random_bytes(length: usize) -> Vec<u8> {
    let mut result = vec![0u8; length];
    getrandom::fill(&mut result).expect("steam: OS RNG unavailable");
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

fn aes_cbc_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let decryptor = Decryptor::<Aes256>::new_from_slices(key, iv)
        .map_err(|error| anyhow!("steam: AES-CBC init: {error}"))?;
    decryptor
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|error| anyhow!("steam: AES-CBC decrypt: {error}"))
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
    ClientGetDepotDecryptionKey = 5438,
    ClientGetDepotDecryptionKeyResponse = 5439,
    ClientLogon = 5514,
    ClientHello = 9805,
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
    stream: WsStream,
    steam_id: u64,
    session_id: u32,
    next_job: u64,
}

impl CmSession {
    fn send_raw(&mut self, message: &[u8]) -> Result<()> {
        self.stream
            .send_message(message)
            .context("steam: CM write failed")
    }

    fn send_proto(
        &mut self,
        emsg: u32,
        body: &[u8],
        job_source: Option<u64>,
        target_job_name: Option<&str>,
    ) -> Result<()> {
        let header =
            encode_proto_header(self.steam_id, self.session_id, job_source, target_job_name);
        let mut message = Vec::with_capacity(8 + header.len() + body.len());
        message.extend_from_slice(&(emsg | 0x8000_0000).to_le_bytes());
        message.extend_from_slice(&(header.len() as u32).to_le_bytes());
        message.extend_from_slice(&header);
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
        self.stream.read_message().context("steam: CM read failed")
    }

    /// Разобрать одно WebSocket-сообщение CM; Multi разворачивается в набор
    /// вложенных сообщений.
    fn read_messages(&mut self) -> Result<Vec<CmMessage>> {
        let raw = self.read_raw()?;
        let mut result = Vec::new();
        parse_message(&raw, true, &mut result)?;
        Ok(result)
    }

    fn read_until(&mut self, mut predicate: impl FnMut(&CmMessage) -> bool) -> Result<CmMessage> {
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

        self.send_proto(
            EMsg::ClientPICSProductInfoRequest as u32,
            &body.data,
            Some(job),
            None,
        )?;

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

        self.send_proto(
            EMsg::ClientGetDepotDecryptionKey as u32,
            &body.data,
            Some(job),
            None,
        )?;

        let message = self.read_until(|message| {
            message.emsg == EMsg::ClientGetDepotDecryptionKeyResponse as u32
                && message.header.job_target == job
        })?;

        if message.eresult() != 1 {
            bail!(
                "steam: depot {depot_id} key access denied (eresult {})",
                message.eresult()
            );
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
        let header_bytes = data
            .get(8..end)
            .ok_or_else(|| anyhow!("steam: truncated CM header"))?;
        let header = parse_proto_header(header_bytes)?;
        (header, data.get(end..).unwrap_or_default().to_vec())
    } else {
        if data.len() < 20 {
            bail!("steam: truncated CM struct header");
        }
        (ProtoHeader::default(), data[20..].to_vec())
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

/// WebSocket-транспорт CM поверх TLS (`wss://host:port/cmsocket/`).
///
/// Каждое сообщение `CmSession` уходит одним бинарным WebSocket-фреймом;
/// входящие фреймы собираются в одно сообщение (с учётом фрагментации).
struct WsStream {
    tls: StreamOwned<ClientConnection, TcpStream>,
}

impl WsStream {
    fn connect(host: &str, port: u16, via_proxy: bool) -> Result<Self> {
        let mut sock = connect_cm_socket(host, port, via_proxy)?;
        sock.set_read_timeout(Some(CM_CONNECT_TIMEOUT))?;
        sock.set_write_timeout(Some(CM_CONNECT_TIMEOUT))?;

        let server_name = ServerName::try_from(host.to_string())
            .map_err(|error| anyhow!("steam: CM server name {host}: {error}"))?;
        let mut conn = ClientConnection::new(http_profile::tls_config(), server_name)
            .map_err(|error| anyhow!("steam: CM TLS client {host}: {error}"))?;

        // Рукопожатие ведём вручную: `StreamOwned` заблокировал бы чтение без
        // таймаута на первом же write, а CM обязан уложиться в границу.
        while conn.is_handshaking() {
            if conn.wants_write() {
                conn.write_tls(&mut sock)
                    .map_err(|error| anyhow!("steam: CM TLS write {host}:{port}: {error}"))?;
            }
            if !conn.is_handshaking() {
                break;
            }
            let read = conn
                .read_tls(&mut sock)
                .map_err(|error| anyhow!("steam: CM TLS read {host}:{port}: {error}"))?;
            if read == 0 {
                bail!("steam: CM TLS closed during handshake {host}:{port}");
            }
            conn.process_new_packets()
                .map_err(|error| anyhow!("steam: CM TLS handshake {host}:{port}: {error}"))?;
        }
        while conn.wants_write() {
            conn.write_tls(&mut sock)
                .map_err(|error| anyhow!("steam: CM TLS flush {host}:{port}: {error}"))?;
        }
        sock.flush().ok();

        let mut stream = Self {
            tls: StreamOwned::new(conn, sock),
        };
        stream.handshake(host, port)?;
        stream.tls.sock.set_read_timeout(Some(CM_TIMEOUT))?;
        stream.tls.sock.set_write_timeout(Some(CM_TIMEOUT))?;
        Ok(stream)
    }

    /// Отправить одно CM-сообщение одним бинарным WebSocket-фреймом.
    fn send_message(&mut self, payload: &[u8]) -> io::Result<()> {
        self.send_frame(0x2, payload)
    }

    /// HTTP Upgrade до WebSocket. Steam-сервер отвечает `101 Switching
    /// Protocols`, после чего в сокете идут WebSocket-фреймы CM.
    fn handshake(&mut self, host: &str, port: u16) -> Result<()> {
        let key = base64::engine::general_purpose::STANDARD.encode(random_bytes(16));
        let request = format!(
            "GET {CM_SOCKET_PATH} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nUser-Agent: {}\r\n\r\n",
            http_profile::CHROME_USER_AGENT
        );
        self.tls
            .write_all(request.as_bytes())
            .with_context(|| format!("steam: CM websocket handshake write {host}:{port}"))?;
        self.tls.flush().ok();

        // Читаем ровно до конца заголовка побайтно: лишние байты после
        // `\r\n\r\n` уже принадлежат первому WebSocket-фрейму.
        let mut head: Vec<u8> = Vec::with_capacity(256);
        loop {
            let mut byte = [0u8; 1];
            self.tls
                .read_exact(&mut byte)
                .with_context(|| format!("steam: CM websocket handshake read {host}:{port}"))?;
            head.push(byte[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
            if head.len() > 8192 {
                bail!("steam: CM websocket handshake header too large");
            }
        }

        let text = String::from_utf8_lossy(&head);
        let mut lines = text.split("\r\n");
        let status = lines.next().unwrap_or_default();
        if !status.starts_with("HTTP/1.1 101") {
            bail!("steam: CM websocket upgrade rejected: {status}");
        }

        let mut accept: Option<String> = None;
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("sec-websocket-accept") {
                    accept = Some(value.trim().to_string());
                }
            }
        }

        let expected = base64::engine::general_purpose::STANDARD
            .encode(Sha1::digest(format!("{key}{WEBSOCKET_GUID}").as_bytes()));
        if accept.as_deref() != Some(expected.as_str()) {
            bail!("steam: CM websocket accept mismatch: {accept:?}");
        }
        Ok(())
    }

    fn read_frame(&mut self) -> io::Result<(bool, u8, Vec<u8>)> {
        let mut header = [0u8; 2];
        self.tls.read_exact(&mut header)?;
        let fin = header[0] & 0x80 != 0;
        let opcode = header[0] & 0x0f;
        let masked = header[1] & 0x80 != 0;
        let mut length = u64::from(header[1] & 0x7f);

        if length == 126 {
            let mut bytes = [0u8; 2];
            self.tls.read_exact(&mut bytes)?;
            length = u64::from(u16::from_be_bytes(bytes));
        } else if length == 127 {
            let mut bytes = [0u8; 8];
            self.tls.read_exact(&mut bytes)?;
            length = u64::from_be_bytes(bytes);
        }

        if length > 64 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("steam: CM websocket frame too large: {length}"),
            ));
        }

        let mask = if masked {
            let mut bytes = [0u8; 4];
            self.tls.read_exact(&mut bytes)?;
            Some(bytes)
        } else {
            None
        };

        let mut payload = vec![0u8; length as usize];
        if !payload.is_empty() {
            self.tls.read_exact(&mut payload)?;
        }
        if let Some(mask) = mask {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index % 4];
            }
        }
        Ok((fin, opcode, payload))
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mask = random_bytes(4);
        let mut frame = Vec::with_capacity(14 + payload.len());
        frame.push(0x80 | (opcode & 0x0f));

        let length = payload.len();
        if length <= 125 {
            frame.push(0x80 | length as u8);
        } else if length <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(length as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(length as u64).to_be_bytes());
        }

        frame.extend_from_slice(&mask);
        for (index, byte) in payload.iter().enumerate() {
            frame.push(byte ^ mask[index % 4]);
        }
        self.tls.write_all(&frame)?;
        self.tls.flush()
    }

    /// Дождаться одного WebSocket-сообщения CM (с учётом фрагментации),
    /// ответить на ping и корректно завершиться на close.
    fn read_message(&mut self) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        let mut started = false;

        loop {
            let (fin, opcode, payload) = self.read_frame()?;
            match opcode {
                0x0 => {
                    if !started {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "steam: CM websocket continuation without start",
                        ));
                    }
                    data.extend_from_slice(&payload);
                    if fin {
                        return Ok(data);
                    }
                }
                0x1 | 0x2 => {
                    if started {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "steam: CM websocket message overlap",
                        ));
                    }
                    started = true;
                    data.extend_from_slice(&payload);
                    if fin {
                        return Ok(data);
                    }
                }
                0x8 => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "steam: CM websocket closed",
                    ));
                }
                0x9 => {
                    self.send_frame(0xa, &payload)?;
                }
                0xa => {}
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("steam: CM websocket opcode {other}"),
                    ));
                }
            }
        }
    }
}

/// TCP до CM: напрямую с IPv4-first резолвом или через локальный SOCKS5.
fn connect_cm_socket(host: &str, port: u16, via_proxy: bool) -> Result<TcpStream> {
    if via_proxy {
        return proxy::local_connect(host, port, CM_PROXY_TIMEOUT)
            .map_err(|error| anyhow!("steam: SOCKS connect to {host}:{port}: {error}"));
    }

    let addresses = match host.parse::<IpAddr>() {
        Ok(ip) => vec![std::net::SocketAddr::new(ip, port)],
        Err(_) => http_profile::ipv4_first(&format!("{host}:{port}"))
            .map_err(|error| anyhow!("steam: resolve {host}:{port}: {error}"))?,
    };
    if addresses.is_empty() {
        bail!("steam: no addresses for {host}:{port}");
    }

    let deadline = Instant::now() + CM_CONNECT_TIMEOUT;
    let mut last_error = String::from("no address");
    for address in &addresses {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let timeout = remaining;
        match TcpStream::connect_timeout(address, timeout) {
            Ok(sock) => {
                sock.set_nodelay(true).ok();
                return Ok(sock);
            }
            Err(error) => last_error = error.to_string(),
        }
    }

    bail!("steam: connect {host}:{port}: {last_error}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CmEndpoint {
    host: String,
    port: u16,
}

impl CmEndpoint {
    fn authority(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

fn parse_cm_endpoint(raw: &str) -> Option<CmEndpoint> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    if let Some(rest) = raw.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':')?.parse::<u16>().ok()?;
        return (!host.is_empty() && port > 0).then(|| CmEndpoint {
            host: host.to_string(),
            port,
        });
    }

    let (host, port) = raw.rsplit_once(':')?;
    let port = port.parse::<u16>().ok()?;
    (!host.is_empty() && port > 0).then(|| CmEndpoint {
        host: host.to_string(),
        port,
    })
}

/// Версия клиента из манифеста SteamCMD на Steam CDN. Valve отвечает
/// `ServiceUnavailable`/`TryAnotherCM` на слишком старые версии, поэтому
/// берём актуальную из CDN, а не хардкодим навсегда.
fn client_package_version() -> u32 {
    static VERSION: OnceLock<u32> = OnceLock::new();
    *VERSION.get_or_init(|| {
        match steam_http_get_with(CLIENT_MANIFEST_URL, Some(STEAM_HTTP_BUDGET)) {
            Ok(bytes) => parse_manifest_version(&String::from_utf8_lossy(&bytes))
                .unwrap_or(DEFAULT_CLIENT_PACKAGE_VERSION),
            Err(error) => {
                log::warn!("steam: client manifest unavailable: {error:#}");
                DEFAULT_CLIENT_PACKAGE_VERSION
            }
        }
    })
}

fn parse_manifest_version(text: &str) -> Option<u32> {
    let mut rest = text;
    while let Some(position) = rest.find("\"version\"") {
        let after_key = &rest[position + "\"version\"".len()..];
        let trimmed = after_key.trim_start();
        if let Some(start) = trimmed.find('"') {
            let after_quote = &trimmed[start + 1..];
            if let Some(end) = after_quote.find('"') {
                if let Ok(value) = after_quote[..end].parse::<u32>() {
                    return Some(value);
                }
            }
        }
        rest = after_key;
    }
    None
}

fn open_session() -> Result<CmSession> {
    let servers = cm_servers();
    let mut last_error = None;
    let mut proxy_wait: Option<(String, String)> = None;

    for endpoint in servers.iter().take(CM_ATTEMPTS) {
        let via_proxy = proxy::route_host(&endpoint.host, endpoint.port) == Route::Proxy;
        match open_session_at(endpoint, via_proxy) {
            Ok(session) => return Ok(session),
            Err(error) => {
                log::warn!("steam: CM {} failed: {error:#}", endpoint.authority());

                // Провайдерский фильтр рвёт TCP/TLS/WebSocket до CM: для
                // 443-эндпоинтов помечаем домен и поднимаем прокси-путь.
                // Отказ CM в logon (eresult 20/48) транспортом не считается.
                let message = format!("{error:#}");
                if !via_proxy && endpoint.port == 443 && proxy::classify_transport_error(&message) {
                    let url = format!("https://{}/", endpoint.host);
                    if proxy::report_url_failure(&url, &message) && proxy_wait.is_none() {
                        proxy_wait = Some((endpoint.host.clone(), url));
                    }
                }
                last_error = Some(error);
            }
        }
    }

    if let Some((proxy_host, url)) = proxy_wait
        && proxy::wait_for_url(&url, STEAM_PROXY_WAIT)
    {
        // Пул проверен на первом 443-домене; остальные хосты помечаем как
        // заблокированные без нового скана — локальный SOCKS использует тот
        // же пул как fallback. Больше трёх попыток не делаем, чтобы не
        // задерживать меню при мёртвом наборе прокси.
        let mut candidates: Vec<&CmEndpoint> = servers
            .iter()
            .filter(|endpoint| endpoint.port == 443 && endpoint.host == proxy_host)
            .collect();
        for endpoint in servers.iter().filter(|endpoint| endpoint.port == 443) {
            if endpoint.host != proxy_host
                && !candidates
                    .iter()
                    .any(|candidate| candidate.host == endpoint.host)
            {
                candidates.push(endpoint);
            }
            if candidates.len() >= 3 {
                break;
            }
        }

        for endpoint in candidates {
            if endpoint.host != proxy_host {
                proxy::confirm_blocked(&format!("https://{}/", endpoint.host));
            }
            match open_session_at(endpoint, true) {
                Ok(session) => return Ok(session),
                Err(error) => {
                    log::warn!(
                        "steam: CM {} via proxy failed: {error:#}",
                        endpoint.authority()
                    );
                    last_error = Some(error);
                }
            }
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow!("steam: no CM servers available")))
}

fn open_session_at(endpoint: &CmEndpoint, via_proxy: bool) -> Result<CmSession> {
    // Рукопожатие CM — тоже HTTP-запрос (GET /cmsocket/), поэтому повторный
    // заход к тому же хосту выдерживает общий интервал по домену.
    http_profile::throttle_host(&endpoint.host);
    let stream = WsStream::connect(&endpoint.host, endpoint.port, via_proxy)
        .with_context(|| format!("steam: connect to CM {}", endpoint.authority()))?;

    let mut session = CmSession {
        stream,
        steam_id: 0,
        session_id: 0,
        next_job: 0,
    };

    // WebSocket-CM работает поверх TLS и не делает ChannelEncrypt: SteamKit
    // сразу шлёт `ClientHello`, затем `ClientLogon`, как SteamCMD.
    let mut hello = ProtoWriter::new();
    hello.u64(1, u64::from(PROTOCOL_VERSION));
    session.send_proto(EMsg::ClientHello as u32, &hello.data, None, None)?;

    let mut logon = ProtoWriter::new();
    logon.u64(1, u64::from(PROTOCOL_VERSION));
    logon.u64(5, u64::from(client_package_version()));

    session.steam_id = ANON_STEAM_ID;
    session.send_proto(EMsg::ClientLogon as u32, &logon.data, None, None)?;

    let response =
        session.read_until(|message| message.emsg == EMsg::ClientLogOnResponse as u32)?;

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

fn cm_servers() -> Vec<CmEndpoint> {
    let mut ranked: Vec<(f64, CmEndpoint)> = Vec::new();
    let body = steam_http_get_with(CM_LIST_URL, Some(STEAM_HTTP_BUDGET))
        .and_then(|bytes| String::from_utf8(bytes).context("steam: CM list is not UTF-8"));

    match body {
        Ok(body) => match serde_json::from_str::<serde_json::Value>(&body) {
            Ok(json) => {
                if let Some(list) = json
                    .get("response")
                    .and_then(|response| response.get("serverlist"))
                    .and_then(|list| list.as_array())
                {
                    for entry in list {
                        // Новый формат — объекты `{endpoint, type, load}`;
                        // строку оставляем для совместимости со старым API.
                        let (raw, kind, load) = match entry {
                            serde_json::Value::String(value) => (value.as_str(), "websockets", 0.0),
                            serde_json::Value::Object(map) => {
                                let raw = map
                                    .get("endpoint")
                                    .and_then(|value| value.as_str())
                                    .unwrap_or_default();
                                let kind = map
                                    .get("type")
                                    .and_then(|value| value.as_str())
                                    .unwrap_or("websockets");
                                let load = map
                                    .get("load")
                                    .and_then(|value| value.as_f64())
                                    .or_else(|| {
                                        map.get("wtd_load").and_then(|value| value.as_f64())
                                    })
                                    .unwrap_or(0.0);
                                (raw, kind, load)
                            }
                            _ => continue,
                        };
                        // Netfilter (старый TCP) больше не пускает анонимный
                        // вход; ему нужен именно WebSocket.
                        if kind == "netfilter" {
                            continue;
                        }
                        if let Some(endpoint) = parse_cm_endpoint(raw) {
                            ranked.push((load, endpoint));
                        }
                    }
                }
            }
            Err(error) => log::warn!("steam: bad CM list JSON: {error}"),
        },
        Err(error) => log::warn!("steam: CM list unavailable: {error:#}"),
    }

    ranked.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut endpoints: Vec<CmEndpoint> = Vec::new();
    for (_, endpoint) in ranked {
        if !endpoints.contains(&endpoint) {
            endpoints.push(endpoint);
        }
    }
    for (host, port) in FALLBACK_CM_ENDPOINTS {
        let endpoint = CmEndpoint {
            host: host.to_string(),
            port,
        };
        if !endpoints.contains(&endpoint) {
            endpoints.push(endpoint);
        }
    }

    // Каждый WebSocket-CM-хост Valve слушает и на 443: без этого варианта
    // прокси-пул (порты 80/443) не смог бы поднять сеанс, если Steam API
    // недоступен, а прямые TCP/TLS до CM режет провайдер.
    for host in endpoints
        .iter()
        .map(|endpoint| endpoint.host.clone())
        .collect::<Vec<_>>()
    {
        let endpoint = CmEndpoint { host, port: 443 };
        if !endpoints.contains(&endpoint) {
            endpoints.push(endpoint);
        }
    }

    // 443-эндпоинты первыми: они поддержаны и прокси-пулом (порты 80/443),
    // а напрямую работают так же, как остальные WebSocket-CM.
    endpoints.sort_by_key(|endpoint| endpoint.port != 443);
    endpoints
}

// ───────────────────────────── HTTP / CDN ─────────────────────────────

/// Агент HTTP для Steam API/CDN с маршрутом direct или через локальный SOCKS5.
/// Как и `core.net`, профиль Chrome даёт IPv4-first резолв и ограниченный DNS.
fn http_agent_for(route: Route, overall: Option<Duration>) -> Result<ureq::Agent> {
    let builder = http_profile::agent_builder()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30));
    let builder = match overall {
        Some(budget) => builder.timeout(budget.max(Duration::from_millis(1))),
        None => builder,
    };

    if route == Route::Proxy
        && let Some(local) = proxy::local_socks_url()
    {
        match ureq::Proxy::new(&local) {
            Ok(proxy) => return Ok(builder.proxy(proxy).build()),
            Err(error) => log::warn!("steam: bad local proxy url {local}: {error}"),
        }
    }

    Ok(builder.build())
}

fn http_get_bytes(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>> {
    // Steam API, манифесты и параллельные чанки CDN идут через тот же лимит.
    http_profile::throttle_url(url);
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
            bail!(
                "steam: HTTP {code} for {url}: {}",
                text.chars().take(120).collect::<String>()
            )
        }
        Err(error) => bail!("steam: HTTP failure for {url}: {error}"),
    }
}

/// HTTP GET с той же политикой прокси, что у `core.net.fetch`: первый проход
/// напрямую, при транспортном сбое или 403/451 — повтор через локальный SOCKS.
fn steam_http_get_with(url: &str, overall: Option<Duration>) -> Result<Vec<u8>> {
    let budget = overall.unwrap_or(Duration::from_secs(120));
    let deadline = Instant::now() + budget;
    let mut route = proxy::route_for_url(url);
    let mut direct_failed = false;
    let mut wait_done = false;

    for attempt in 1..=3 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("steam: HTTP deadline exceeded for {url}");
        }
        let agent = http_agent_for(route, overall.map(|value| value.min(remaining)))?;

        match http_get_bytes(&agent, url) {
            Ok(bytes) => {
                if route == Route::Proxy && direct_failed {
                    proxy::confirm_blocked(url);
                } else if route == Route::Direct {
                    proxy::confirm_direct(url);
                }
                return Ok(bytes);
            }
            Err(error) => {
                if attempt >= 3 || deadline.saturating_duration_since(Instant::now()).is_zero() {
                    return Err(error);
                }
                let message = format!("{error:#}");
                let transport_blocked = proxy::classify_transport_error(&message)
                    && !message.contains("interrupted at")
                    && !message.contains("body ended at");
                if route == Route::Direct
                    && (transport_blocked
                        || message.contains("HTTP 403")
                        || message.contains("HTTP 451"))
                    && proxy::report_url_failure(url, &message)
                {
                    log::warn!("steam: {url} blocked directly, retrying through proxy: {message}");
                    route = Route::Proxy;
                    direct_failed = true;
                    if !wait_done {
                        proxy::wait_for_url(url, STEAM_PROXY_WAIT.min(remaining));
                        wait_done = true;
                    }
                    continue;
                }
                if route == Route::Proxy {
                    continue;
                }
                return Err(error);
            }
        }
    }

    bail!("steam: HTTP retries exhausted for {url}")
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
    if let Ok(bytes) = steam_http_get_with(
        "https://api.steampowered.com/IContentServerDirectoryService/GetServersForSteamPipe/v1/?cell_id=0&max_servers=10",
        Some(STEAM_HTTP_BUDGET),
    ) && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && let Some(servers) = json
            .get("response")
            .and_then(|response| response.get("servers"))
            .and_then(|servers| servers.as_array())
    {
        for server in servers {
            let Some(host) = server.get("host").and_then(|host| host.as_str()) else {
                continue;
            };
            let scheme = if server.get("https_support").and_then(|value| value.as_str())
                == Some("mandatory")
            {
                "https"
            } else {
                "http"
            };
            result.push(CdnHost {
                scheme,
                host: host.to_string(),
            });
        }
    }

    for (scheme, host) in fallback {
        result.push(CdnHost {
            scheme,
            host: host.to_string(),
        });
    }

    result.dedup_by(|left, right| left.host == right.host);
    result
}

fn download_manifest(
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
        match steam_http_get_with(&url, None) {
            Ok(bytes) => return Ok(bytes),
            Err(error) => last_error = Some(error),
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow!("steam: no CDN for depot {depot_id}")))
}

fn download_chunk(hosts: &[CdnHost], depot_id: u32, sha: &str, dest: &Path) -> Result<()> {
    let mut last_error = None;

    for host in hosts.iter().take(CDN_ATTEMPTS) {
        let url = format!(
            "{}://{}/depot/{}/chunk/{}",
            host.scheme, host.host, depot_id, sha
        );
        match steam_http_get_with(&url, None) {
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
    let bytes = data
        .get(*pos..end)
        .ok_or_else(|| anyhow!("steam: truncated manifest"))?;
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
                if app.missing_token {
                    " (missing token)"
                } else {
                    ""
                }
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
        let app_name = vdf_str(common, "name")
            .unwrap_or("Steam Proton")
            .to_string();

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
            let Some(depot) = depot.section() else {
                continue;
            };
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
            let Some(branch_node) = branch_node.section() else {
                continue;
            };
            // Debug-сборки Proton весят 5+ GB и не нужны как обычный runner.
            if branch.contains("debug") {
                continue;
            }
            let Some(manifest) = manifests.get(branch.as_str()).and_then(Vdf::section) else {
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

    fs::create_dir_all(dest_path).with_context(|| format!("steam: create destination {dest}"))?;
    fs::create_dir_all(temp_path).with_context(|| format!("steam: create cache {temp}"))?;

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
        if let Some(donor) =
            vdf_str(depot, "depotfromapp").and_then(|value| value.parse::<u32>().ok())
        {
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
        let Some(depot) = depot.section() else {
            continue;
        };
        let depot_id: u32 = depot_id.parse()?;
        let donor = vdf_str(depot, "depotfromapp").and_then(|value| value.parse::<u32>().ok());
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

        let request_code =
            session.manifest_request_code(key_app_id, depot_id, manifest_id, branch)?;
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

    let hosts = cdn_hosts();

    let mut manifests: Vec<Manifest> = Vec::new();
    for plan in &plans {
        let raw = download_manifest(&hosts, plan.depot_id, plan.manifest_id, plan.request_code)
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
                manifest
                    .files
                    .iter()
                    .any(|file| file.chunks.iter().any(|chunk| hex(&chunk.sha) == *sha))
            })
            .map(|manifest| manifest.depot_id)
            .ok_or_else(|| anyhow!("steam: chunk {sha} is not present in any manifest"))?;

        let dir = chunk_dirs.entry(depot_id).or_insert_with(|| {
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
                for job in jobs.iter().skip(index).step_by(workers) {
                    match download_chunk(hosts, job.depot_id, &job.sha, &job.path) {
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
                ChunkEvent::Progress {
                    depot_id,
                    compressed_size,
                } => {
                    transferred += u64::from(compressed_size);
                    let percent = if total_download == 0 {
                        100
                    } else {
                        (transferred as f64 / total_download as f64 * 100.0) as u32
                    };

                    if percent != last_percent {
                        last_percent = percent;
                        let mut payload =
                            Progress::new("download").with_bytes(total_download, transferred);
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
    let total_files = manifests
        .iter()
        .map(|manifest| manifest.files.len() as u64)
        .sum::<u64>();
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
                let link = file
                    .linktarget
                    .trim_end_matches(['\0', ' ', '\n', '\t', '\r'])
                    .replace('\\', "/");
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
                    let decrypted =
                        decrypt_chunk(&encrypted, &plan_key(&plans, manifest.depot_id)?)?;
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
        bail!("steam: absolute manifest path {relative}");
    }
    if relative
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        bail!("steam: unsafe manifest path {relative}");
    }

    Ok(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cm_endpoint_forms() {
        assert_eq!(
            parse_cm_endpoint("cmp1-fra1.steamserver.net:27018"),
            Some(CmEndpoint {
                host: "cmp1-fra1.steamserver.net".to_string(),
                port: 27018,
            })
        );
        assert_eq!(
            parse_cm_endpoint("[::1]:443"),
            Some(CmEndpoint {
                host: "::1".to_string(),
                port: 443,
            })
        );
        assert_eq!(parse_cm_endpoint("no-port"), None);
        assert_eq!(parse_cm_endpoint("host:0"), None);
        assert_eq!(parse_cm_endpoint(""), None);
    }

    #[test]
    fn parses_client_manifest_version() {
        let manifest = "\"steamrt64\"\n{\n\t\"version\"\t\t\"1794537082\"\n\t\"part\" { \"version\" \"1\" }\n}\n";
        assert_eq!(parse_manifest_version(manifest), Some(1794537082));
        assert_eq!(parse_manifest_version("\"version\" \"abc\""), None);
        assert_eq!(parse_manifest_version(""), None);
    }
}
