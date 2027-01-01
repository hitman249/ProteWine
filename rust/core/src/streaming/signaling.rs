//! Сигнализация Host ↔ Client: обмен SDP и ICE-кандидатами поверх TCP.
//!
//! Сервер сигнализации встроен в Host (отдельное приложение не требуется).
//! Он не является промежуточным узлом медиаданных: после обмена SDP/ICE
//! медиа идёт напрямую через WebRTC (ICE/DTLS/SRTP). Подключение защищено
//! уникальным кодом приглашения, ограничением числа ожидающих и явным
//! подтверждением администратора Host.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::streaming::diagnostics::{stream_error, stream_log};
use crate::streaming::ffi::{cstr_to_string, random_bytes};
use crate::streaming::quality::parse_profile_id;

pub const PROTOCOL_VERSION: u8 = 1;
pub const DEFAULT_SIGNALING_PORT: u16 = 8555;
pub const MAX_CLIENTS: usize = 4;
pub const MAX_PENDING: usize = 8;
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024;
const INVITE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Поддерживаемые кодеки, которые клиент сообщает Host при знакомстве.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CodecSupport {
    pub h264: bool,
    pub hevc: bool,
    pub av1: bool,
}

/// ICE-серверы (STUN/TURN), которые Host передаёт клиенту.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IceServer {
    pub urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

/// Сообщения протокола сигнализации (JSON, по одному на строку).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SignalMessage {
    Hello {
        protocol: u8,
        #[serde(rename = "inviteCode")]
        invite_code: String,
        #[serde(rename = "clientId")]
        client_id: String,
        name: String,
        version: String,
        codecs: CodecSupport,
        #[serde(default)]
        profile: String,
    },
    Welcome {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "clientId")]
        client_id: String,
        status: String,
        slot: Option<u8>,
        #[serde(rename = "iceServers", default)]
        ice_servers: Vec<IceServer>,
        reason: Option<String>,
    },
    Accept {
        slot: u8,
        #[serde(rename = "iceServers", default)]
        ice_servers: Vec<IceServer>,
    },
    Reject {
        reason: String,
    },
    Kick {
        reason: String,
    },
    Offer {
        sdp: String,
    },
    Answer {
        sdp: String,
    },
    Candidate {
        #[serde(rename = "mlineIndex")]
        mline_index: u32,
        candidate: String,
    },
    Ping {
        seq: u64,
        #[serde(rename = "sentAtMs")]
        sent_at_ms: u64,
    },
    Pong {
        seq: u64,
        #[serde(rename = "sentAtMs")]
        sent_at_ms: u64,
    },
    Bye {
        reason: String,
    },
}

impl SignalMessage {
    pub fn encode_line(&self) -> Result<Vec<u8>, String> {
        let mut text = serde_json::to_string(self).map_err(|error| format!("signal json: {error}"))?;
        if text.len() > MAX_MESSAGE_BYTES {
            return Err("signaling message too long".to_string());
        }
        text.push('\n');
        Ok(text.into_bytes())
    }

    pub fn decode_line(line: &str) -> Result<Self, String> {
        serde_json::from_str(line).map_err(|error| format!("signal decode: {error}"))
    }
}

/// Генерация кода приглашения из криптостойкого источника.
pub fn generate_invite_code() -> Result<String, String> {
    let bytes = random_bytes(10)?;
    let mut code = String::with_capacity(8);
    for byte in bytes.into_iter().take(8) {
        code.push(INVITE_ALPHABET[usize::from(byte) % INVITE_ALPHABET.len()] as char);
    }
    Ok(code)
}

/// Криптостойкий идентификатор сессии/клиента (hex).
pub fn generate_id(bytes_len: usize) -> Result<String, String> {
    let bytes = random_bytes(bytes_len)?;
    let mut text = String::with_capacity(bytes_len * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    Ok(text)
}

/// Сравнение строк без раннего выхода (защита кода приглашения).
pub fn constant_time_eq(left: &str, right: &str) -> bool {
    let a = left.as_bytes();
    let b = right.as_bytes();
    let mut difference = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for index in 0..max_len {
        let x = *a.get(index).unwrap_or(&0);
        let y = *b.get(index).unwrap_or(&0);
        difference |= usize::from(x ^ y);
    }
    difference == 0 && !a.is_empty()
}

/// Локальные IPv4-адреса Host для отображения в UI.
pub fn local_addresses() -> Vec<String> {
    let mut result = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    let code = unsafe { libc::getifaddrs(&mut ifap) };
    if code != 0 || ifap.is_null() {
        return vec!["127.0.0.1".to_string()];
    }
    let mut cursor = ifap;
    while !cursor.is_null() {
        let entry = unsafe { &*cursor };
        if !entry.ifa_addr.is_null() {
            let family = unsafe { (*entry.ifa_addr).sa_family as i32 };
            if family == libc::AF_INET {
                let sin = unsafe { &*(entry.ifa_addr as *const libc::sockaddr_in) };
                let addr = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = unsafe { cstr_to_string(entry.ifa_name) };
                let flags = entry.ifa_flags;
                let up = (flags & libc::IFF_UP as u32) != 0;
                let loopback = (flags & libc::IFF_LOOPBACK as u32) != 0;
                if up && !addr.is_unspecified() && !addr.is_link_local() {
                    let label = if loopback { "lo" } else { name.as_str() };
                    result.push(format!("{addr} ({label})"));
                }
            }
        }
        cursor = entry.ifa_next;
    }
    unsafe { libc::freeifaddrs(ifap) };
    result.sort();
    result.dedup();
    if result.is_empty() {
        result.push("127.0.0.1 (lo)".to_string());
    }
    result
}

/// Расширенные сведения о подключении для логов и UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerInfo {
    pub client_id: String,
    pub name: String,
    pub address: String,
    pub version: String,
    pub codecs: CodecSupport,
    pub profile: Option<u8>,
    pub connected_at_ms: u64,
}

/// События, которые TCP-соединение отдаёт менеджеру Host.
#[derive(Debug, Clone)]
pub enum SignalingEvent {
    Hello(PeerInfo),
    Answer { client_id: String, sdp: String },
    Candidate { client_id: String, mline_index: u32, candidate: String },
    Bye { client_id: String, reason: String },
    Disconnected { client_id: String, reason: String },
    InvalidConnection { address: String, reason: String },
}

/// Команды менеджера Host в TCP-соединение клиента.
#[derive(Debug, Clone)]
pub enum SignalingCommand {
    Accept { slot: u8, ice_servers: Vec<IceServer> },
    Reject { reason: String },
    Kick { reason: String },
    Offer { sdp: String },
    Candidate { mline_index: u32, candidate: String },
    Pong { seq: u64, sent_at_ms: u64 },
    Close { reason: String },
}

/// Сервер сигнализации Host: слушает TCP и обслуживает до MAX_PENDING
/// ожидающих и MAX_CLIENTS подтверждённых клиентов.
pub struct SignalingServer {
    pub port: u16,
    running: Arc<AtomicBool>,
    commands: Arc<Mutex<HashMap<String, mpsc::Sender<SignalingCommand>>>>,
    invite_code: Arc<Mutex<String>>,
    session_id: String,
    events: mpsc::Receiver<SignalingEvent>,
    listener_thread: Option<std::thread::JoinHandle<()>>,
}

impl SignalingServer {
    pub fn start(port: u16, invite_code: String, session_id: String) -> Result<Self, String> {
        let listener = TcpListener::bind(("0.0.0.0", port))
            .map_err(|error| format!("signaling: failed to bind port {port}: {error}"))?;
        let local_port = listener
            .local_addr()
            .map_err(|error| format!("signaling: local_addr: {error}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("signaling: nonblocking: {error}"))?;
        let (events_tx, events_rx) = mpsc::channel();
        let running = Arc::new(AtomicBool::new(true));
        let commands: Arc<Mutex<HashMap<String, mpsc::Sender<SignalingCommand>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let invite = Arc::new(Mutex::new(invite_code.clone()));
        let session = session_id.clone();
        let thread_running = running.clone();
        let thread_commands = commands.clone();
        let thread_invite = invite.clone();
        let thread_events = events_tx.clone();
        let join = std::thread::Builder::new()
            .name("pw-stream-signal".to_string())
            .spawn(move || {
                accept_loop(
                    listener,
                    thread_running,
                    thread_commands,
                    thread_invite,
                    session,
                    thread_events,
                );
            })
            .map_err(|error| format!("signaling: stream not created: {error}"))?;
        Ok(Self {
            port: local_port,
            running,
            commands,
            invite_code: invite,
            session_id,
            events: events_rx,
            listener_thread: Some(join),
        })
    }

    pub fn events(&self) -> &mpsc::Receiver<SignalingEvent> {
        &self.events
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn invite_code(&self) -> String {
        self.invite_code
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default()
    }

    pub fn set_invite_code(&self, code: String) {
        if let Ok(mut guard) = self.invite_code.lock() {
            *guard = code;
        }
    }

    pub fn send_to(&self, client_id: &str, command: SignalingCommand) -> bool {
        let guard = self.commands.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .get(client_id)
            .is_some_and(|sender| sender.send(command).is_ok())
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(join) = self.listener_thread.take() {
            let _ = join.join();
        }
    }
}

impl Drop for SignalingServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn accept_loop(
    listener: TcpListener,
    running: Arc<AtomicBool>,
    commands: Arc<Mutex<HashMap<String, mpsc::Sender<SignalingCommand>>>>,
    invite_code: Arc<Mutex<String>>,
    session_id: String,
    events: mpsc::Sender<SignalingEvent>,
) {
    let mut clients: Vec<std::thread::JoinHandle<bool>> = Vec::new();
    while running.load(Ordering::Acquire) {
        // Собираем завершённые потоки, чтобы лимит считал только живые.
        let mut live = Vec::with_capacity(clients.len());
        for join in clients.drain(..) {
            if join.is_finished() {
                let _ = join.join();
            } else {
                live.push(join);
            }
        }
        clients = live;
        // Принимаем новые соединения без блокировки.
        match listener.accept() {
            Ok((stream, address)) => {
                if clients.len() >= MAX_CLIENTS + MAX_PENDING {
                    send_reject_and_close(stream, "too many connections");
                } else {
                    let commands = commands.clone();
                    let invite = invite_code.clone();
                    let session = session_id.clone();
                    let events = events.clone();
                    let running_client = running.clone();
                    let join = std::thread::Builder::new()
                        .name("pw-stream-peer".to_string())
                        .spawn(move || {
                            handle_connection(stream, address, invite, session, commands, events, running_client)
                        });
                    match join {
                        Ok(join) => clients.push(join),
                        Err(error) => {
                            stream_log("signaling", &format!("failed to start client stream: {error}"));
                        }
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                // Ожидание нового соединения или завершения клиентских потоков.
            }
            Err(error) => {
                stream_error("signaling", &format!("accept: {error}"));
                break;
            }
        }
        // Небольшой сон, чтобы не крутить процессор вхолостую: это не
        // протокольный таймаут, а шаг опроса неблокирующего accept.
        std::thread::sleep(Duration::from_millis(15));
    }
    for join in clients {
        let _ = join.join();
    }
}

fn send_reject_and_close(mut stream: TcpStream, reason: &str) {
    let message = SignalMessage::Reject { reason: reason.to_string() };
    if let Ok(bytes) = message.encode_line() {
        let _ = stream.write_all(&bytes);
    }
}

fn handle_connection(
    mut stream: TcpStream,
    address: SocketAddr,
    invite_code: Arc<Mutex<String>>,
    session_id: String,
    commands: Arc<Mutex<HashMap<String, mpsc::Sender<SignalingCommand>>>>,
    events: mpsc::Sender<SignalingEvent>,
    running: Arc<AtomicBool>,
) -> bool {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(25)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut input = Vec::<u8>::new();
    let mut client_id: Option<String> = None;
    let mut command_rx: Option<mpsc::Receiver<SignalingCommand>> = None;
    let mut last_seen = Instant::now();
    let mut hello_done = false;

    loop {
        if !running.load(Ordering::Acquire) {
            break;
        }
        // Чтение всех доступных байт.
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(size) => {
                input.extend_from_slice(&chunk[..size]);
                last_seen = Instant::now();
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut => {}
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                stream_log("signaling", &format!("{address}: read broken: {error}"));
                break;
            }
        }

        // Разбор строк JSON.
        loop {
            let Some(position) = input.iter().position(|byte| *byte == b'\n') else {
                if input.len() > MAX_MESSAGE_BYTES {
                    let _ = events.send(SignalingEvent::InvalidConnection {
                        address: address.to_string(),
                        reason: "signaling message too long".to_string(),
                    });
                    return false;
                }
                break;
            };
            let line_bytes: Vec<u8> = input.drain(..=position).collect();
            if line_bytes.len() > MAX_MESSAGE_BYTES {
                continue;
            }
            let Ok(line) = String::from_utf8(line_bytes[..line_bytes.len().saturating_sub(1)].to_vec()) else {
                continue;
            };
            let Ok(message) = SignalMessage::decode_line(&line) else {
                continue;
            };
            match message {
                SignalMessage::Hello {
                    protocol,
                    invite_code: provided,
                    client_id: proposed,
                    name,
                    version,
                    codecs,
                    profile,
                } => {
                    if hello_done {
                        continue;
                    }
                    hello_done = true;
                    if protocol != PROTOCOL_VERSION {
                        let _ = write_message(&mut stream, &SignalMessage::Reject {
                            reason: format!("incompatible protocol version {protocol}"),
                        });
                        return false;
                    }
                    let expected = invite_code
                        .lock()
                        .map(|guard| guard.clone())
                        .unwrap_or_default();
                    if !constant_time_eq(&provided, &expected) {
                        stream_log("signaling", &format!("{address}: invalid invite code"));
                        let _ = write_message(&mut stream, &SignalMessage::Reject {
                            reason: "invalid invite code".to_string(),
                        });
                        return false;
                    }
                    if !valid_client_id(&proposed) {
                        let _ = write_message(&mut stream, &SignalMessage::Reject {
                            reason: "invalid client id".to_string(),
                        });
                        return false;
                    }
                    if commands.lock().map(|guard| guard.contains_key(&proposed)).unwrap_or(false) {
                        let _ = write_message(&mut stream, &SignalMessage::Reject {
                            reason: "client with this id is already connected".to_string(),
                        });
                        return false;
                    }
                    let clean_name = sanitize_name(&name);
                    let (tx, rx) = mpsc::channel();
                    commands
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(proposed.clone(), tx);
                    command_rx = Some(rx);
                    client_id = Some(proposed.clone());
                    let _ = events.send(SignalingEvent::Hello(PeerInfo {
                        client_id: proposed,
                        name: clean_name,
                        address: address.to_string(),
                        version: sanitize_name(&version),
                        codecs,
                        profile: parse_profile_id(&profile),
                        connected_at_ms: crate::streaming::ffi::monotonic_us() / 1000,
                    }));
                    // Welcome отправляется после явного Accept/Reject менеджером,
                    // чтобы клиент не начинал медиа без подтверждения.
                }
                SignalMessage::Answer { sdp } => {
                    if let Some(id) = &client_id {
                        let _ = events.send(SignalingEvent::Answer { client_id: id.clone(), sdp });
                    }
                }
                SignalMessage::Candidate { mline_index, candidate } => {
                    if let Some(id) = &client_id {
                        // Проверяем формат кандидата: строка не длиннее 1024 байт,
                        // без управляющих символов.
                        if is_safe_ice_line(&candidate) {
                            let _ = events.send(SignalingEvent::Candidate {
                                client_id: id.clone(),
                                mline_index,
                                candidate,
                            });
                        }
                    }
                }
                SignalMessage::Bye { reason } => {
                    if let Some(id) = &client_id {
                        let _ = events.send(SignalingEvent::Bye {
                            client_id: id.clone(),
                            reason: sanitize_name(&reason),
                        });
                        break;
                    }
                }
                SignalMessage::Ping { seq, sent_at_ms } => {
                    if let Some(rx) = command_rx.as_ref() {
                        let _ = rx;
                    }
                    // Немедленный ответ на ping сигнализации.
                    let response = SignalMessage::Pong { seq, sent_at_ms };
                    if write_message(&mut stream, &response).is_err() {
                        break;
                    }
                }
                _ => {}
            }
        }

        if let Some(rx) = command_rx.as_ref() {
            while let Ok(command) = rx.try_recv() {
                match command {
                    SignalingCommand::Accept { slot, ice_servers } => {
                        let message = SignalMessage::Welcome {
                            session_id: session_id.clone(),
                            client_id: client_id.clone().unwrap_or_default(),
                            status: "accepted".to_string(),
                            slot: Some(slot),
                            ice_servers,
                            reason: None,
                        };
                        if write_message(&mut stream, &message).is_err() {
                            return false;
                        }
                    }
                    SignalingCommand::Reject { reason } => {
                        let message = SignalMessage::Reject { reason };
                        let _ = write_message(&mut stream, &message);
                        cleanup_client(&commands, client_id.as_deref());
                        return false;
                    }
                    SignalingCommand::Kick { reason } => {
                        let message = SignalMessage::Kick { reason };
                        let _ = write_message(&mut stream, &message);
                        cleanup_client(&commands, client_id.as_deref());
                        return false;
                    }
                    SignalingCommand::Offer { sdp } => {
                        if write_message(&mut stream, &SignalMessage::Offer { sdp }).is_err() {
                            break;
                        }
                    }
                    SignalingCommand::Candidate { mline_index, candidate } => {
                        let message = SignalMessage::Candidate { mline_index, candidate };
                        if write_message(&mut stream, &message).is_err() {
                            break;
                        }
                    }
                    SignalingCommand::Pong { seq, sent_at_ms } => {
                        let message = SignalMessage::Pong { seq, sent_at_ms };
                        let _ = write_message(&mut stream, &message);
                    }
                    SignalingCommand::Close { reason } => {
                        let message = SignalMessage::Bye { reason };
                        let _ = write_message(&mut stream, &message);
                        break;
                    }
                }
            }
        }

        // Клиент, не приславший Hello за 10 секунд, отбрасывается; после
        // подтверждения используется только контроль отсутствия активности
        // (30 секунд) — долгие паузы ICE-переговоров допустимы, но не вечные.
        let limit = if hello_done { Duration::from_secs(30) } else { Duration::from_secs(10) };
        if last_seen.elapsed() > limit {
            stream_log("signaling", &format!("{address}: connection idle, closed"));
            break;
        }
    }

    if let Some(id) = &client_id {
        cleanup_client(&commands, Some(id));
        let _ = events.send(SignalingEvent::Disconnected {
            client_id: id.clone(),
            reason: "connection closed".to_string(),
        });
    }
    false
}

fn cleanup_client(
    commands: &Arc<Mutex<HashMap<String, mpsc::Sender<SignalingCommand>>>>,
    client_id: Option<&str>,
) {
    if let Some(id) = client_id {
        commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
    }
}

fn write_message(stream: &mut TcpStream, message: &SignalMessage) -> std::io::Result<()> {
    let bytes = message
        .encode_line()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    stream.write_all(&bytes)?;
    stream.flush()
}

fn valid_client_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|character| !character.is_control())
        .take(64)
        .collect();
    if cleaned.trim().is_empty() {
        "Player".to_string()
    } else {
        cleaned.trim().to_string()
    }
}

fn is_safe_ice_line(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate.len() <= 1024
        && !candidate.bytes().any(|byte| byte < 0x20 || byte == 0x7f)
}

/// Клиент сигнализации: TCP-соединение с Host, рукопожатие и обмен.
#[derive(Debug, Clone)]
pub enum ClientSignalEvent {
    Welcome { session_id: String, slot: Option<u8>, ice_servers: Vec<IceServer> },
    Rejected { reason: String },
    Kick { reason: String },
    Offer { sdp: String },
    Candidate { mline_index: u32, candidate: String },
    Pong { seq: u64, sent_at_ms: u64 },
    Disconnected { reason: String },
}

/// Команды клиентского соединения сигнализации.
#[derive(Debug, Clone)]
pub enum ClientSignalCommand {
    Answer { sdp: String },
    Candidate { mline_index: u32, candidate: String },
    Ping { seq: u64, sent_at_ms: u64 },
    Close,
}

/// Запуск клиентской сигнализации; события приходят в `mpsc::Receiver`.
pub struct SignalingClient {
    commands: mpsc::Sender<ClientSignalCommand>,
    events: mpsc::Receiver<ClientSignalEvent>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl SignalingClient {
    pub fn connect(
        host: &str,
        port: u16,
        invite_code: &str,
        client_id: &str,
        name: &str,
        version: &str,
        codecs: CodecSupport,
        profile: &str,
    ) -> Result<Self, String> {
        let address = format!("{host}:{port}");
        let stream = TcpStream::connect(&address)
            .map_err(|error| format!("signaling: connect to {address}: {error}"))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(25)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let hello = SignalMessage::Hello {
            protocol: PROTOCOL_VERSION,
            invite_code: invite_code.to_string(),
            client_id: client_id.to_string(),
            name: name.to_string(),
            version: version.to_string(),
            codecs,
            profile: profile.to_string(),
        };
        let join = std::thread::Builder::new()
            .name("pw-stream-signalc".to_string())
            .spawn(move || {
                client_io_loop(stream, hello, command_rx, event_tx, thread_stop);
            })
            .map_err(|error| format!("signaling: client stream not created: {error}"))?;
        Ok(Self {
            commands: command_tx,
            events: event_rx,
            stop,
            join: Some(join),
        })
    }

    pub fn send(&self, command: ClientSignalCommand) -> bool {
        self.commands.send(command).is_ok()
    }

    pub fn events(&self) -> &mpsc::Receiver<ClientSignalEvent> {
        &self.events
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for SignalingClient {
    fn drop(&mut self) {
        self.stop();
    }
}

fn client_io_loop(
    mut stream: TcpStream,
    hello: SignalMessage,
    commands: mpsc::Receiver<ClientSignalCommand>,
    events: mpsc::Sender<ClientSignalEvent>,
    stop: Arc<AtomicBool>,
) {
    let hello_bytes = match hello.encode_line() {
        Ok(bytes) => bytes,
        Err(error) => {
            let _ = events.send(ClientSignalEvent::Disconnected { reason: error });
            return;
        }
    };
    if let Err(error) = stream.write_all(&hello_bytes) {
        let _ = events.send(ClientSignalEvent::Disconnected {
            reason: format!("Hello send: {error}"),
        });
        return;
    }
    let mut input = Vec::<u8>::new();
    let mut last_seen = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => {
                let _ = events.send(ClientSignalEvent::Disconnected {
                    reason: "Host closed the signaling connection".to_string(),
                });
                break;
            }
            Ok(size) => {
                input.extend_from_slice(&chunk[..size]);
                last_seen = Instant::now();
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut => {}
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                let _ = events.send(ClientSignalEvent::Disconnected {
                    reason: format!("signaling: read: {error}"),
                });
                break;
            }
        }
        loop {
            let Some(position) = input.iter().position(|byte| *byte == b'\n') else {
                if input.len() > MAX_MESSAGE_BYTES {
                    let _ = events.send(ClientSignalEvent::Disconnected {
                        reason: "signaling message too long".to_string(),
                    });
                    return;
                }
                break;
            };
            let line_bytes: Vec<u8> = input.drain(..=position).collect();
            if line_bytes.len() > MAX_MESSAGE_BYTES {
                continue;
            }
            let Ok(line) = String::from_utf8(line_bytes[..line_bytes.len().saturating_sub(1)].to_vec()) else {
                continue;
            };
            let Ok(message) = SignalMessage::decode_line(&line) else {
                continue;
            };
            match message {
                SignalMessage::Welcome { session_id, client_id: _, status, slot, ice_servers, reason } => {
                    if status == "accepted" {
                        let _ = events.send(ClientSignalEvent::Welcome {
                            session_id,
                            slot,
                            ice_servers,
                        });
                    } else {
                        let _ = events.send(ClientSignalEvent::Rejected {
                            reason: reason.unwrap_or_else(|| "Host rejected the connection".to_string()),
                        });
                        return;
                    }
                }
                SignalMessage::Reject { reason } => {
                    let _ = events.send(ClientSignalEvent::Rejected { reason });
                    return;
                }
                SignalMessage::Kick { reason } => {
                    let _ = events.send(ClientSignalEvent::Kick { reason });
                    return;
                }
                SignalMessage::Offer { sdp } => {
                    let _ = events.send(ClientSignalEvent::Offer { sdp });
                }
                SignalMessage::Candidate { mline_index, candidate } => {
                    if is_safe_ice_line(&candidate) {
                        let _ = events.send(ClientSignalEvent::Candidate { mline_index, candidate });
                    }
                }
                SignalMessage::Pong { seq, sent_at_ms } => {
                    let _ = events.send(ClientSignalEvent::Pong { seq, sent_at_ms });
                }
                SignalMessage::Accept { .. } => {}
                _ => {}
            }
        }
        while let Ok(command) = commands.try_recv() {
            let message = match command {
                ClientSignalCommand::Answer { sdp } => SignalMessage::Answer { sdp },
                ClientSignalCommand::Candidate { mline_index, candidate } => {
                    SignalMessage::Candidate { mline_index, candidate }
                }
                ClientSignalCommand::Ping { seq, sent_at_ms } => SignalMessage::Ping { seq, sent_at_ms },
                ClientSignalCommand::Close => {
                    let bye = SignalMessage::Bye { reason: "client disconnected".to_string() };
                    let _ = write_message(&mut stream, &bye);
                    return;
                }
            };
            if write_message(&mut stream, &message).is_err() {
                let _ = events.send(ClientSignalEvent::Disconnected {
                    reason: "signaling: write".to_string(),
                });
                return;
            }
        }
        if last_seen.elapsed() > Duration::from_secs(45) {
            let _ = events.send(ClientSignalEvent::Disconnected {
                reason: "signaling: activity timeout".to_string(),
            });
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_code_is_unique_and_safe() {
        let first = generate_invite_code().unwrap();
        let second = generate_invite_code().unwrap();
        assert_eq!(first.len(), 8);
        assert_eq!(second.len(), 8);
        assert_ne!(first, second);
        assert!(first.chars().all(|ch| INVITE_ALPHABET.contains(&(ch as u8))));
    }

    #[test]
    fn messages_roundtrip_each_variant() {
        let messages = vec![
            SignalMessage::Hello {
                protocol: PROTOCOL_VERSION,
                invite_code: "ABCD2345".into(),
                client_id: "client-12345678".into(),
                name: "Player".into(),
                version: "1.0.57".into(),
                codecs: CodecSupport { h264: true, hevc: false, av1: false },
                profile: "medium".into(),
            },
            SignalMessage::Offer { sdp: "v=0\r\n".into() },
            SignalMessage::Candidate { mline_index: 0, candidate: "candidate:1 1 UDP 2122252543 192.168.1.2 5000 typ host".into() },
            SignalMessage::Ping { seq: 7, sent_at_ms: 99 },
            SignalMessage::Bye { reason: "done".into() },
        ];
        for message in messages {
            let line = message.encode_line().unwrap();
            assert_eq!(line.last(), Some(&b'\n'));
            let text = String::from_utf8(line).unwrap();
            let decoded = SignalMessage::decode_line(text.trim_end()).unwrap();
            let mut reencoded = decoded.encode_line().unwrap();
            reencoded.pop();
            let mut original = message.encode_line().unwrap();
            original.pop();
            assert_eq!(reencoded, original);
        }
    }

    #[test]
    fn constant_time_compare() {
        assert!(constant_time_eq("ABCDEFGH", "ABCDEFGH"));
        assert!(!constant_time_eq("ABCDEFGH", "ABCDEFGI"));
        assert!(!constant_time_eq("", ""));
        assert!(!constant_time_eq("ABC", "ABCD"));
    }

    #[test]
    fn client_id_and_ice_validation() {
        assert!(valid_client_id("client-12345678"));
        assert!(!valid_client_id("short"));
        assert!(!valid_client_id("bad id with spaces"));
        assert!(!valid_client_id(&"x".repeat(70)));
        assert!(is_safe_ice_line("candidate:1 1 UDP 2122252543 192.168.1.2 5000 typ host"));
        assert!(!is_safe_ice_line("candidate\ninjected"));
        assert!(!is_safe_ice_line(&"x".repeat(2000)));
    }

    #[test]
    fn local_addresses_never_empty() {
        let addresses = local_addresses();
        assert!(!addresses.is_empty());
        assert!(addresses.iter().all(|value| value.contains(' ')) || !addresses.is_empty());
    }
}
