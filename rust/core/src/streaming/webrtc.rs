//! WebRTC-транспорт через `webrtcbin` (GStreamer только как ICE/DTLS-SRTP/
//! RTP/DataChannel-транспорт, без кодеков и захвата).
//!
//! C-мост `webrtc_shim.c` динамически загружает GStreamer и складывает все
//! события (SDP, ICE, RTP-пакеты, DataChannel, статистика) в очередь.
//! `latency` webrtcbin явно переопределяется (по умолчанию 200 мс недопустимо
//! для игрового стриминга).

use std::ffi::{CStr, c_char, c_int, c_void};

use serde::{Deserialize, Serialize};

use crate::streaming::diagnostics::{NetworkMetrics, stream_error, stream_log};
use crate::streaming::ffi::monotonic_us;

const ERROR_BUF: usize = 256;

const EVENT_SDP_OFFER: c_int = 1;
const EVENT_SDP_ANSWER: c_int = 2;
const EVENT_ICE: c_int = 3;
const EVENT_STATE: c_int = 4;
const EVENT_CHANNEL_OPEN: c_int = 5;
const EVENT_CHANNEL_MSG: c_int = 6;
const EVENT_MEDIA_RTP: c_int = 7;
const EVENT_ERROR: c_int = 8;
const EVENT_CHANNEL_CLOSE: c_int = 9;

pub const CHANNEL_CONTROL: i32 = 0;
pub const CHANNEL_INPUT: i32 = 1;
pub const MEDIA_VIDEO: i32 = 0;
pub const MEDIA_AUDIO: i32 = 1;

pub const DEFAULT_VIDEO_PT: u32 = 96;
pub const DEFAULT_AUDIO_PT: u32 = 111;
/// Начальная задержка jitterbuffer для LAN; WAN-профиль выставляет больше.
/// Начальный jitter buffer для LAN (webrtcbin по умолчанию 200 ms).
pub const DEFAULT_LATENCY_MS: u32 = 2;
/// Начальный jitter buffer при наличии STUN/TURN (WAN).
pub const DEFAULT_WAN_LATENCY_MS: u32 = 8;
/// Допустимый диапазон адаптивного jitter buffer.
pub const MAX_ADAPTIVE_LATENCY_MS: u32 = 20;

/// Диапазон локальных ICE-портов по умолчанию. Фиксированные порты делают
/// проброс на роутере детерминированным: достаточно пробросить UDP (и при
/// желании TCP) `50000-50049` на адрес Host. Переопределяется переменной
/// `PROTEWINE_ICE_PORTS` (`min-max`, один порт или `off` — случайные порты ОС).
pub const DEFAULT_ICE_PORT_MIN: u16 = 50000;
pub const DEFAULT_ICE_PORT_MAX: u16 = 50049;

/// Публичный STUN-сервер по умолчанию: без него ICE знает только локальные
/// адреса и через NAT соединиться не может. Отключается `PROTEWINE_STUN=off`
/// (или пустым значением), заменяется любой строкой вида `stun:host:port`.
pub const DEFAULT_STUN_SERVER: &str = "stun:stun.cloudflare.com:3478";

/// Разобрать `PROTEWINE_ICE_PORTS`: `min-max`, один порт или `off`/`random`.
pub fn parse_ice_port_range(raw: &str) -> Option<(u16, u16)> {
    let text = raw.trim().to_ascii_lowercase();
    if text.is_empty() || text == "off" || text == "none" || text == "random" || text == "0" {
        return None;
    }
    let (min, max) = match text.split_once('-') {
        Some((min, max)) => (min.trim().parse::<u16>().ok()?, max.trim().parse::<u16>().ok()?),
        None => {
            let port = text.parse::<u16>().ok()?;
            (port, port)
        }
    };
    if min == 0 || max < min {
        return None;
    }
    Some((min, max))
}

/// Диапазон локальных ICE-портов из окружения или значение по умолчанию.
pub fn ice_port_range() -> Option<(u16, u16)> {
    match std::env::var("PROTEWINE_ICE_PORTS") {
        Ok(raw) => parse_ice_port_range(&raw),
        Err(_) => Some((DEFAULT_ICE_PORT_MIN, DEFAULT_ICE_PORT_MAX)),
    }
}

/// Строка для логов и UI: `50000-50049` или `random`.
pub fn ice_port_range_label() -> String {
    match ice_port_range() {
        Some((min, max)) if min == max => format!("{min}"),
        Some((min, max)) => format!("{min}-{max}"),
        None => "random".to_string(),
    }
}

/// `off`/`none`/пустая строка отключает ICE-сервер.
fn ice_server_disabled(value: &str) -> bool {
    let text = value.trim().to_ascii_lowercase();
    text.is_empty() || text == "off" || text == "none" || text == "disable"
}

/// Разрешить настройку STUN: явно заданное значение, иначе дефолтный STUN.
/// `Some("off")`/`Some("")` — сознательно выключено (возвращает `None`).
pub fn resolve_stun_server(configured: Option<String>) -> Option<String> {
    match configured.or_else(|| std::env::var("PROTEWINE_STUN").ok()) {
        Some(value) => {
            if ice_server_disabled(&value) {
                None
            } else {
                Some(normalize_ice_url(&value))
            }
        }
        None => Some(DEFAULT_STUN_SERVER.to_string()),
    }
}

/// Разрешить настройку TURN (без дефолтного сервера: нужны адрес и пароль).
pub fn resolve_turn_server(configured: Option<String>) -> Option<String> {
    match configured.or_else(|| std::env::var("PROTEWINE_TURN").ok()) {
        Some(value) => {
            if ice_server_disabled(&value) {
                None
            } else {
                Some(normalize_ice_url(&value))
            }
        }
        None => None,
    }
}

/// ICE-сервер только из переменной окружения (без дефолта): используется в
/// низкоуровневом `WebRtcConfig`, где сетевые дефолты задаёт вызывающий слой.
fn env_ice_server(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(value) if !ice_server_disabled(&value) => Some(normalize_ice_url(&value)),
        _ => None,
    }
}

/// Подобрать jitter buffer по jitter/потерям/RTT: LAN 0..5 ms, WAN 5..20 ms.
/// Значение меняется только заметными ступенями (>= 2 ms), чтобы не дёргать
/// webrtcbin на каждом замере.
pub fn adaptive_latency_ms(jitter_ms: f32, loss_percent: f32, rtt_ms: f32) -> u32 {
    let jitter = jitter_ms.clamp(0.0, 200.0);
    let loss = loss_percent.clamp(0.0, 100.0);
    let rtt = rtt_ms.clamp(0.0, 5000.0);
    let wan = rtt > 30.0 || loss > 0.5 || jitter > 5.0;
    let min = if wan { 5 } else { 0 };
    let max = if wan { MAX_ADAPTIVE_LATENCY_MS } else { 5 };
    let wanted = (jitter * 1.5).ceil() as u32 + if loss > 0.5 { 1 } else { 0 };
    wanted.clamp(min, max)
}

/// Состояние PeerConnection (GstWebRTCPeerConnectionState).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PeerState {
    New,
    Connecting,
    Connected,
    Disconnected,
    Failed,
    Closed,
}

/// Тип ICE-кандидата из его SDP-строки (`typ host|srflx|prflx|relay`).
pub fn candidate_kind(candidate: &str) -> &'static str {
    let tokens: Vec<&str> = candidate.split_whitespace().collect();
    for pair in tokens.windows(2) {
        if pair[0] == "typ" {
            return match pair[1] {
                "host" => "host",
                "srflx" => "srflx",
                "prflx" => "prflx",
                "relay" => "relay",
                _ => "unknown",
            };
        }
    }
    "unknown"
}

/// Для srflx-кандидата вернуть (внешний порт, локальный порт из `rport`).
///
/// Если порты различаются, NAT не сохраняет порт источника: проброс того же
/// диапазона на роутере в таком случае не поможет, нужен UPnP или TURN.
pub fn srflx_port_remap(candidate: &str) -> Option<(u16, u16)> {
    if candidate_kind(candidate) != "srflx" {
        return None;
    }
    let tokens: Vec<&str> = candidate.split_whitespace().collect();
    // Формат: `candidate:<foundation> <component> <protocol> <priority> <ip> <port> typ srflx raddr <ip> rport <port>`
    let mapped = tokens.get(5).and_then(|value| value.parse::<u16>().ok())?;
    let rport_index = tokens.iter().position(|token| *token == "rport")?;
    let local = tokens
        .get(rport_index + 1)
        .and_then(|value| value.parse::<u16>().ok())?;
    Some((mapped, local))
}

/// Состояние ICE-соединения (GstWebRTCICEConnectionState) в читаемом виде.
pub fn ice_connection_label(value: i32) -> &'static str {
    match value {
        0 => "new",
        1 => "checking",
        2 => "connected",
        3 => "completed",
        4 => "failed",
        5 => "disconnected",
        6 => "closed",
        _ => "unknown",
    }
}

/// Состояние сбора ICE-кандидатов (GstWebRTCICEGatheringState).
pub fn ice_gathering_label(value: i32) -> &'static str {
    match value {
        0 => "new",
        1 => "gathering",
        2 => "complete",
        _ => "unknown",
    }
}

impl PeerState {
    pub fn from_i32(value: i32) -> Self {
        match value {
            0 => Self::New,
            1 => Self::Connecting,
            2 => Self::Connected,
            3 => Self::Disconnected,
            4 => Self::Failed,
            5 => Self::Closed,
            _ => Self::New,
        }
    }

    pub fn is_connected(self) -> bool {
        self == Self::Connected
    }
}

#[repr(C)]
struct PwsWebrtcEvent {
    kind: c_int,
    media: c_int,
    payload_type: c_int,
    mline: c_int,
    state: c_int,
    channel: c_int,
    ssrc: u32,
    data: *mut u8,
    size: usize,
    text: *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PwsWebrtcMetrics {
    rtt_ms: f64,
    jitter_ms: f64,
    loss_percent: f64,
    fraction_lost: f64,
    packets_received: u64,
    bytes_received: u64,
    bytes_sent: u64,
    packets_lost: u64,
    have_remote_inbound: c_int,
    have_inbound: c_int,
    have_outbound: c_int,
    connection_state: c_int,
    ice_state: c_int,
    ice_gathering: c_int,
}

unsafe extern "C" {
    fn pws_webrtc_available(err: *mut c_char, err_len: usize) -> c_int;
    fn pws_webrtc_create(
        host: c_int,
        video_pt: u32,
        audio_pt: u32,
        video_ssrc: u32,
        audio_ssrc: u32,
        latency_ms: u32,
        stun: *const c_char,
        turn: *const c_char,
        profile_level_id: *const c_char,
        err: *mut c_char,
        err_len: usize,
    ) -> *mut c_void;
    fn pws_webrtc_destroy(session: *mut c_void);
    fn pws_webrtc_set_remote_sdp(session: *mut c_void, sdp: *const c_char, is_offer: c_int) -> c_int;
    fn pws_webrtc_add_ice(session: *mut c_void, mline: c_int, candidate: *const c_char) -> c_int;
    fn pws_webrtc_push_rtp(session: *mut c_void, media: c_int, data: *const u8, size: usize) -> c_int;
    fn pws_webrtc_rtp_level(session: *mut c_void, media: c_int) -> u64;
    fn pws_webrtc_channel_send(session: *mut c_void, channel: c_int, data: *const u8, size: usize) -> c_int;
    fn pws_webrtc_channel_state(session: *mut c_void, channel: c_int) -> c_int;
    fn pws_webrtc_request_stats(session: *mut c_void);
    fn pws_webrtc_set_latency(session: *mut c_void, latency_ms: u32);
    fn pws_webrtc_get_metrics(session: *mut c_void, out: *mut PwsWebrtcMetrics);
    fn pws_webrtc_connection_state(session: *mut c_void) -> c_int;
    fn pws_webrtc_poll_event(session: *mut c_void, out: *mut PwsWebrtcEvent, timeout_ms: c_int) -> c_int;
    fn pws_webrtc_event_free(event: *mut PwsWebrtcEvent);
    /// Диапазон локальных ICE-портов (0/0 — случайные порты ОС).
    fn pws_webrtc_set_ice_port_range(min_port: u32, max_port: u32);
    /// Есть ли в libnice nice_agent_set_port_range (перехват add_stream).
    fn pws_webrtc_ice_port_range_supported() -> c_int;
    /// Применился ли заданный диапазон хотя бы к одному ICE-стриму.
    fn pws_webrtc_ice_port_range_applied() -> c_int;
}

fn read_err(buf: &[c_char; ERROR_BUF]) -> String {
    let text = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned();
    if text.is_empty() {
        "WebRTC: unknown error".to_string()
    } else {
        text
    }
}

fn zero_err() -> [c_char; ERROR_BUF] {
    [0 as c_char; ERROR_BUF]
}

/// Проверка минимального набора GStreamer/webrtcbin без создания сессии.
pub fn webrtc_available() -> Result<(), String> {
    let mut err = zero_err();
    if unsafe { pws_webrtc_available(err.as_mut_ptr(), ERROR_BUF) } == 0 {
        Ok(())
    } else {
        Err(read_err(&err))
    }
}

/// Конфигурация WebRTC-сессии (Host или Client).
#[derive(Debug, Clone)]
pub struct WebRtcConfig {
    pub host: bool,
    pub video_pt: u32,
    pub audio_pt: u32,
    pub video_ssrc: u32,
    pub audio_ssrc: u32,
    pub latency_ms: u32,
    pub stun_server: Option<String>,
    pub turn_server: Option<String>,
    /// Значение fmtp profile-level-id для H.264 video caps в SDP.
    pub video_profile_level_id: String,
}

/// H.264 profile-level-id для SDP video caps (packetization-mode=1).
/// Уровень считается по числу макроблоков в секунду/кадре так же, как в
/// VA-API shim, чтобы advertisement соответствовал реальному SPS.
pub fn h264_profile_level_id(width: u32, height: u32, fps: u32) -> String {
    let mb_w = width.div_ceil(16).max(1) as u64;
    let mb_h = height.div_ceil(16).max(1) as u64;
    let mb_frame = mb_w * mb_h;
    let mb_per_sec = mb_frame * u64::from(fps.max(1));
    let level: u8 = if mb_per_sec > 2_073_600 || mb_frame > 36_864 {
        62
    } else if mb_per_sec > 983_040 {
        52
    } else if mb_per_sec > 522_240 {
        51
    } else if mb_per_sec > 245_760 || mb_frame > 8_192 {
        42
    } else if mb_per_sec > 108_000 || mb_frame > 3_600 {
        41
    } else {
        40
    };
    format!("6400{level:02x}")
}

/// GStreamer webrtcbin ожидает ICE URL вида `scheme://...`; стандартные
/// записи вида `stun:host` / `turn:user:pass@host` нормализуем к двойному
/// слэшу. URL с уже встроенными credentials не меняем.
pub fn normalize_ice_url(url: &str) -> String {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    // Длинные схемы проверяем первыми (`stuns`/`turns` начинаются с `stun`/`turn`),
    // а хвост берём из исходной строки: логин и пароль TURN регистрозависимы.
    for scheme in ["stuns", "turns", "stun", "turn"] {
        if !lower.starts_with(scheme) {
            continue;
        }
        let rest = &trimmed[scheme.len()..];
        if rest.starts_with("://") {
            return trimmed.to_string();
        }
        if let Some(tail) = rest.strip_prefix(':') {
            return format!("{scheme}://{tail}");
        }
    }
    trimmed.to_string()
}

impl WebRtcConfig {
    pub fn host(video_ssrc: u32, audio_ssrc: u32) -> Self {
        Self {
            host: true,
            video_pt: DEFAULT_VIDEO_PT,
            audio_pt: DEFAULT_AUDIO_PT,
            video_ssrc,
            audio_ssrc,
            latency_ms: DEFAULT_LATENCY_MS,
            stun_server: env_ice_server("PROTEWINE_STUN"),
            turn_server: env_ice_server("PROTEWINE_TURN"),
            video_profile_level_id: "640028".to_string(),
        }
    }

    pub fn client() -> Self {
        Self {
            host: false,
            video_pt: DEFAULT_VIDEO_PT,
            audio_pt: DEFAULT_AUDIO_PT,
            video_ssrc: 0,
            audio_ssrc: 0,
            latency_ms: DEFAULT_LATENCY_MS,
            stun_server: None,
            turn_server: None,
            video_profile_level_id: "640028".to_string(),
        }
    }

    /// Клиентская конфигурация с ICE-серверами, которые Host передал в Welcome.
    pub fn client_with_ice(servers: &[crate::streaming::signaling::IceServer]) -> Self {
        let mut config = Self::client();
        for server in servers {
            for raw_url in &server.urls {
                let url = normalize_ice_url(raw_url);
                let lower = url.to_ascii_lowercase();
                if lower.starts_with("stun:") && config.stun_server.is_none() {
                    config.stun_server = Some(url);
                } else if (lower.starts_with("turn:") || lower.starts_with("turns:"))
                    && config.turn_server.is_none()
                {
                    let (scheme, rest) = url
                        .split_once("://")
                        .map(|(scheme, rest)| (scheme, rest))
                        .unwrap_or((
                            if lower.starts_with("turns:") { "turns" } else { "turn" },
                            url.as_str(),
                        ));
                    let formatted = if rest.contains('@') {
                        format!("{scheme}://{rest}")
                    } else if let (Some(user), Some(pass)) = (&server.username, &server.credential) {
                        format!("{scheme}://{user}:{pass}@{rest}")
                    } else {
                        format!("{scheme}://{rest}")
                    };
                    config.turn_server = Some(formatted);
                }
            }
        }
        if !servers.is_empty() {
            config.latency_ms = DEFAULT_WAN_LATENCY_MS;
        }
        config
    }
}

/// События, которые C-мост передаёт в Rust-сессию.
#[derive(Debug, Clone)]
pub enum TransportEvent {
    SdpOffer(String),
    SdpAnswer(String),
    IceCandidate { mline: i32, candidate: String },
    ConnectionState(i32),
    ChannelOpen(i32),
    ChannelClose(i32),
    ChannelMessage { channel: i32, data: Vec<u8> },
    MediaRtp { media: i32, payload_type: i32, ssrc: u32, data: Vec<u8> },
    Error(String),
}

/// Снимок RTCP/WebRTC статистики.
#[derive(Debug, Clone, Copy, Default)]
pub struct WebRtcMetrics {
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_percent: f32,
    pub fraction_lost: f32,
    pub packets_received: u64,
    pub bytes_received: u64,
    pub bytes_sent: u64,
    pub packets_lost: u64,
    pub have_remote_inbound: bool,
    pub have_inbound: bool,
    pub have_outbound: bool,
    pub connection_state: PeerState,
    pub ice_state: i32,
    pub ice_gathering: i32,
}

impl Default for PeerState {
    fn default() -> Self {
        Self::New
    }
}

impl WebRtcMetrics {
    /// Преобразовать в общие сетевые метрики с учётом измеренной скорости.
    pub fn to_network_metrics(&self, available_kbps: u32, bitrate_kbps: u32, fps: f32) -> NetworkMetrics {
        NetworkMetrics {
            rtt_ms: self.rtt_ms,
            jitter_ms: self.jitter_ms,
            loss_percent: self.loss_percent,
            available_kbps,
            bitrate_kbps,
            frames_per_second: fps,
            queue_frames: 0,
        }
    }
}

/// Открытая WebRTC PeerConnection (один `webrtcbin` на клиента).
pub struct WebRtcSession {
    raw: *mut c_void,
    host: bool,
    created_us: u64,
    /// Проверен ли факт применения диапазона ICE-портов (add_stream идёт
    /// асинхронно уже после create, поэтому проверяем по первому кандидату).
    range_checked: std::cell::Cell<bool>,
}

// Указатель сессии защищён тем, что все методы вызываются из одного
// session-потока; GStreamer-колбэки лишь наполняют внутреннюю очередь событий.
unsafe impl Send for WebRtcSession {}

impl WebRtcSession {
    pub fn create(config: &WebRtcConfig) -> Result<Self, String> {
        let mut err = zero_err();
        // Диапазон локальных ICE-портов фиксируется процессно (через
        // перехват nice_agent_add_stream), поэтому выставляем его до создания
        // PeerConnection: и Host, и Client берут порты из одного диапазона,
        // который можно пробросить на роутере.
        let port_range = ice_port_range();
        unsafe {
            pws_webrtc_set_ice_port_range(
                port_range.map_or(0, |range| u32::from(range.0)),
                port_range.map_or(0, |range| u32::from(range.1)),
            );
        }
        let stun_url = config.stun_server.as_deref().map(normalize_ice_url);
        let turn_url = config.turn_server.as_deref().map(normalize_ice_url);
        let stun = stun_url.as_deref().and_then(|s| std::ffi::CString::new(s).ok());
        let turn = turn_url.as_deref().and_then(|s| std::ffi::CString::new(s).ok());
        let profile = std::ffi::CString::new(config.video_profile_level_id.as_str())
            .unwrap_or_else(|_| std::ffi::CString::new("640028").unwrap());
        let raw = unsafe {
            pws_webrtc_create(
                c_int::from(config.host),
                config.video_pt,
                config.audio_pt,
                config.video_ssrc,
                config.audio_ssrc,
                config.latency_ms,
                stun.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                turn.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                profile.as_ptr(),
                err.as_mut_ptr(),
                ERROR_BUF,
            )
        };
        if raw.is_null() {
            let message = read_err(&err);
            stream_error("webrtc", &message);
            return Err(message);
        }
        let range_note = match port_range {
            Some((min, max)) if min == max => {
                ", single port: only one ICE socket fits (one peer at a time)".to_string()
            }
            _ => String::new(),
        };
        stream_log(
            "webrtc",
            &format!(
                "created {} PeerConnection (latency {} ms, bundle-policy max-bundle, ice ports {}{range_note})",
                if config.host { "Host" } else { "Client" },
                config.latency_ms,
                ice_port_range_label()
            ),
        );
        if let Some((min, max)) = port_range {
            let supported = unsafe { pws_webrtc_ice_port_range_supported() } != 0;
            if !supported {
                stream_error(
                    "webrtc",
                    &format!(
                        "ICE port range {min}-{max} is unavailable: libnice has no nice_agent_set_port_range"
                    ),
                );
            }
        }
        Ok(Self {
            raw,
            host: config.host,
            created_us: monotonic_us(),
            range_checked: std::cell::Cell::new(false),
        })
    }

    pub fn is_host(&self) -> bool {
        self.host
    }

    pub fn set_remote_sdp(&self, sdp: &str, is_offer: bool) -> Result<(), String> {
        let c_sdp = std::ffi::CString::new(sdp).map_err(|_| "SDP contains NUL".to_string())?;
        let code = unsafe { pws_webrtc_set_remote_sdp(self.raw, c_sdp.as_ptr(), c_int::from(is_offer)) };
        if code == 0 {
            Ok(())
        } else {
            Err(format!("WebRTC set-remote-description: code {code}"))
        }
    }

    pub fn add_ice(&self, mline: i32, candidate: &str) -> Result<(), String> {
        let c_candidate = std::ffi::CString::new(candidate).map_err(|_| "ICE contains NUL".to_string())?;
        let code = unsafe { pws_webrtc_add_ice(self.raw, mline, c_candidate.as_ptr()) };
        if code == 0 {
            Ok(())
        } else {
            Err(format!("WebRTC add-ice-candidate: code {code}"))
        }
    }

    /// Текущий объём буферов в appsrc (байт): Host-цикл проверяет его до
    /// отправки целого кадра, чтобы при заторе отбросить кадр, а не копить
    /// RTP-очередь и не терять середину кадра.
    pub fn rtp_level_bytes(&self, media: i32) -> u64 {
        unsafe { pws_webrtc_rtp_level(self.raw, media) }
    }

    /// Отправить готовый RTP-пакет (наш packetizer) в webrtcbin (appsrc).
    pub fn push_rtp(&self, media: i32, packet: &[u8]) -> Result<(), String> {
        let code = unsafe { pws_webrtc_push_rtp(self.raw, media, packet.as_ptr(), packet.len()) };
        if code == 0 {
            Ok(())
        } else {
            Err(format!("WebRTC push RTP (media {media}): code {code}"))
        }
    }

    pub fn send_channel(&self, channel: i32, data: &[u8]) -> Result<(), String> {
        let code = unsafe { pws_webrtc_channel_send(self.raw, channel, data.as_ptr(), data.len()) };
        if code == 0 {
            Ok(())
        } else {
            Err(format!("WebRTC DataChannel {channel} send: code {code}"))
        }
    }

    pub fn channel_state(&self, channel: i32) -> i32 {
        unsafe { pws_webrtc_channel_state(self.raw, channel) }
    }

    /// Явно переопределить jitterbuffer webrtcbin (адаптация к jitter).
    pub fn set_latency_ms(&self, latency_ms: u32) {
        unsafe { pws_webrtc_set_latency(self.raw, latency_ms) };
    }

    pub fn request_stats(&self) {
        unsafe { pws_webrtc_request_stats(self.raw) };
    }

    pub fn metrics(&self) -> WebRtcMetrics {
        let mut raw = PwsWebrtcMetrics::default();
        unsafe { pws_webrtc_get_metrics(self.raw, &mut raw) };
        WebRtcMetrics {
            rtt_ms: raw.rtt_ms as f32,
            jitter_ms: raw.jitter_ms as f32,
            loss_percent: raw.loss_percent as f32,
            fraction_lost: raw.fraction_lost as f32,
            packets_received: raw.packets_received,
            bytes_received: raw.bytes_received,
            bytes_sent: raw.bytes_sent,
            packets_lost: raw.packets_lost,
            have_remote_inbound: raw.have_remote_inbound != 0,
            have_inbound: raw.have_inbound != 0,
            have_outbound: raw.have_outbound != 0,
            connection_state: PeerState::from_i32(raw.connection_state),
            ice_state: raw.ice_state,
            ice_gathering: raw.ice_gathering,
        }
    }

    pub fn connection_state(&self) -> PeerState {
        PeerState::from_i32(unsafe { pws_webrtc_connection_state(self.raw) })
    }

    pub fn poll_event(&self, timeout_ms: i32) -> Result<Option<TransportEvent>, String> {
        let mut event = PwsWebrtcEvent {
            kind: 0,
            media: 0,
            payload_type: 0,
            mline: 0,
            state: 0,
            channel: -1,
            ssrc: 0,
            data: std::ptr::null_mut(),
            size: 0,
            text: std::ptr::null_mut(),
        };
        let got = unsafe { pws_webrtc_poll_event(self.raw, &mut event, timeout_ms) };
        match got {
            0 => return Ok(None),
            value if value < 0 => return Err(format!("WebRTC poll event: code {value}")),
            _ => {}
        }
        let data = if event.data.is_null() || event.size == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(event.data, event.size) }.to_vec()
        };
        let text = if event.text.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(event.text) }.to_string_lossy().into_owned()
        };
        let kind = event.kind;
        let media = event.media;
        let payload_type = event.payload_type;
        let mline = event.mline;
        let state = event.state;
        let channel = event.channel;
        let ssrc = event.ssrc;
        unsafe { pws_webrtc_event_free(&mut event) };
        let event = match kind {
            EVENT_SDP_OFFER => TransportEvent::SdpOffer(text),
            EVENT_SDP_ANSWER => TransportEvent::SdpAnswer(text),
            EVENT_ICE => {
                self.check_ice_port_range();
                TransportEvent::IceCandidate { mline, candidate: text }
            }
            EVENT_STATE => TransportEvent::ConnectionState(state),
            EVENT_CHANNEL_OPEN => TransportEvent::ChannelOpen(channel),
            EVENT_CHANNEL_CLOSE => TransportEvent::ChannelClose(channel),
            EVENT_CHANNEL_MSG => TransportEvent::ChannelMessage {
                channel,
                data,
            },
            EVENT_MEDIA_RTP => TransportEvent::MediaRtp {
                media,
                payload_type,
                ssrc,
                data,
            },
            EVENT_ERROR => TransportEvent::Error(text),
            other => TransportEvent::Error(format!("WebRTC: unknown event {other}")),
        };
        Ok(Some(event))
    }

    pub fn age_ms(&self) -> u64 {
        monotonic_us().saturating_sub(self.created_us) / 1000
    }

    /// Убедиться (один раз на сессию), что заданный диапазон ICE-портов
    /// действительно применён к ICE-стриму: перехват `nice_agent_add_stream`
    /// зависит от динамического линкера, и без него порты остались бы
    /// случайными (это стоит явно показать в логе).
    fn check_ice_port_range(&self) {
        if self.range_checked.replace(true) {
            return;
        }
        let Some((min, max)) = ice_port_range() else {
            return;
        };
        if unsafe { pws_webrtc_ice_port_range_applied() } == 0 {
            stream_error(
                "webrtc",
                &format!(
                    "ICE port range {min}-{max} was not applied: local ICE ports are random (port interception inactive)"
                ),
            );
        }
    }
}

impl Drop for WebRtcSession {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { pws_webrtc_destroy(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

/// Подсказка по установке минимальных зависимостей для WAN/STUN/TURN.
/// `gstreamer1.0-plugins-good` обязателен: без rtpbin/rtpfunnel webrtcbin
/// падает при создании (плагины rtpmanager).
pub fn webrtc_dependency_hint() -> &'static str {
    "Install the minimal set: gstreamer1.0, gstreamer1.0-plugins-base, \
     gstreamer1.0-plugins-good (rtpbin/rtpfunnel), \
     gstreamer1.0-plugins-bad (webrtcbin, dtls, sctp), \
     gstreamer1.0-nice, libnice, libsrtp2. \
     GStreamer video/audio codecs are not required."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_level_id_matches_resolution_and_fps() {
        assert_eq!(h264_profile_level_id(1280, 720, 60), "640029");
        assert_eq!(h264_profile_level_id(1920, 1080, 60), "64002a");
        assert_eq!(h264_profile_level_id(2560, 1440, 60), "640033");
        assert_eq!(h264_profile_level_id(3840, 2160, 60), "640034");
    }

    #[test]
    fn ice_urls_get_scheme_slashes() {
        assert_eq!(normalize_ice_url("stun:example.org:3478"), "stun://example.org:3478");
        assert_eq!(normalize_ice_url("turn:u:p@example.org"), "turn://u:p@example.org");
        assert_eq!(normalize_ice_url("stun://example.org"), "stun://example.org");
        let servers = vec![crate::streaming::signaling::IceServer {
            urls: vec!["turn:example.org:3478?transport=udp".to_string()],
            username: Some("u".to_string()),
            credential: Some("p".to_string()),
        }];
        let config = WebRtcConfig::client_with_ice(&servers);
        assert_eq!(
            config.turn_server.as_deref(),
            Some("turn://u:p@example.org:3478?transport=udp")
        );
    }

    #[test]
    fn adaptive_latency_clamps_lan_and_wan() {
        assert_eq!(adaptive_latency_ms(0.0, 0.0, 2.0), 0);
        assert!(adaptive_latency_ms(0.5, 0.0, 2.0) <= 5);
        assert_eq!(adaptive_latency_ms(8.0, 0.0, 40.0), 12);
        assert_eq!(adaptive_latency_ms(30.0, 5.0, 100.0), 20);
        assert!(adaptive_latency_ms(4.0, 0.0, 80.0) >= 5);
    }

    #[test]
    fn normalize_ice_url_keeps_credentials_case() {
        assert_eq!(
            normalize_ice_url("stun:stun.cloudflare.com:3478"),
            "stun://stun.cloudflare.com:3478"
        );
        assert_eq!(
            normalize_ice_url("stun://stun.cloudflare.com:3478"),
            "stun://stun.cloudflare.com:3478"
        );
        assert_eq!(
            normalize_ice_url("turn:UserX:PaSs@relay.example:3478"),
            "turn://UserX:PaSs@relay.example:3478"
        );
        assert_eq!(
            normalize_ice_url("turns:UserX:PaSs@relay.example:5349"),
            "turns://UserX:PaSs@relay.example:5349"
        );
    }

    #[test]
    fn srflx_port_remap_detection() {
        let remapped = "candidate:4 1 UDP 1679819007 88.204.14.128 31916 typ srflx raddr 192.168.122.98 rport 50024";
        assert_eq!(srflx_port_remap(remapped), Some((31916, 50024)));
        let kept = "candidate:4 1 UDP 1679819007 88.204.14.128 50024 typ srflx raddr 192.168.122.98 rport 50024";
        assert_eq!(srflx_port_remap(kept), Some((50024, 50024)));
        let host = "candidate:1 1 UDP 2015363327 192.168.122.98 50024 typ host";
        assert_eq!(srflx_port_remap(host), None);
        assert_eq!(srflx_port_remap("candidate:5 1 UDP 1 1.2.3.4 typ srflx"), None);
    }

    #[test]
    fn ice_port_range_parsing() {
        assert_eq!(parse_ice_port_range("50000-50049"), Some((50000, 50049)));
        assert_eq!(parse_ice_port_range(" 6000 "), Some((6000, 6000)));
        assert_eq!(parse_ice_port_range("50000 - 50010"), Some((50000, 50010)));
        assert_eq!(parse_ice_port_range("off"), None);
        assert_eq!(parse_ice_port_range("RANDOM"), None);
        assert_eq!(parse_ice_port_range(""), None);
        assert_eq!(parse_ice_port_range("50010-50000"), None);
        assert_eq!(parse_ice_port_range("0-10"), None);
        assert_eq!(parse_ice_port_range("nonsense"), None);
        assert_eq!(parse_ice_port_range("70000"), None);
    }

    #[test]
    fn ice_server_switch_off() {
        assert!(ice_server_disabled("off"));
        assert!(ice_server_disabled(" NONE "));
        assert!(ice_server_disabled(""));
        assert!(!ice_server_disabled("stun:stun.cloudflare.com:3478"));
    }

    #[test]
    fn candidate_kind_and_ice_labels() {
        assert_eq!(
            candidate_kind("candidate:1 1 UDP 2122252543 192.168.1.2 5000 typ host"),
            "host"
        );
        assert_eq!(
            candidate_kind("candidate:2 1 udp 1694498815 203.0.113.7 40000 typ srflx raddr 192.168.1.2 rport 5000"),
            "srflx"
        );
        assert_eq!(
            candidate_kind("candidate:3 1 tcp 1518280447 10.0.0.5 9 typ relay raddr 0.0.0.0 rport 0"),
            "relay"
        );
        assert_eq!(candidate_kind("garbage"), "unknown");
        assert_eq!(ice_connection_label(4), "failed");
        assert_eq!(ice_gathering_label(2), "complete");
        assert_eq!(ice_connection_label(99), "unknown");
    }

    #[test]
    fn peer_state_maps_and_metrics_convert() {
        assert_eq!(PeerState::from_i32(2), PeerState::Connected);
        assert!(PeerState::Connected.is_connected());
        assert_eq!(PeerState::from_i32(5), PeerState::Closed);
        let metrics = WebRtcMetrics {
            rtt_ms: 12.0,
            jitter_ms: 3.0,
            loss_percent: 1.5,
            ..WebRtcMetrics::default()
        };
        let network = metrics.to_network_metrics(5000, 4000, 60.0);
        assert_eq!(network.rtt_ms, 12.0);
        assert_eq!(network.loss_percent, 1.5);
        assert_eq!(network.available_kbps, 5000);
    }

    /// Проверка реального Offer/Answer/ICE обмена webrtcbin на loopback.
    /// Нуждается в установленном GStreamer webrtcbin/plugins-bad:
    /// cargo test -p protewine-core --offline streaming::webrtc::tests::live_offer_answer_loopback -- --ignored --nocapture
    #[test]
    #[ignore = "requires GStreamer webrtcbin (gstreamer1.0-plugins-bad, libnice, libsrtp2)"]
    fn live_offer_answer_loopback() {
        if let Err(error) = webrtc_available() {
            eprintln!("live_offer_answer_loopback SKIP: {error}");
            return;
        }
        let host = WebRtcSession::create(&WebRtcConfig::host(0x1111, 0x2222)).expect("host");
        let client = WebRtcSession::create(&WebRtcConfig::client()).expect("client");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut host_candidates: Vec<(i32, String)> = Vec::new();
        let mut client_candidates: Vec<(i32, String)> = Vec::new();
        let mut host_offer_sent = false;
        let mut client_answer_sent = false;
        let mut host_connected = false;
        let mut client_connected = false;
        let mut host_channels = [false; 2];
        let mut client_channels = [false; 2];
        let mut host_got_input = false;
        let mut client_got_control = false;
        let mut sent_control = false;
        let mut sent_input = false;
        let mut sent_media = false;
        let mut media_seq_v: u16 = 0;
        let mut media_seq_a: u16 = 0;
        // Стартуем с больших RTP-меток (и около wrap у видео), чтобы
        // проверять нормализацию PTS и 32-битный wrap.
        let mut media_ts_v: u32 = 0xFFFF_FA00;
        let mut media_ts_a: u32 = 0x2000_0000;
        let mut client_got_video = false;
        let mut client_got_audio = false;
        let mut host_errors: Vec<String> = Vec::new();
        let mut client_errors: Vec<String> = Vec::new();
        while std::time::Instant::now() < deadline {
            while let Some(event) = host.poll_event(0).expect("host poll") {
                match event {
                    TransportEvent::SdpOffer(sdp) => {
                        println!("host offer: {} bytes", sdp.len());
                        client.set_remote_sdp(&sdp, true).expect("client remote offer");
                        host_offer_sent = true;
                    }
                    TransportEvent::IceCandidate { mline, candidate } => {
                        if client_answer_sent {
                            let _ = client.add_ice(mline, &candidate);
                        } else {
                            host_candidates.push((mline, candidate));
                        }
                    }
                    TransportEvent::ConnectionState(state) => {
                        let st = PeerState::from_i32(state);
                        println!("host state {st:?}");
                        if st == PeerState::Connected {
                            host_connected = true;
                        }
                    }
                    TransportEvent::ChannelOpen(ch) => {
                        if ch >= 0 && ch < 2 { host_channels[ch as usize] = true; }
                        println!("host channel open {ch}");
                    }
                    TransportEvent::ChannelMessage { channel, data } => {
                        if channel == 1 && data == b"move" { host_got_input = true; }
                    }
                    TransportEvent::Error(message) => host_errors.push(message),
                    _ => {}
                }
            }
            while let Some(event) = client.poll_event(0).expect("client poll") {
                match event {
                    TransportEvent::SdpAnswer(sdp) => {
                        println!("client answer: {} bytes", sdp.len());
                        host.set_remote_sdp(&sdp, false).expect("host remote answer");
                        client_answer_sent = true;
                    }
                    TransportEvent::IceCandidate { mline, candidate } => {
                        if host_offer_sent {
                            let _ = host.add_ice(mline, &candidate);
                        } else {
                            client_candidates.push((mline, candidate));
                        }
                    }
                    TransportEvent::ConnectionState(state) => {
                        let st = PeerState::from_i32(state);
                        println!("client state {st:?}");
                        if st == PeerState::Connected { client_connected = true; }
                    }
                    TransportEvent::ChannelOpen(ch) => {
                        if ch >= 0 && ch < 2 { client_channels[ch as usize] = true; }
                        println!("client channel open {ch}");
                    }
                    TransportEvent::ChannelMessage { channel, data } => {
                        if channel == 0 && data == b"hello" { client_got_control = true; }
                    }
                    TransportEvent::MediaRtp { media, payload_type, ssrc, data } => {
                        println!("client media {media} pt={payload_type} ssrc={ssrc:#x} bytes={}", data.len());
                        if media == MEDIA_VIDEO && payload_type == DEFAULT_VIDEO_PT as i32
                            && ssrc == 0x1111 && data.len() == 19
                            && data.ends_with(&[0x65, 0x88, 0x84, 0x21, 0xA0, 0x00, 0x2F]) {
                            client_got_video = true;
                        }
                        if media == MEDIA_AUDIO && payload_type == DEFAULT_AUDIO_PT as i32
                            && ssrc == 0x2222 && data.len() == 15
                            && data.ends_with(&[0xf8, 0xff, 0xfe]) {
                            client_got_audio = true;
                        }
                    }
                    TransportEvent::Error(message) => client_errors.push(message),
                    _ => {}
                }
            }
            if client_answer_sent && !host_candidates.is_empty() {
                for (mline, candidate) in host_candidates.drain(..) {
                    let _ = client.add_ice(mline, &candidate);
                }
            }
            if host_offer_sent && !client_candidates.is_empty() {
                for (mline, candidate) in client_candidates.drain(..) {
                    let _ = host.add_ice(mline, &candidate);
                }
            }
            if host_channels[0] && !sent_control {
                let result = host.send_channel(0, b"hello");
                println!("send host control: {:?}", result);
                sent_control = result.is_ok();
            }
            if client_channels[1] && !sent_input {
                let result = client.send_channel(1, b"move");
                println!("send client input: {:?}", result);
                sent_input = result.is_ok();
            }
            if host_connected && client_connected && host_channels == [true, true]
                && client_channels == [true, true] && (!client_got_video || !client_got_audio) {
                // Проверяем реальный RTP-путь Host→Client: поток валидных
                // RTP-пакетов с PT/SSRC/timestamp/seq как в caps; RTCP-валидация
                // SSRC у rtpbin требует нескольких пакетов.
                media_seq_v = media_seq_v.wrapping_add(1);
                media_ts_v = media_ts_v.wrapping_add(1500);
                let mut video = vec![0x80, DEFAULT_VIDEO_PT as u8, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0];
                video[2..4].copy_from_slice(&media_seq_v.to_be_bytes());
                video[4..8].copy_from_slice(&media_ts_v.to_be_bytes());
                video[8..12].copy_from_slice(&0x1111u32.to_be_bytes());
                video.extend_from_slice(&[0x65, 0x88, 0x84, 0x21, 0xA0, 0x00, 0x2F]);
                media_seq_a = media_seq_a.wrapping_add(1);
                media_ts_a = media_ts_a.wrapping_add(960);
                let mut audio = vec![0x80, DEFAULT_AUDIO_PT as u8, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0];
                audio[2..4].copy_from_slice(&media_seq_a.to_be_bytes());
                audio[4..8].copy_from_slice(&media_ts_a.to_be_bytes());
                audio[8..12].copy_from_slice(&0x2222u32.to_be_bytes());
                audio.extend_from_slice(&[0xf8, 0xff, 0xfe]);
                let v = host.push_rtp(MEDIA_VIDEO, &video);
                let a = host.push_rtp(MEDIA_AUDIO, &audio);
                if !sent_media {
                    println!("push media video={v:?} audio={a:?}");
                    sent_media = v.is_ok() && a.is_ok();
                }
            }
            if host_connected && client_connected && client_got_control && host_got_input
                && client_got_video && client_got_audio {
                println!("WEBRTC OK host_channels={host_channels:?} client_channels={client_channels:?}");
                assert!(host_errors.is_empty(), "host errors: {host_errors:?}");
                assert!(client_errors.is_empty(), "client errors: {client_errors:?}");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!(
            "timeout: offer={host_offer_sent} answer={client_answer_sent} host_conn={host_connected} client_conn={client_connected} host_ch={host_channels:?} client_ch={client_channels:?} host_msg={host_got_input} client_msg={client_got_control} video={client_got_video} audio={client_got_audio} host_errors={host_errors:?} client_errors={client_errors:?}"
        );
    }
}
