//! Оркестрация стриминговых сессий Host и Client.
//!
//! Host: общий захват кадра → общий пул аппаратных кодировщиков (одинаковые
//! ключи потоков переиспользуются) → RTP → отдельный webrtcbin на клиента;
//! аудио Opus → RTP всем клиентам; ввод приходит по DataChannel и применяется
//! к виртуальному контроллеру слота. Сетевой поток обрабатывает ввод, не
//! блокируясь кодированием видео (кодирование идёт в отдельном потоке).
//!
//! Client: сетевой поток принимает RTP, депакетизирует и складывает готовые
//! H.264-кадры в очередь без накопления; отдельный видеопоток декодирует,
//! применяет FSR и отдаёт кадр нативному дисплею (без JS); отдельный поток
//! аудио декодирует Opus; отдельный поток ввода опрашивает геймпад с 250 Гц.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::streaming::audio::{
    self, ClientAudioOutput, HostAudioEngine, OpusDecoder, DEFAULT_OPUS_BITRATE, OPUS_FRAME_SAMPLES,
};
use crate::streaming::capture::{
    self, CaptureConfig, CaptureDimensions, CaptureEngine, CaptureTarget, CapturedFrame,
    FrameBuffer,
};
use crate::streaming::latest::LatestSignal;
use crate::streaming::decoder::{self, VideoDecoder};
use crate::streaming::diagnostics::{
    self, DiagnosticsCollector, DiagnosticsSnapshot, NetworkMetrics, Stage,
};
use crate::streaming::encoder::{self, EncodedFrame, EncoderPool, StreamKey};
use crate::streaming::ffi::{self, monotonic_us};
use crate::streaming::fsr::{self, FsrFrame, FsrProcessor, FsrSettings, FsrTarget};
use crate::streaming::gamepad_transport::{
    self, GamepadPacket, SequenceValidator, VirtualGamepad, INPUT_RATE_HZ,
};
use crate::streaming::quality::{self, QualityAction, QualityController, QualityDecision, QualitySample};
use crate::streaming::rtp::{
    self, DepacketizedVideo, H264RtpDepacketizer, H264RtpPacketizer, OpusRtpPacketizer,
};
use crate::streaming::signaling::{
    self, ClientSignalCommand, ClientSignalEvent, CodecSupport, IceServer, PeerInfo, SignalingClient,
    SignalingCommand, SignalingEvent, SignalingServer,
};
use crate::streaming::webrtc::{
    self, PeerState, TransportEvent, WebRtcConfig, WebRtcMetrics, WebRtcSession, CHANNEL_CONTROL,
    CHANNEL_INPUT, MEDIA_AUDIO, MEDIA_VIDEO,
};

fn now_us() -> u64 {
    monotonic_us()
}

fn now_ms() -> u64 {
    monotonic_us() / 1000
}

/// Оценка доступной полосы по фактическому RTP-битрейту и потерям, без
/// активного зондирования (не создаёт лишний трафик). Без потерь возвращаем
/// 0 («полоса неизвестна»): фактический битрейт кодировщика может быть ниже
/// настроенного на статичной картинке, и попытка оценить по нему ёмкость
/// канала запускала самоусиливающееся снижение битрейта до «каши». При
/// потерях оцениваем доступное как долю доставленного трафика — Quality
/// Controller сразу урежет битрейт, не дожидаясь серии тяжёлых замеров.
fn estimate_available_kbps(measured_kbps: u32, loss_percent: f32) -> u32 {
    let loss = loss_percent.clamp(0.0, 100.0);
    if measured_kbps == 0 || loss < 1.0 {
        return 0;
    }
    let factor = (1.0 - loss / 100.0).max(0.1);
    ((measured_kbps as f32) * factor).round().clamp(0.0, 200_000.0) as u32
}

fn random_u32() -> u32 {
    match ffi::random_bytes(4) {
        Ok(bytes) if bytes.len() == 4 => {
            let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if value == 0 { 1 } else { value }
        }
        _ => 1,
    }
}

fn profile_label_lower(profile_id: u8) -> String {
    quality::profile_by_id(profile_id).label.to_ascii_lowercase()
}

/// Сессия Wayland (возможен XWayland DISPLAY): захват должен идти через
/// PipeWire/portal, иначе X11-путь увидит только XWayland, а не Wayland-сцену
/// (либо окно XWayland с GPU-буфером без гарантированного readback).
fn wayland_session() -> bool {
    std::env::var("WAYLAND_DISPLAY").is_ok_and(|value| !value.trim().is_empty())
}

fn fsr_target_text(settings: &FsrSettings) -> String {
    match settings.target {
        FsrTarget::Auto => "auto".to_string(),
        FsrTarget::Custom { width, height } => format!("{width}x{height}"),
    }
}

/* ───────────────────────── общие типы UI/статистики ───────────────────────── */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostConfig {
    #[serde(default)]
    pub target: Option<CaptureTarget>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub invite_code: Option<String>,
    #[serde(default = "default_true")]
    pub audio: bool,
    #[serde(default)]
    pub stun_server: Option<String>,
    #[serde(default)]
    pub turn_server: Option<String>,
    #[serde(default)]
    pub max_upload_kbps: Option<u32>,
    #[serde(default)]
    pub prefer_dmabuf: bool,
}

fn default_fps() -> u32 {
    60
}

fn default_true() -> bool {
    true
}

fn default_port() -> u16 {
    signaling::DEFAULT_SIGNALING_PORT
}

impl HostConfig {
    pub fn normalized(mut self) -> Self {
        if self.width == 0 {
            self.width = 1920;
        }
        if self.height == 0 {
            self.height = 1080;
        }
        self.fps = self.fps.clamp(15, 120);
        self.target = Some(self.target.take().unwrap_or_else(|| {
            if wayland_session() {
                CaptureTarget::PortalScreen { prefer_window: false }
            } else {
                CaptureTarget::X11Monitor { index: 0 }
            }
        }));
        // DMA-BUF захват пока не импортируется напрямую кодировщиком:
        // используем надёжный CPU-путь, сохраняя аппаратное кодирование.
        self.prefer_dmabuf = false;
        if self.max_upload_kbps.is_none() {
            // Суммарная нагрузка Host ограничивается физической скоростью
            // исходящего линка (с резервом под звук/управление), если она
            // определяется; иначе действуют лимиты профилей клиентов.
            self.max_upload_kbps = ffi::detect_upload_limit_kbps();
        }
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingClient {
    pub client_id: String,
    pub name: String,
    pub address: String,
    pub version: String,
    pub profile: String,
    pub requested_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostClientStatus {
    pub client_id: String,
    pub name: String,
    pub address: String,
    pub slot: Option<u8>,
    pub state: String,
    pub ping_ms: f32,
    pub loss_percent: f32,
    pub jitter_ms: f32,
    pub bitrate_kbps: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub profile: String,
    pub profile_id: u8,
    pub input_ready: bool,
    pub input_events: u64,
    pub input_error: Option<String>,
    pub error: Option<String>,
    pub connected_at_ms: u64,
    pub stats_age_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    pub running: bool,
    pub session_id: String,
    pub invite_code: String,
    pub port: u16,
    pub addresses: Vec<String>,
    pub encoder: String,
    pub capture_width: u32,
    pub capture_height: u32,
    pub capture_target: String,
    pub audio_ok: bool,
    pub audio_error: Option<String>,
    pub uinput_available: bool,
    pub webrtc_available: bool,
    pub pending: Vec<PendingClient>,
    pub clients: Vec<HostClientStatus>,
    pub last_error: Option<String>,
    pub diagnostics: DiagnosticsSnapshot,
}

impl Default for HostStatus {
    fn default() -> Self {
        Self {
            running: false,
            session_id: String::new(),
            invite_code: String::new(),
            port: 0,
            addresses: Vec::new(),
            encoder: String::new(),
            capture_width: 0,
            capture_height: 0,
            capture_target: String::new(),
            audio_ok: false,
            audio_error: None,
            uinput_available: false,
            webrtc_available: false,
            pending: Vec::new(),
            clients: Vec::new(),
            last_error: None,
            diagnostics: DiagnosticsSnapshot::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientConfig {
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub invite_code: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub gamepad_id: Option<String>,
    #[serde(default)]
    pub gamepad_profiles_dir: Option<String>,
    #[serde(default)]
    pub fsr: FsrSettings,
    #[serde(default)]
    pub screen_width: Option<u32>,
    #[serde(default)]
    pub screen_height: Option<u32>,
    #[serde(default = "default_true")]
    pub audio: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientStatus {
    pub running: bool,
    pub state: String,
    pub client_id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub session_id: String,
    pub slot: Option<u8>,
    pub ping_ms: f32,
    pub loss_percent: f32,
    pub jitter_ms: f32,
    pub bitrate_kbps: u32,
    pub fps: f32,
    pub width: u32,
    pub height: u32,
    pub profile: String,
    pub profile_id: u8,
    pub profile_requested: String,
    pub decoder: String,
    pub decoder_available: bool,
    pub fsr_enabled: bool,
    pub fsr_sharpness: f32,
    pub fsr_target: String,
    pub fsr_output_width: u32,
    pub fsr_output_height: u32,
    pub fsr_upscaled: bool,
    pub fsr_device: Option<String>,
    pub audio_ok: bool,
    pub audio_error: Option<String>,
    pub gamepad_id: Option<String>,
    pub gamepad_name: Option<String>,
    pub input_channel_open: bool,
    pub control_channel_open: bool,
    pub video_displayed: u64,
    pub diagnostics_extended: bool,
    pub error: Option<String>,
    pub diagnostics: DiagnosticsSnapshot,
}

impl Default for ClientStatus {
    fn default() -> Self {
        Self {
            running: false,
            state: "idle".to_string(),
            client_id: String::new(),
            name: String::new(),
            host: String::new(),
            port: 0,
            session_id: String::new(),
            slot: None,
            ping_ms: 0.0,
            loss_percent: 0.0,
            jitter_ms: 0.0,
            bitrate_kbps: 0,
            fps: 0.0,
            width: 0,
            height: 0,
            profile: String::new(),
            profile_id: quality::DEFAULT_PROFILE_ID,
            profile_requested: String::new(),
            decoder: String::new(),
            decoder_available: false,
            fsr_enabled: false,
            fsr_sharpness: 0.5,
            fsr_target: "auto".to_string(),
            fsr_output_width: 0,
            fsr_output_height: 0,
            fsr_upscaled: false,
            fsr_device: None,
            audio_ok: false,
            audio_error: None,
            gamepad_id: None,
            gamepad_name: None,
            input_channel_open: false,
            control_channel_open: false,
            video_displayed: 0,
            diagnostics_extended: false,
            error: None,
            diagnostics: DiagnosticsSnapshot::default(),
        }
    }
}

/* ───────────────────────── управляющие сообщения DataChannel ───────────────────────── */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
enum ClientControl {
    #[serde(rename = "setQuality")]
    SetQuality {
        #[serde(default)]
        profile: Option<String>,
        #[serde(default, rename = "bitrateKbps")]
        bitrate_kbps: Option<u32>,
        #[serde(default)]
        fps: Option<u32>,
    },
    /// Телеметрия клиента для адаптации качества на Host (500 ms).
    #[serde(rename = "stats")]
    Stats {
        #[serde(default, rename = "rttMs")]
        rtt_ms: f32,
        #[serde(default, rename = "jitterMs")]
        jitter_ms: f32,
        #[serde(default, rename = "lossPercent")]
        loss_percent: f32,
        #[serde(default, rename = "availableKbps")]
        available_kbps: u32,
        #[serde(default)]
        fps: f32,
        #[serde(default, rename = "decodeMs")]
        decode_ms: f32,
        #[serde(default, rename = "renderMs")]
        render_ms: f32,
        #[serde(default, rename = "queueFrames")]
        queue_frames: u32,
        #[serde(default, rename = "bitrateKbps")]
        bitrate_kbps: u32,
    },
    #[serde(rename = "requestKeyframe")]
    RequestKeyframe,
    #[serde(rename = "ping")]
    Ping {
        #[serde(default)]
        seq: u64,
        #[serde(default, rename = "sentAtMs")]
        sent_at_ms: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
enum HostControl {
    #[serde(rename = "qualityState")]
    QualityState {
        profile: String,
        profile_id: u8,
        #[serde(rename = "bitrateKbps")]
        bitrate_kbps: u32,
        fps: u32,
        width: u32,
        height: u32,
    },
    #[serde(rename = "slot")]
    Slot { slot: u8 },
    #[serde(rename = "pong")]
    Pong {
        seq: u64,
        #[serde(rename = "sentAtMs")]
        sent_at_ms: u64,
    },
}

/* ───────────────────────── Host: команды и видеопоток ───────────────────────── */

enum HostCommand {
    Accept {
        client_id: String,
        slot: Option<u8>,
        reply: SyncSender<Result<(), String>>,
    },
    Reject {
        client_id: String,
        reply: SyncSender<Result<(), String>>,
    },
    Kick {
        client_id: String,
        reply: SyncSender<Result<(), String>>,
    },
    Reassign {
        client_id: String,
        slot: u8,
        reply: SyncSender<Result<(), String>>,
    },
    NewInviteCode {
        reply: SyncSender<Result<String, String>>,
    },
    SetDiagnostics {
        extended: bool,
        reply: SyncSender<Result<(), String>>,
    },
}

enum HostVideoCommand {
    AddPeer {
        client_id: String,
        key: StreamKey,
        webrtc: Arc<Mutex<WebRtcSession>>,
        video_ssrc: u32,
    },
    UpdatePeer {
        client_id: String,
        key: StreamKey,
    },
    SetPeerActive {
        client_id: String,
        active: bool,
    },
    RemovePeer {
        client_id: String,
    },
    RequestKeyframe {
        client_id: String,
    },
}

enum HostVideoFeedback {
    Error { client_id: Option<String>, message: String },
}

struct HostVideoPeer {
    /// Ключ потока, запрошенный текущим качеством клиента. Может быть без
    /// арендованного кодировщика, пока клиент не подключён.
    requested_key: StreamKey,
    /// Арендованный поток пула; существует только у активных клиентов.
    leased_key: Option<StreamKey>,
    packetizer: H264RtpPacketizer,
    webrtc: Arc<Mutex<WebRtcSession>>,
    active: bool,
    /// Первый видеопакет клиенту уже отправлен и записан в лог.
    first_rtp_logged: bool,
    /// Клиент запросил ключевой кадр (PLI/потеря опоры/первый кадр).
    keyframe_pending: bool,
}

fn send_host_command<T>(
    sender: &Sender<HostCommand>,
    build: impl FnOnce(SyncSender<Result<T, String>>) -> HostCommand,
) -> Result<T, String> {
    let (reply, receiver) = mpsc::sync_channel(1);
    sender
        .send(build(reply))
        .map_err(|_| "host session stopped".to_string())?;
    receiver
        .recv_timeout(Duration::from_secs(3))
        .map_err(|_| "host session did not respond in time".to_string())?
}

pub struct HostSession {
    status: Arc<Mutex<HostStatus>>,
    commands: Sender<HostCommand>,
    stop: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl HostSession {
    pub fn start(config: HostConfig) -> Result<Self, String> {
        let config = config.normalized();
        webrtc::webrtc_available()?;
        let target = config.target.clone().unwrap_or(CaptureTarget::X11Monitor { index: 0 });
        let capture_config = CaptureConfig {
            target,
            width: config.width,
            height: config.height,
            fps: config.fps,
            prefer_dmabuf: config.prefer_dmabuf,
        };
        let (capture, latest) = CaptureEngine::start(capture_config)?;
        let pool = EncoderPool::open()?;
        let invite_code = config
            .invite_code
            .clone()
            .filter(|code| !code.trim().is_empty())
            .unwrap_or(signaling::generate_invite_code()?);
        let session_id = signaling::generate_id(8)?;
        let signaling = SignalingServer::start(config.port, invite_code.clone(), session_id.clone())?;
        let port = signaling.port;
        let addresses = signaling::local_addresses();
        let (audio_engine, audio_error) = if config.audio {
            match HostAudioEngine::start(DEFAULT_OPUS_BITRATE) {
                Ok(engine) => (Some(engine), None),
                Err(error) => {
                    diagnostics::stream_error("audio", &error);
                    (None, Some(error))
                }
            }
        } else {
            (None, None)
        };
        let capture_dims = capture.dimensions();
        let native = capture_dims.load();
        let encoder_label = pool.backend().label().to_string();
        let status = HostStatus {
            running: true,
            session_id: session_id.clone(),
            invite_code: invite_code.clone(),
            port,
            addresses,
            encoder: encoder_label,
            capture_width: native.0,
            capture_height: native.1,
            capture_target: format!("{:?}", config.target),
            audio_ok: audio_engine.is_some(),
            audio_error: Some(audio_error.clone().unwrap_or_default()).filter(|s| !s.is_empty()),
            uinput_available: gamepad_transport::uinput_available(),
            webrtc_available: true,
            pending: Vec::new(),
            clients: Vec::new(),
            last_error: None,
            diagnostics: DiagnosticsSnapshot::default(),
        };
        let status = Arc::new(Mutex::new(status));
        let diagnostics = Arc::new(Mutex::new(DiagnosticsCollector::new(false)));
        let stop = Arc::new(AtomicBool::new(false));
        let (video_tx, video_rx) = mpsc::channel();
        let (feedback_tx, feedback_rx) = mpsc::channel();
        let video_stop = stop.clone();
        let video_diag = diagnostics.clone();
        let video_join = std::thread::Builder::new()
            .name("pw-stream-video".to_string())
            .spawn(move || {
                host_video_loop(video_rx, latest, pool, video_diag, feedback_tx, video_stop);
            })
            .map_err(|error| format!("video encoding stream: {error}"))?;
        let (commands_tx, commands_rx) = mpsc::channel();
        let thread_status = status.clone();
        let thread_diag = diagnostics.clone();
        let thread_stop = stop.clone();
        let runtime_capture_dims = capture_dims;
        let join = std::thread::Builder::new()
            .name("pw-stream-host".to_string())
            .spawn(move || {
                let mut runtime = HostRuntime::new(
                    config,
                    capture,
                    runtime_capture_dims,
                    audio_engine,
                    audio_error,
                    signaling,
                    session_id,
                    invite_code,
                    thread_status,
                    thread_diag,
                    video_tx,
                    feedback_rx,
                    video_join,
                    commands_rx,
                    thread_stop,
                );
                runtime.run(port);
            })
            .map_err(|error| {
                stop.store(true, Ordering::Release);
                format!("host session stream: {error}")
            })?;
        Ok(Self {
            status,
            commands: commands_tx,
            stop,
            join: Mutex::new(Some(join)),
        })
    }

    pub fn status(&self) -> HostStatus {
        self.status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn accept(&self, client_id: &str, slot: Option<u8>) -> Result<(), String> {
        send_host_command(&self.commands, |reply| HostCommand::Accept {
            client_id: client_id.to_string(),
            slot,
            reply,
        })
    }

    pub fn reject(&self, client_id: &str) -> Result<(), String> {
        send_host_command(&self.commands, |reply| HostCommand::Reject {
            client_id: client_id.to_string(),
            reply,
        })
    }

    pub fn kick(&self, client_id: &str) -> Result<(), String> {
        send_host_command(&self.commands, |reply| HostCommand::Kick {
            client_id: client_id.to_string(),
            reply,
        })
    }

    pub fn reassign(&self, client_id: &str, slot: u8) -> Result<(), String> {
        send_host_command(&self.commands, |reply| HostCommand::Reassign {
            client_id: client_id.to_string(),
            slot,
            reply,
        })
    }

    pub fn new_invite_code(&self) -> Result<String, String> {
        send_host_command(&self.commands, |reply| HostCommand::NewInviteCode { reply })
    }

    pub fn set_diagnostics_extended(&self, extended: bool) -> Result<(), String> {
        send_host_command(&self.commands, |reply| HostCommand::SetDiagnostics {
            extended,
            reply,
        })
    }

    pub fn is_running(&self) -> bool {
        self.status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .running
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let join = self.join.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        if let Some(join) = join {
            let _ = join.join();
        }
        let mut status = self.status.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        status.running = false;
        status.pending.clear();
        status.clients.clear();
    }
}

impl Drop for HostSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ClientTelemetry {
    rtt_ms: f32,
    jitter_ms: f32,
    loss_percent: f32,
    available_kbps: u32,
    fps: f32,
    decode_ms: f32,
    render_ms: f32,
    queue_frames: u32,
    bitrate_kbps: u32,
}

/// Счётчики ICE-кандидатов стороны для диагностики неудачного соединения.
#[derive(Debug, Clone, Copy, Default)]
struct IceCounters {
    local_host: u32,
    local_srflx: u32,
    local_relay: u32,
    local_other: u32,
    remote: u32,
    /// Предупреждение о перезаписи порта NAT-ом уже записано в лог.
    nat_remap_logged: bool,
}

impl IceCounters {
    /// Учесть свой (собранный webrtcbin) кандидат и вернуть его тип.
    fn note_local(&mut self, candidate: &str) -> &'static str {
        let kind = webrtc::candidate_kind(candidate);
        match kind {
            "host" => self.local_host += 1,
            "srflx" => self.local_srflx += 1,
            "relay" => self.local_relay += 1,
            _ => self.local_other += 1,
        }
        kind
    }

    /// Учесть кандидат, полученный от пира по сигнализации.
    fn note_remote(&mut self, candidate: &str) -> &'static str {
        self.remote += 1;
        webrtc::candidate_kind(candidate)
    }

    fn summary(&self) -> String {
        format!(
            "local host={} srflx={} relay={} other={}, remote={}",
            self.local_host,
            self.local_srflx,
            self.local_relay,
            self.local_other,
            self.remote
        )
    }

    /// Предупредить в лог, если NAT переписал локальный порт srflx-кандидата
    /// (роутер не сохраняет порты источника, и проброс того же диапазона
    /// для входящих соединений не сработает).
    fn note_nat_remap(&mut self, side: &str, peer: &str, candidate: &str) {
        if self.nat_remap_logged {
            return;
        }
        let Some((mapped, local)) = webrtc::srflx_port_remap(candidate) else {
            return;
        };
        if mapped == local {
            return;
        }
        self.nat_remap_logged = true;
        diagnostics::stream_log(
            "webrtc",
            &format!(
                "{side}: NAT remapped local port {local} to {mapped} for {peer}: router does not preserve source ports; forward UDP/TCP {} on the router, or enable UPnP / set PROTEWINE_TURN on the Host",
                webrtc::ice_port_range_label()
            ),
        );
    }

    /// Текст ошибки ICE-провала с подсказкой, что проверить.
    fn failure_hint(&self) -> String {
        let ports = webrtc::ice_port_range_label();
        if self.local_srflx == 0 && self.local_relay == 0 {
            format!(
                "no STUN/TURN candidates and no direct route: open UDP or forward UDP {ports} to the Host, or set PROTEWINE_STUN / PROTEWINE_TURN on the Host"
            )
        } else {
            format!(
                "candidates exist but no working pair: forward UDP/TCP {ports} to the Host, open UDP or use TURN"
            )
        }
    }
}

struct HostPeer {
    info: PeerInfo,
    slot: u8,
    webrtc: Arc<Mutex<WebRtcSession>>,
    stream_key: StreamKey,
    quality: QualityController,
    desired_bitrate_kbps: u32,
    audio_packetizer: OpusRtpPacketizer,
    audio_timestamp: u32,
    validator: SequenceValidator,
    client_hash: u32,
    session_hash: u32,
    control_open: bool,
    input_open: bool,
    connected: bool,
    input_events: u64,
    metrics: WebRtcMetrics,
    metrics_updated_ms: u64,
    last_stats_us: u64,
    error: Option<String>,
    connected_at_ms: u64,
    last_quality_broadcast: Option<(u8, u32, u32, u32, u32)>,
    telemetry: Option<ClientTelemetry>,
    audio_started: bool,
    answer_received: bool,
    pending_candidates: Vec<(u32, String)>,
    last_latency_ms: u32,
    ice: IceCounters,
}

struct HostRuntime {
    config: HostConfig,
    capture: CaptureEngine,
    capture_dims: Arc<CaptureDimensions>,
    capture_size: (u32, u32),
    audio_engine: Option<HostAudioEngine>,
    audio_error: Option<String>,
    signaling: SignalingServer,
    session_id: String,
    invite_code: String,
    pending: HashMap<String, PeerInfo>,
    active: HashMap<String, HostPeer>,
    video_tx: Sender<HostVideoCommand>,
    feedback_rx: Receiver<HostVideoFeedback>,
    status: Arc<Mutex<HostStatus>>,
    diagnostics: Arc<Mutex<DiagnosticsCollector>>,
    commands_rx: Receiver<HostCommand>,
    stop: Arc<AtomicBool>,
    slot_gamepads: Vec<Option<VirtualGamepad>>,
    slot_gamepad_errors: Vec<Option<String>>,
    last_status_publish_us: u64,
    last_error: Option<String>,
    last_budget_us: u64,
    port: u16,
    video_join: Option<JoinHandle<()>>,
}

impl HostRuntime {
    #[allow(clippy::too_many_arguments)]
    fn new(
        config: HostConfig,
        capture: CaptureEngine,
        capture_dims: Arc<CaptureDimensions>,
        audio_engine: Option<HostAudioEngine>,
        audio_error: Option<String>,
        signaling: SignalingServer,
        session_id: String,
        invite_code: String,
        status: Arc<Mutex<HostStatus>>,
        diagnostics: Arc<Mutex<DiagnosticsCollector>>,
        video_tx: Sender<HostVideoCommand>,
        feedback_rx: Receiver<HostVideoFeedback>,
        video_join: JoinHandle<()>,
        commands_rx: Receiver<HostCommand>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        let capture_size = capture_dims.load();
        Self {
            config,
            capture,
            capture_dims,
            capture_size,
            audio_engine,
            audio_error,
            signaling,
            session_id,
            invite_code,
            pending: HashMap::new(),
            active: HashMap::new(),
            video_tx,
            feedback_rx,
            status,
            diagnostics,
            commands_rx,
            stop,
            slot_gamepads: (0..gamepad_transport::MAX_SLOTS).map(|_| None).collect(),
            slot_gamepad_errors: (0..gamepad_transport::MAX_SLOTS).map(|_| None).collect(),
            last_status_publish_us: 0,
            last_error: None,
            last_budget_us: 0,
            port: 0,
            video_join: Some(video_join),
        }
    }

    fn run(&mut self, port: u16) {
        self.port = port;
        self.refresh_capture_size();
        {
            let mut status = self.status.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            status.capture_width = self.capture_size.0;
            status.capture_height = self.capture_size.1;
            status.port = port;
        }
        self.publish_status();
        while !self.stop.load(Ordering::Acquire) {
            self.refresh_capture_size();
            self.handle_commands();
            self.handle_signaling();
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            self.poll_webrtc();
            self.poll_feedback();
            self.pump_audio();
            self.update_stats_and_quality();
            let now = now_us();
            if now.saturating_sub(self.last_status_publish_us) >= 200_000 {
                self.publish_status();
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        let ids: Vec<String> = self.active.keys().cloned().collect();
        for id in ids {
            if let Some(peer) = self.active.remove(&id) {
                let _ = self.signaling.send_to(&id, SignalingCommand::Close {
                    reason: "Host ended the streaming session".to_string(),
                });
                let _ = peer.slot;
            }
        }
        for gamepad in self.slot_gamepads.iter_mut().flatten() {
            gamepad.release_all();
        }
        self.signaling.stop();
        if let Some(mut audio) = self.audio_engine.take() {
            audio.stop();
        }
        self.capture.stop();
        if let Some(join) = self.video_join.take() {
            let _ = join.join();
        }
        let diagnostics = self
            .diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot();
        let mut status = self.status.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        status.running = false;
        status.pending.clear();
        status.clients.clear();
        status.diagnostics = diagnostics;
    }

    /// Синхронизировать фактический размер кадров захвата с клиентскими
    /// QualityController: при смене разрешения игры/экрана пересчитываем
    /// целевые потоки и сообщаем клиентам новый размер, не апскейлим.
    fn refresh_capture_size(&mut self) {
        let (width, height) = self.capture_dims.load();
        if width == 0 || height == 0 || (width, height) == self.capture_size {
            return;
        }
        self.capture_size = (width, height);
        {
            let mut status = self
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            status.capture_width = width;
            status.capture_height = height;
        }
        let ids: Vec<String> = self.active.keys().cloned().collect();
        for client_id in ids {
            if let Some(peer) = self.active.get_mut(&client_id) {
                peer.quality.set_native_size(width, height);
            }
            self.refresh_peer_key(&client_id);
            self.broadcast_quality(&client_id);
        }
    }

    fn publish_status(&mut self) {
        self.last_status_publish_us = now_us();
        let pending: Vec<PendingClient> = self
            .pending
            .values()
            .map(|info| PendingClient {
                client_id: info.client_id.clone(),
                name: info.name.clone(),
                address: info.address.clone(),
                version: info.version.clone(),
                profile: info
                    .profile
                    .map(profile_label_lower)
                    .unwrap_or_else(|| "1080p60".to_string()),
                requested_at_ms: info.connected_at_ms,
            })
            .collect();
        let now = now_ms();
        let clients: Vec<HostClientStatus> = self
            .active
            .values()
            .map(|peer| {
                let decision = peer.quality.current();
                let (width, height) = peer.quality.target_size();
                let profile = quality::profile_by_id(decision.profile_id);
                HostClientStatus {
                    client_id: peer.info.client_id.clone(),
                    name: peer.info.name.clone(),
                    address: peer.info.address.clone(),
                    slot: Some(peer.slot),
                    state: if peer.connected {
                        "connected".to_string()
                    } else {
                        "negotiating".to_string()
                    },
                    ping_ms: peer.metrics.rtt_ms,
                    loss_percent: peer.metrics.loss_percent,
                    jitter_ms: peer.metrics.jitter_ms,
                    bitrate_kbps: decision.bitrate_kbps,
                    width,
                    height,
                    fps: decision.fps,
                    profile: profile.label.to_string(),
                    profile_id: decision.profile_id,
                    input_ready: peer.input_open
                        && self
                            .slot_gamepads
                            .get(usize::from(peer.slot))
                            .is_some_and(Option::is_some),
                    input_events: peer.input_events,
                    input_error: self
                        .slot_gamepad_errors
                        .get(usize::from(peer.slot))
                        .cloned()
                        .flatten(),
                    error: peer.error.clone(),
                    connected_at_ms: peer.connected_at_ms,
                    stats_age_ms: now.saturating_sub(peer.metrics_updated_ms),
                }
            })
            .collect();
        let diagnostics = self
            .diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot();
        let mut status = self.status.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        status.running = !self.stop.load(Ordering::Acquire);
        status.invite_code = self.invite_code.clone();
        status.port = self.port;
        status.audio_ok = self.audio_engine.is_some();
        status.audio_error = self.audio_error.clone();
        status.pending = pending;
        status.clients = clients;
        status.last_error = self.last_error.clone();
        status.diagnostics = diagnostics;
    }

    /// ICE-серверы для своих peer'ов и для клиентов (Welcome.iceServers).
    /// STUN по умолчанию — публичный (`PROTEWINE_STUN=off` выключает);
    /// TURN подключается только явно (`PROTEWINE_TURN` или настройка Host).
    fn ice_servers(&self) -> Vec<IceServer> {
        let mut servers = Vec::new();
        let stun = webrtc::resolve_stun_server(self.config.stun_server.clone());
        let turn = webrtc::resolve_turn_server(self.config.turn_server.clone());
        if let Some(url) = stun {
            servers.push(IceServer {
                urls: vec![url],
                username: None,
                credential: None,
            });
        }
        if let Some(url) = turn {
            servers.push(IceServer {
                urls: vec![url],
                username: None,
                credential: None,
            });
        }
        servers
    }

    fn handle_commands(&mut self) {
        loop {
            let command = match self.commands_rx.try_recv() {
                Ok(command) => command,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            };
            match command {
                HostCommand::Accept { client_id, slot, reply } => {
                    let result = self.accept_client(&client_id, slot);
                    if result.is_ok() {
                        self.publish_status();
                    }
                    let _ = reply.send(result);
                }
                HostCommand::Reject { client_id, reply } => {
                    let result = self.reject_client(&client_id);
                    if result.is_ok() {
                        self.publish_status();
                    }
                    let _ = reply.send(result);
                }
                HostCommand::Kick { client_id, reply } => {
                    let result = self.kick_client(&client_id);
                    if result.is_ok() {
                        self.publish_status();
                    }
                    let _ = reply.send(result);
                }
                HostCommand::Reassign { client_id, slot, reply } => {
                    let result = self.reassign_client(&client_id, slot);
                    if result.is_ok() {
                        self.publish_status();
                    }
                    let _ = reply.send(result);
                }
                HostCommand::NewInviteCode { reply } => {
                    let result = signaling::generate_invite_code().map(|code| {
                        self.signaling.set_invite_code(code.clone());
                        self.invite_code = code.clone();
                        self.publish_status();
                        code
                    });
                    let _ = reply.send(result);
                }
                HostCommand::SetDiagnostics { extended, reply } => {
                    self.diagnostics
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .set_extended(extended);
                    self.publish_status();
                    let _ = reply.send(Ok(()));
                }
            }
        }
    }

    fn ensure_slot_gamepad(&mut self, slot: u8) -> Result<(), String> {
        let index = usize::from(slot);
        if self.slot_gamepads.get(index).and_then(Option::as_ref).is_some() {
            self.slot_gamepad_errors[index] = None;
            return Ok(());
        }
        match VirtualGamepad::open(slot) {
            Ok(device) => {
                self.slot_gamepads[index] = Some(device);
                self.slot_gamepad_errors[index] = None;
                Ok(())
            }
            Err(error) => {
                self.slot_gamepad_errors[index] = Some(error.clone());
                Err(error)
            }
        }
    }

    fn accept_client(&mut self, client_id: &str, requested_slot: Option<u8>) -> Result<(), String> {
        let Some(info) = self.pending.get(client_id).cloned() else {
            return Err(format!("client {client_id} is not awaiting approval"));
        };
        if self.active.len() >= signaling::MAX_CLIENTS {
            return Err("maximum number of clients (4) already connected".to_string());
        }
        let slot = match requested_slot {
            Some(slot) => {
                if usize::from(slot) >= gamepad_transport::MAX_SLOTS {
                    return Err(format!("slot {slot} out of range 0..3"));
                }
                if self.active.values().any(|peer| peer.slot == slot) {
                    return Err(format!("slot {slot} is already taken"));
                }
                slot
            }
            None => (0..gamepad_transport::MAX_SLOTS as u8)
                .find(|slot| !self.active.values().any(|peer| peer.slot == *slot))
                .ok_or_else(|| "no free gamepad slots".to_string())?,
        };
        let video_ssrc = random_u32();
        let audio_ssrc = random_u32();
        let ice_servers = self.ice_servers();
        let mut webrtc_config = WebRtcConfig::host(video_ssrc, audio_ssrc);
        if let Some(stun) = ice_servers
            .iter()
            .flat_map(|server| server.urls.iter())
            .find(|url| url.to_ascii_lowercase().starts_with("stun"))
        {
            webrtc_config.stun_server = Some(stun.clone());
        }
        if let Some(turn) = ice_servers
            .iter()
            .flat_map(|server| server.urls.iter())
            .find(|url| url.to_ascii_lowercase().starts_with("turn"))
        {
            webrtc_config.turn_server = Some(turn.clone());
        }
        if !ice_servers.is_empty() {
            webrtc_config.latency_ms = webrtc::DEFAULT_WAN_LATENCY_MS;
        }
        let requested_profile = info.profile.unwrap_or(quality::DEFAULT_PROFILE_ID);
        let now = now_ms();
        let (native_width, native_height) = self.capture_dims.load();
        let qc = QualityController::new(
            requested_profile,
            0,
            requested_profile,
            native_width,
            native_height,
            None,
            now,
        );
        let desired_bitrate_kbps = qc.bitrate_kbps();
        let (width, height) = qc.target_size();
        let key = StreamKey::new(width, height, qc.fps(), qc.bitrate_kbps());
        // profile-level-id в SDP должен соответствовать геометрии/FPS потока;
        // WebRtcSession::create должен получить его до генерации offer.
        webrtc_config.video_profile_level_id =
            webrtc::h264_profile_level_id(key.width, key.height, key.fps);
        let webrtc = WebRtcSession::create(&webrtc_config)?;
        let webrtc = Arc::new(Mutex::new(webrtc));
        // Виртуальный контроллер живёт на слот постоянно: его evdev-узел
        // не пересоздаётся при переназначении, иначе игра теряет устройство.
        let _ = self.ensure_slot_gamepad(slot);
        if !self.signaling.send_to(
            client_id,
            SignalingCommand::Accept {
                slot,
                ice_servers,
            },
        ) {
            return Err("client disconnected before approval".to_string());
        }
        let audio_packetizer = OpusRtpPacketizer::new(audio_ssrc);
        let connected_at_ms = info.connected_at_ms;
        let peer = HostPeer {
            info,
            slot,
            webrtc: webrtc.clone(),
            stream_key: key,
            quality: qc,
            desired_bitrate_kbps,
            audio_packetizer,
            audio_timestamp: 0,
            validator: SequenceValidator::default(),
            client_hash: gamepad_transport::id_hash(client_id),
            session_hash: gamepad_transport::id_hash(&self.session_id),
            control_open: false,
            input_open: false,
            connected: false,
            input_events: 0,
            metrics: WebRtcMetrics::default(),
            metrics_updated_ms: 0,
            last_stats_us: 0,
            error: None,
            connected_at_ms,
            last_quality_broadcast: None,
            telemetry: None,
            audio_started: false,
            answer_received: false,
            ice: IceCounters::default(),
            pending_candidates: Vec::new(),
            last_latency_ms: webrtc_config.latency_ms,
        };
        if self
            .video_tx
            .send(HostVideoCommand::AddPeer {
                client_id: client_id.to_string(),
                key,
                webrtc,
                video_ssrc,
            })
            .is_err()
        {
            return Err("host video stream stopped".to_string());
        }
        self.pending.remove(client_id);
        self.active.insert(client_id.to_string(), peer);
        diagnostics::stream_log(
            "host",
            &format!(
                "client {client_id} accepted on slot {slot}, profile {}",
                quality::profile_by_id(requested_profile).label
            ),
        );
        Ok(())
    }

    fn reject_client(&mut self, client_id: &str) -> Result<(), String> {
        if self.pending.remove(client_id).is_some() {
            self.signaling.send_to(
                client_id,
                SignalingCommand::Reject {
                    reason: "Host rejected the connection".to_string(),
                },
            );
            diagnostics::stream_log("host", &format!("client {client_id} rejected"));
            return Ok(());
        }
        if self.active.contains_key(client_id) {
            return Err("client already accepted; use kick".to_string());
        }
        Err(format!("client {client_id} not found"))
    }

    fn kick_client(&mut self, client_id: &str) -> Result<(), String> {
        if self.active.contains_key(client_id) {
            self.signaling.send_to(
                client_id,
                SignalingCommand::Kick {
                    reason: "Host kicked the player".to_string(),
                },
            );
            self.cleanup_peer(client_id, "kick", false);
            diagnostics::stream_log("host", &format!("client {client_id} disconnected"));
            return Ok(());
        }
        if self.pending.remove(client_id).is_some() {
            self.signaling.send_to(
                client_id,
                SignalingCommand::Reject {
                    reason: "Host rejected the connection".to_string(),
                },
            );
            return Ok(());
        }
        Err(format!("client {client_id} not found"))
    }

    fn reassign_client(&mut self, client_id: &str, slot: u8) -> Result<(), String> {
        if usize::from(slot) >= gamepad_transport::MAX_SLOTS {
            return Err(format!("slot {slot} out of range 0..3"));
        }
        let Some(peer) = self.active.get(client_id) else {
            return Err(format!("client {client_id} not connected"));
        };
        let current_slot = peer.slot;
        if current_slot == slot {
            return Ok(());
        }
        let other_id = self
            .active
            .iter()
            .find(|(id, other)| id.as_str() != client_id && other.slot == slot)
            .map(|(id, _)| id.clone());
        self.ensure_slot_gamepad(slot)?;
        self.ensure_slot_gamepad(current_slot)?;
        if let Some(device) = self.slot_gamepads[usize::from(current_slot)].as_mut() {
            device.release_all();
        }
        if other_id.is_some() {
            if let Some(device) = self.slot_gamepads[usize::from(slot)].as_mut() {
                device.release_all();
            }
        }
        if let Some(peer) = self.active.get_mut(client_id) {
            peer.slot = slot;
        }
        if let Some(other_id) = &other_id {
            if let Some(other) = self.active.get_mut(other_id) {
                other.slot = current_slot;
            }
            self.send_slot_update(other_id, current_slot);
        }
        self.send_slot_update(client_id, slot);
        diagnostics::stream_log(
            "host",
            &format!("client {client_id} reassigned to slot {slot}"),
        );
        Ok(())
    }

    fn send_slot_update(&mut self, client_id: &str, slot: u8) {
        let Some(peer) = self.active.get(client_id) else {
            return;
        };
        if !peer.control_open {
            return;
        }
        let message = HostControl::Slot { slot };
        let Ok(bytes) = serde_json::to_vec(&message) else {
            return;
        };
        let webrtc = peer.webrtc.clone();
        let _ = webrtc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .send_channel(CHANNEL_CONTROL, &bytes);
    }

    fn cleanup_peer(&mut self, client_id: &str, reason: &str, close_signaling: bool) {
        if let Some(peer) = self.active.remove(client_id) {
            if let Some(device) = self.slot_gamepads[usize::from(peer.slot)].as_mut() {
                device.release_all();
            }
            let _ = self.video_tx.send(HostVideoCommand::RemovePeer {
                client_id: client_id.to_string(),
            });
            if close_signaling {
                let _ = self.signaling.send_to(
                    client_id,
                    SignalingCommand::Close {
                        reason: reason.to_string(),
                    },
                );
            }
            diagnostics::stream_log("host", &format!("client {client_id} session closed ({reason})"));
        }
        self.pending.remove(client_id);
    }

    fn handle_signaling(&mut self) {
        loop {
            let event = match self.signaling.events().try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            };
            match event {
                SignalingEvent::Hello(info) => {
                    if self.active.len() >= signaling::MAX_CLIENTS {
                        self.signaling.send_to(
                            &info.client_id,
                            SignalingCommand::Reject {
                                reason: "maximum number of clients already connected".to_string(),
                            },
                        );
                        continue;
                    }
                    if self.pending.len() >= signaling::MAX_PENDING {
                        self.signaling.send_to(
                            &info.client_id,
                            SignalingCommand::Reject {
                                reason: "too many pending connections".to_string(),
                            },
                        );
                        continue;
                    }
                    if self.active.contains_key(&info.client_id)
                        || self.pending.contains_key(&info.client_id)
                    {
                        self.signaling.send_to(
                            &info.client_id,
                            SignalingCommand::Reject {
                                reason: "client already connected".to_string(),
                            },
                        );
                        continue;
                    }
                    diagnostics::stream_log(
                        "host",
                        &format!(
                            "connection request {} ({}) from {}",
                            info.name, info.client_id, info.address
                        ),
                    );
                    self.pending.insert(info.client_id.clone(), info);
                }
                SignalingEvent::Answer { client_id, sdp } => {
                    if let Some(peer) = self.active.get_mut(&client_id) {
                        let webrtc = peer.webrtc.clone();
                        let result = webrtc
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .set_remote_sdp(&sdp, false);
                        match result {
                            Ok(()) => {
                                peer.answer_received = true;
                                let pending = std::mem::take(&mut peer.pending_candidates);
                                for (mline, candidate) in pending {
                                    let _ = webrtc
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                                        .add_ice(mline.min(i32::MAX as u32) as i32, &candidate);
                                }
                            }
                            Err(error) => {
                                peer.error = Some(error.clone());
                                diagnostics::stream_error("webrtc", &error);
                            }
                        }
                    }
                }
                SignalingEvent::Candidate {
                    client_id,
                    mline_index,
                    candidate,
                } => {
                    if let Some(peer) = self.active.get_mut(&client_id) {
                        let kind = peer.ice.note_remote(&candidate);
                        diagnostics::stream_log(
                            "webrtc",
                            &format!(
                                "host: remote candidate {kind} (mline {mline_index}) from {client_id}: {}",
                                candidate.trim()
                            ),
                        );
                        if !peer.answer_received {
                            if peer.pending_candidates.len() < 64 {
                                peer.pending_candidates.push((mline_index, candidate));
                            }
                        } else {
                            let webrtc = peer.webrtc.clone();
                            let result = webrtc
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .add_ice(mline_index.min(i32::MAX as u32) as i32, &candidate);
                            if let Err(error) = result {
                                diagnostics::stream_error("webrtc", &error);
                            }
                        }
                    }
                }
                SignalingEvent::Bye { client_id, reason } => {
                    self.cleanup_peer(&client_id, &format!("bye: {reason}"), false);
                }
                SignalingEvent::Disconnected { client_id, reason } => {
                    if self.active.contains_key(&client_id) || self.pending.contains_key(&client_id) {
                        diagnostics::stream_log(
                            "host",
                            &format!("client {client_id} signaling closed: {reason}"),
                        );
                    }
                    self.cleanup_peer(&client_id, "signal disconnected", false);
                }
                SignalingEvent::InvalidConnection { address, reason } => {
                    self.last_error = Some(format!("{address}: {reason}"));
                    diagnostics::stream_error("signaling", &format!("{address}: {reason}"));
                }
            }
        }
    }

    fn poll_webrtc(&mut self) {
        let ids: Vec<String> = self.active.keys().cloned().collect();
        for client_id in ids {
            if !self.active.contains_key(&client_id) {
                continue;
            }
            let events = {
                let Some(peer) = self.active.get(&client_id) else {
                    continue;
                };
                let webrtc = peer.webrtc.clone();
                let guard = webrtc
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut events = Vec::new();
                loop {
                    match guard.poll_event(0) {
                        Ok(Some(event)) => events.push(event),
                        Ok(None) => break,
                        Err(error) => {
                            diagnostics::stream_error("webrtc", &error);
                            break;
                        }
                    }
                }
                events
            };
            for event in events {
                if !self.active.contains_key(&client_id) {
                    break;
                }
                match event {
                    TransportEvent::SdpOffer(sdp) => {
                        let _ = self.signaling.send_to(
                            &client_id,
                            SignalingCommand::Offer { sdp },
                        );
                    }
                    TransportEvent::IceCandidate { mline, candidate } => {
                        if let Some(peer) = self.active.get_mut(&client_id) {
                            let kind = peer.ice.note_local(&candidate);
                            diagnostics::stream_log(
                                "webrtc",
                                &format!(
                                    "host: local candidate {kind} (mline {mline}) for {client_id}: {}",
                                    candidate.trim()
                                ),
                            );
                            peer.ice.note_nat_remap("host", &client_id, &candidate);
                        }
                        let _ = self.signaling.send_to(
                            &client_id,
                            SignalingCommand::Candidate {
                                mline_index: mline.max(0) as u32,
                                candidate,
                            },
                        );
                    }
                    TransportEvent::ConnectionState(state) => {
                        let peer_state = PeerState::from_i32(state);
                        let summary = {
                            let Some(peer) = self.active.get(&client_id) else {
                                continue;
                            };
                            let metrics = peer.webrtc.lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .metrics();
                            let ice_text = format!(
                                "{} (ice {}, gathering {}; {})",
                                match peer_state {
                                    PeerState::New => "new",
                                    PeerState::Connecting => "connecting",
                                    PeerState::Connected => "connected",
                                    PeerState::Disconnected => "disconnected",
                                    PeerState::Failed => "failed",
                                    PeerState::Closed => "closed",
                                },
                                webrtc::ice_connection_label(metrics.ice_state),
                                webrtc::ice_gathering_label(metrics.ice_gathering),
                                peer.ice.summary()
                            );
                            (ice_text, peer.ice.failure_hint())
                        };
                        diagnostics::stream_log(
                            "webrtc",
                            &format!("host: connection {client_id} → {}", summary.0),
                        );
                        let remove = {
                            let Some(peer) = self.active.get_mut(&client_id) else {
                                continue;
                            };
                            peer.connected = peer_state == PeerState::Connected;
                            peer.metrics.connection_state = peer_state;
                            matches!(peer_state, PeerState::Failed | PeerState::Closed)
                        };
                        if peer_state != PeerState::Connected {
                            let slot = self.active.get(&client_id).map(|peer| peer.slot);
                            if let Some(slot) = slot {
                                if let Some(device) = self.slot_gamepads[usize::from(slot)].as_mut() {
                                    device.release_all();
                                }
                            }
                        }
                        let _ = self.video_tx.send(HostVideoCommand::SetPeerActive {
                            client_id: client_id.clone(),
                            active: peer_state == PeerState::Connected,
                        });
                        if peer_state == PeerState::Connected {
                            self.refresh_peer_key(&client_id);
                            self.broadcast_quality(&client_id);
                            // Новый клиент мог подключиться к уже работающему
                            // общему кодировщику после его последнего IDR:
                            // запрашиваем свежий ключевой кадр сразу.
                            let _ = self.video_tx.send(HostVideoCommand::RequestKeyframe {
                                client_id: client_id.clone(),
                            });
                        }
                        if remove {
                            let reason = if peer_state == PeerState::Failed {
                                format!("webrtc ice failed: {}; {}", summary.0, summary.1)
                            } else {
                                format!("webrtc closed: {}", summary.0)
                            };
                            self.cleanup_peer(&client_id, &reason, true);
                            break;
                        }
                    }
                    TransportEvent::ChannelOpen(channel) => {
                        {
                            let Some(peer) = self.active.get_mut(&client_id) else {
                                continue;
                            };
                            match channel {
                                CHANNEL_CONTROL => peer.control_open = true,
                                CHANNEL_INPUT => peer.input_open = true,
                                _ => {}
                            }
                        }
                        if channel == CHANNEL_CONTROL {
                            let slot = self
                                .active
                                .get(&client_id)
                                .map(|peer| peer.slot);
                            if let Some(slot) = slot {
                                self.send_slot_update(&client_id, slot);
                            }
                            self.broadcast_quality(&client_id);
                        }
                    }
                    TransportEvent::ChannelClose(channel) => {
                        let Some(peer) = self.active.get_mut(&client_id) else {
                            continue;
                        };
                        match channel {
                            CHANNEL_CONTROL => peer.control_open = false,
                            CHANNEL_INPUT => {
                                peer.input_open = false;
                            }
                            _ => {}
                        }
                    }
                    TransportEvent::ChannelMessage { channel, data } => {
                        self.handle_channel_message(&client_id, channel, &data);
                    }
                    TransportEvent::Error(message) => {
                        if let Some(peer) = self.active.get_mut(&client_id) {
                            peer.error = Some(message.clone());
                        }
                        diagnostics::stream_error("webrtc", &message);
                    }
                    _ => {}
                }
            }
        }
    }

    fn handle_channel_message(&mut self, client_id: &str, channel: i32, data: &[u8]) {
        if channel == CHANNEL_INPUT {
            let started = now_us();
            let packet = match GamepadPacket::decode(data) {
                Ok(packet) => packet,
                Err(_) => return,
            };
            let slot = {
                let Some(peer) = self.active.get_mut(client_id) else {
                    return;
                };
                if !gamepad_transport::validate_packet(
                    &packet,
                    peer.client_hash,
                    peer.session_hash,
                    &mut peer.validator,
                ) {
                    return;
                }
                peer.slot
            };
            let applied = match self.slot_gamepads[usize::from(slot)].as_mut() {
                Some(gamepad) => gamepad.apply(&packet),
                None => Err("slot virtual gamepad unavailable".to_string()),
            };
            if let Err(error) = applied {
                self.slot_gamepad_errors[usize::from(slot)] = Some(error);
            } else if let Some(peer) = self.active.get_mut(client_id) {
                peer.input_events = peer.input_events.wrapping_add(1);
            }
            let elapsed = now_us().saturating_sub(started);
            self.diagnostics
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .record(Stage::Input, elapsed);
            return;
        }
        if channel != CHANNEL_CONTROL {
            return;
        }
        let Ok(text) = std::str::from_utf8(data) else {
            return;
        };
        let Ok(message) = serde_json::from_str::<ClientControl>(text) else {
            return;
        };
        match message {
            ClientControl::SetQuality {
                profile,
                bitrate_kbps,
                fps,
            } => {
                let now = now_ms();
                {
                    let Some(peer) = self.active.get_mut(client_id) else {
                        return;
                    };
                    let mut profile_id = peer.quality.profile_id();
                    let explicit_profile = profile
                        .as_ref()
                        .and_then(|name| quality::parse_profile_id(name));
                    if let Some(parsed) = explicit_profile {
                        profile_id = parsed;
                    }
                    let max_bitrate = quality::profile_by_id(profile_id).max_bitrate_kbps;
                    let normalized_bitrate = bitrate_kbps.map(|value| value.clamp(300, max_bitrate));
                    let normalized_fps = fps.map(|value| value.clamp(30, 60));
                    peer.quality.set_profile(profile_id, normalized_bitrate, normalized_fps, now);
                    if let Some(parsed) = explicit_profile {
                        peer.quality.set_max_profile(parsed);
                    }
                    peer.desired_bitrate_kbps = normalized_bitrate
                        .unwrap_or(quality::profile_by_id(profile_id).default_bitrate_kbps);
                }
                // Сразу пересчитываем общий бюджет: иначе старый лимит от
                // предыдущего профиля мог урезать только что выбранный
                // (720p30 1800 kbps → 1080p30 оставался 1800 kbps).
                self.rebalance_host_budget(now_us(), true);
                self.refresh_peer_key(client_id);
                self.broadcast_quality(client_id);
            }
            ClientControl::Stats {
                rtt_ms,
                jitter_ms,
                loss_percent,
                available_kbps,
                fps,
                decode_ms,
                render_ms,
                queue_frames,
                bitrate_kbps,
            } => {
                let Some(peer) = self.active.get_mut(client_id) else {
                    return;
                };
                // Значения приходят от клиента: ограничиваем диапазоны, чтобы
                // некорректная телеметрия не обрушила качество остальным.
                peer.telemetry = Some(ClientTelemetry {
                    rtt_ms: rtt_ms.clamp(0.0, 2000.0),
                    jitter_ms: jitter_ms.clamp(0.0, 1000.0),
                    loss_percent: loss_percent.clamp(0.0, 100.0),
                    available_kbps: available_kbps.min(500_000),
                    fps: fps.clamp(0.0, 240.0),
                    decode_ms: decode_ms.clamp(0.0, 1000.0),
                    render_ms: render_ms.clamp(0.0, 1000.0),
                    queue_frames: queue_frames.min(1000),
                    bitrate_kbps: bitrate_kbps.min(1_000_000),
                });
            }
            ClientControl::RequestKeyframe => {
                let _ = self.video_tx.send(HostVideoCommand::RequestKeyframe {
                    client_id: client_id.to_string(),
                });
            }
            ClientControl::Ping { seq, sent_at_ms } => {
                let Some(peer) = self.active.get(client_id) else {
                    return;
                };
                if !peer.control_open {
                    return;
                }
                let message = HostControl::Pong { seq, sent_at_ms };
                let Ok(bytes) = serde_json::to_vec(&message) else {
                    return;
                };
                let webrtc = peer.webrtc.clone();
                let _ = webrtc
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .send_channel(CHANNEL_CONTROL, &bytes);
            }
        }
    }

    fn poll_feedback(&mut self) {
        loop {
            match self.feedback_rx.try_recv() {
                Ok(HostVideoFeedback::Error { client_id, message }) => {
                    if let Some(id) = client_id {
                        if let Some(peer) = self.active.get_mut(&id) {
                            peer.error = Some(message.clone());
                        }
                    }
                    self.last_error = Some(message.clone());
                    diagnostics::stream_error("video", &message);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
    }

    fn pump_audio(&mut self) {
        let Some(engine) = self.audio_engine.as_ref() else {
            return;
        };
        loop {
            let Some(frame) = engine.try_recv() else {
                break;
            };
            let now_us = now_us();
            for peer in self.active.values_mut() {
                if !peer.connected {
                    continue;
                }
                if !peer.audio_started {
                    // Привязываем аудио RTP-метку к тому же монотонному
                    // времени, что и видео (90 kHz / 48 kHz), чтобы у
                    // клиента была общая временная шкала потоков.
                    peer.audio_timestamp = ((u128::from(now_us) * 48_000 / 1_000_000) & 0xffff_ffff) as u32;
                    peer.audio_started = true;
                }
                let packet = peer.audio_packetizer.packetize(&frame.data, peer.audio_timestamp);
                peer.audio_timestamp = peer
                    .audio_timestamp
                    .wrapping_add(OPUS_FRAME_SAMPLES as u32);
                let webrtc = peer.webrtc.clone();
                let guard = webrtc
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // Аудио 20 мс мало, но при заторе транспорта не копим очередь.
                if guard.rtp_level_bytes(MEDIA_AUDIO) <= 4 * 1024 {
                    let _ = guard.push_rtp(MEDIA_AUDIO, &packet);
                }
            }
        }
    }

    fn refresh_peer_key(&mut self, client_id: &str) {
        let Some(peer) = self.active.get_mut(client_id) else {
            return;
        };
        let (width, height) = peer.quality.target_size();
        let new_key = StreamKey::new(
            width,
            height,
            peer.quality.fps(),
            peer.quality.bitrate_kbps(),
        );
        if new_key != peer.stream_key {
            peer.stream_key = new_key;
            let _ = self.video_tx.send(HostVideoCommand::UpdatePeer {
                client_id: client_id.to_string(),
                key: new_key,
            });
        }
    }

    fn broadcast_quality(&mut self, client_id: &str) {
        let Some(peer) = self.active.get(client_id) else {
            return;
        };
        if !peer.control_open {
            return;
        }
        let decision = peer.quality.current();
        let (width, height) = peer.quality.target_size();
        let message = HostControl::QualityState {
            profile: profile_label_lower(decision.profile_id),
            profile_id: decision.profile_id,
            bitrate_kbps: decision.bitrate_kbps,
            fps: decision.fps,
            width,
            height,
        };
        let Ok(bytes) = serde_json::to_vec(&message) else {
            return;
        };
        let webrtc = peer.webrtc.clone();
        let _ = webrtc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .send_channel(CHANNEL_CONTROL, &bytes);
        if let Some(peer) = self.active.get_mut(client_id) {
            peer.last_quality_broadcast = Some((
                decision.profile_id,
                decision.bitrate_kbps,
                decision.fps,
                width,
                height,
            ));
        }
    }

    fn update_stats_and_quality(&mut self) {
        let now_us = now_us();
        let now_ms = now_us / 1000;
        let ids: Vec<String> = self.active.keys().cloned().collect();
        for client_id in ids {
            let Some(peer) = self.active.get(&client_id) else {
                continue;
            };
            if now_us.saturating_sub(peer.last_stats_us) < 500_000 {
                continue;
            }
            let webrtc = peer.webrtc.clone();
            let metrics = {
                let guard = webrtc
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.request_stats();
                guard.metrics()
            };
            let mut latency_update: Option<u32> = None;
            let mut changed = false;
            let mut broadcast = false;
            let mut network_for_diag = None;
            {
                let Some(peer) = self.active.get_mut(&client_id) else {
                    continue;
                };
                peer.last_stats_us = now_us;
                peer.metrics = metrics;
                peer.metrics_updated_ms = now_ms;
                if peer.connected {
                    let wanted_latency = webrtc::adaptive_latency_ms(
                        metrics.jitter_ms,
                        metrics.loss_percent,
                        metrics.rtt_ms,
                    );
                    if wanted_latency.abs_diff(peer.last_latency_ms) >= 2 {
                        peer.last_latency_ms = wanted_latency;
                        latency_update = Some(wanted_latency);
                    }
                    let mut network = NetworkMetrics {
                        rtt_ms: metrics.rtt_ms,
                        jitter_ms: metrics.jitter_ms,
                        loss_percent: metrics.loss_percent,
                        available_kbps: 0,
                        frames_per_second: peer.quality.fps() as f32,
                        bitrate_kbps: peer.quality.bitrate_kbps(),
                        queue_frames: 0,
                    };
                    if let Some(client) = peer.telemetry {
                        let host_measured = metrics.have_remote_inbound
                            || metrics.rtt_ms > 0.0
                            || metrics.loss_percent > 0.0;
                        if !host_measured {
                            network.rtt_ms = client.rtt_ms;
                            network.jitter_ms = client.jitter_ms;
                            network.loss_percent = client.loss_percent;
                        } else {
                            network.jitter_ms = network.jitter_ms.max(client.jitter_ms);
                            network.loss_percent = network.loss_percent.max(client.loss_percent);
                        }
                        network.available_kbps = client.available_kbps;
                        network.frames_per_second = client.fps;
                        network.queue_frames = client.queue_frames;
                    }
                    let mut sample = QualitySample::from_network(&network, now_ms);
                    if let Some(client) = peer.telemetry {
                        sample.decode_ms = client.decode_ms;
                        sample.render_ms = client.render_ms;
                        if client.bitrate_kbps > 0 {
                            sample.current_bitrate_kbps = client.bitrate_kbps;
                        }
                    }
                    let before = peer.quality.current();
                    let decision = peer.quality.apply(&sample);
                    network_for_diag = Some(network);
                    if decision.action != QualityAction::None
                        || decision.profile_id != before.profile_id
                        || decision.bitrate_kbps != before.bitrate_kbps
                        || decision.fps != before.fps
                    {
                        changed = true;
                        if matches!(
                            decision.action,
                            QualityAction::LowerProfile | QualityAction::RaiseProfile
                        ) {
                            peer.desired_bitrate_kbps =
                                quality::profile_by_id(decision.profile_id).default_bitrate_kbps;
                        }
                        broadcast = true;
                    }
                }
            }
            if let Some(latency_ms) = latency_update {
                webrtc
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .set_latency_ms(latency_ms);
            }
            if let Some(network) = network_for_diag {
                self.diagnostics
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .update_network(network);
            }
            if changed {
                self.refresh_peer_key(&client_id);
            }
            if broadcast {
                let (current, target_size) = match self.active.get(&client_id) {
                    Some(peer) => (peer.quality.current(), peer.quality.target_size()),
                    None => (
                        QualityDecision {
                            profile_id: 0,
                            bitrate_kbps: 0,
                            fps: 0,
                            action: QualityAction::None,
                        },
                        (0, 0),
                    ),
                };
                let last = self
                    .active
                    .get(&client_id)
                    .and_then(|peer| peer.last_quality_broadcast);
                let signature = Some((
                    current.profile_id,
                    current.bitrate_kbps,
                    current.fps,
                    target_size.0,
                    target_size.1,
                ));
                if signature != last {
                    self.broadcast_quality(&client_id);
                }
            }
        }
        self.rebalance_host_budget(now_us, false);
    }

    /// Пересчитать лимиты исходящего канала Host между клиентами.
    /// `force` игнорирует 500-мс троттлинг (например, после смены профиля).
    fn rebalance_host_budget(&mut self, now_us: u64, force: bool) {
        let Some(max_upload) = self.config.max_upload_kbps.filter(|value| *value > 0) else {
            return;
        };
        if !force && now_us.saturating_sub(self.last_budget_us) < 500_000 {
            return;
        }
        self.last_budget_us = now_us;
        let mut requested = Vec::new();
        let mut ids = Vec::new();
        for (id, peer) in &self.active {
            ids.push(id.clone());
            // Учитываем и текущий адаптивный битрейт, иначе суммарный
            // исходящий поток мог бы превысить бюджет Host.
            requested.push(peer.desired_bitrate_kbps.max(peer.quality.bitrate_kbps()));
        }
        if requested.is_empty() {
            return;
        }
        let caps = quality::allocate_host_budget(&requested, max_upload);
        let mut changed_ids = Vec::new();
        for (id, cap) in ids.iter().zip(caps) {
            let Some(peer) = self.active.get_mut(id) else {
                continue;
            };
            let before = peer.quality.bitrate_kbps();
            peer.quality.set_budget_limit(cap);
            if peer.quality.bitrate_kbps() != before {
                changed_ids.push(id.clone());
            }
        }
        for id in changed_ids {
            self.refresh_peer_key(&id);
            self.broadcast_quality(&id);
        }
    }
}

fn has_active_stream(peers: &HashMap<String, HostVideoPeer>) -> bool {
    peers
        .values()
        .any(|peer| peer.active && peer.leased_key.is_some())
}

/// Сгруппировать кодируемые потоки по фактически активным клиентам.
/// Разрешение/поток без активного клиента кодировщик не занимает и не
/// кодирует: экономия сессий аппаратного кодировщика.
fn active_stream_groups(entries: &[(&str, bool, Option<StreamKey>)]) -> HashMap<StreamKey, Vec<String>> {
    let mut groups: HashMap<StreamKey, Vec<String>> = HashMap::new();
    for &(client_id, active, leased_key) in entries {
        if !active {
            continue;
        }
        let Some(key) = leased_key else {
            continue;
        };
        groups.entry(key).or_default().push(client_id.to_string());
    }
    groups
}

fn report_video_error(
    feedback: &Sender<HostVideoFeedback>,
    client_id: Option<String>,
    message: String,
) {
    let _ = feedback.send(HostVideoFeedback::Error { client_id, message });
}

fn report_throttled_video_error(
    feedback: &Sender<HostVideoFeedback>,
    last_error_feedback_us: &mut u64,
    client_id: Option<String>,
    message: String,
) {
    let now = now_us();
    if now.saturating_sub(*last_error_feedback_us) >= 1_000_000 {
        *last_error_feedback_us = now;
        report_video_error(feedback, client_id, message);
    }
}

/// Пейсинг видеопотоков Host: дедлайн следующего кадра и поколение
/// захваченного кадра, уже закодированное для каждого потока.
#[derive(Default)]
struct HostStreamPacing {
    next_encode_us: HashMap<StreamKey, u64>,
    last_encoded_generation: HashMap<StreamKey, u64>,
}

impl HostStreamPacing {
    fn forget(&mut self, key: &StreamKey) {
        self.next_encode_us.remove(key);
        self.last_encoded_generation.remove(key);
    }

    /// Отметить попытку кодирования кадра для потока. Дедлайн двигается даже
    /// при ошибке, иначе таймерный цикл будет повторять неудачную попытку
    /// каждую 1 мс вместо следующего интервала потока.
    fn mark_attempt(&mut self, key: StreamKey, next_deadline_us: u64, frame_generation: u64) {
        self.next_encode_us.insert(key, next_deadline_us);
        self.last_encoded_generation.insert(key, frame_generation);
    }
}

fn release_peer_lease(
    peer: &mut HostVideoPeer,
    pool: &mut EncoderPool,
    pacing: &mut HostStreamPacing,
) {
    if let Some(key) = peer.leased_key.take() {
        pool.release(key);
        pacing.forget(&key);
    }
}

fn ensure_peer_lease(
    client_id: &str,
    peer: &mut HostVideoPeer,
    pool: &mut EncoderPool,
    pacing: &mut HostStreamPacing,
    feedback: &Sender<HostVideoFeedback>,
) {
    if !peer.active {
        return;
    }
    let target = peer.requested_key;
    if peer.leased_key == Some(target) {
        return;
    }
    let previous = peer.leased_key;
    let leased = match previous {
        Some(old_key) => pool.rekey(old_key, target),
        None => pool.acquire(target),
    };
    match leased {
        Ok(actual_key) => {
            if let Some(old_key) = previous {
                if old_key != actual_key {
                    pacing.forget(&old_key);
                }
            }
            peer.leased_key = Some(actual_key);
            peer.keyframe_pending = true;
            pool.request_keyframe(actual_key);
        }
        Err(message) => report_video_error(feedback, Some(client_id.to_string()), message),
    }
}

fn handle_video_command(
    command: HostVideoCommand,
    peers: &mut HashMap<String, HostVideoPeer>,
    pool: &mut EncoderPool,
    pacing: &mut HostStreamPacing,
    feedback: &Sender<HostVideoFeedback>,
) {
    match command {
        HostVideoCommand::AddPeer {
            client_id,
            key,
            webrtc,
            video_ssrc,
        } => {
            peers.insert(
                client_id,
                HostVideoPeer {
                    requested_key: key,
                    leased_key: None,
                    packetizer: H264RtpPacketizer::new(video_ssrc),
                    webrtc,
                    active: false,
                    first_rtp_logged: false,
                    keyframe_pending: false,
                },
            );
        }
        HostVideoCommand::UpdatePeer { client_id, key } => {
            let Some(peer) = peers.get_mut(&client_id) else {
                return;
            };
            if peer.requested_key == key {
                return;
            }
            peer.requested_key = key;
            ensure_peer_lease(&client_id, peer, pool, pacing, feedback);
        }
        HostVideoCommand::SetPeerActive { client_id, active } => {
            let Some(peer) = peers.get_mut(&client_id) else {
                return;
            };
            peer.active = active;
            if active {
                ensure_peer_lease(&client_id, peer, pool, pacing, feedback);
            } else {
                release_peer_lease(peer, pool, pacing);
            }
        }
        HostVideoCommand::RemovePeer { client_id } => {
            let Some(mut peer) = peers.remove(&client_id) else {
                return;
            };
            peer.active = false;
            release_peer_lease(&mut peer, pool, pacing);
        }
        HostVideoCommand::RequestKeyframe { client_id } => {
            let Some(peer) = peers.get_mut(&client_id) else {
                return;
            };
            if peer.active {
                if let Some(key) = peer.leased_key {
                    peer.keyframe_pending = true;
                    pool.request_keyframe(key);
                }
            }
        }
    }
}

fn drain_video_commands(
    commands: &Receiver<HostVideoCommand>,
    peers: &mut HashMap<String, HostVideoPeer>,
    pool: &mut EncoderPool,
    pacing: &mut HostStreamPacing,
    feedback: &Sender<HostVideoFeedback>,
) {
    loop {
        match commands.try_recv() {
            Ok(command) => {
                handle_video_command(command, peers, pool, pacing, feedback);
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
        }
    }
}

fn deliver_encoded_frame(
    peers: &mut HashMap<String, HostVideoPeer>,
    diagnostics: &Arc<Mutex<DiagnosticsCollector>>,
    client_ids: &[String],
    key: StreamKey,
    encoded: &EncodedFrame,
    rtp_timestamp: u32,
) -> bool {
    let mut dropped_stream = false;
    for client_id in client_ids {
        let Some(peer) = peers.get_mut(client_id) else {
            continue;
        };
        if !peer.active || peer.leased_key != Some(key) {
            continue;
        }
        let webrtc = peer.webrtc.clone();
        let guard = webrtc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // При заторе appsrc пропускаем целый кадр (не его середину):
        // очередь ограничена, задержка не растёт. Ключевому кадру
        // разрешён больший порог, т.к. его размер существенно выше.
        let level = guard.rtp_level_bytes(MEDIA_VIDEO);
        let level_limit = if encoded.keyframe { 512 * 1024 } else { 32 * 1024 };
        if level > level_limit {
            diagnostics
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .record_drop();
            peer.keyframe_pending = true;
            dropped_stream = true;
            continue;
        }
        let packets = peer.packetizer.packetize(&encoded.data, rtp_timestamp);
        let started = now_us();
        let mut push_failed = false;
        for packet in packets.iter() {
            if guard.push_rtp(MEDIA_VIDEO, packet).is_err() {
                push_failed = true;
                break;
            }
        }
        drop(guard);
        if !peer.first_rtp_logged && !push_failed && !packets.is_empty() {
            peer.first_rtp_logged = true;
            diagnostics::stream_log(
                "host",
                &format!(
                    "first video RTP to {client_id}: {} packets, {} bytes (keyframe={})",
                    packets.len(),
                    encoded.data.len(),
                    encoded.keyframe
                ),
            );
        }
        if push_failed {
            peer.keyframe_pending = true;
            dropped_stream = true;
        }
        let elapsed = now_us().saturating_sub(started);
        diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record(Stage::Transport, elapsed);
    }
    dropped_stream
}

/// Сформировать `queueFrames` для телеметрии Host: одиночное переполнение
/// очереди удерживаем несколько 500-мс замеров, чтобы серия из 3 замеров
/// гарантированно дошла до контроллера качества.
fn overload_queue_report(queue_frames: u32, new_overflow: bool, hold: &mut u32) -> u32 {
    if new_overflow {
        *hold = 4;
    } else {
        *hold = hold.saturating_sub(1);
    }
    if *hold > 0 {
        queue_frames.max(VIDEO_QUEUE_MAX_FRAMES as u32)
    } else {
        queue_frames
    }
}

/// Следующий дедлайн кодирования кадра потока с заданным FPS.
/// Держим именно расписание (`deadline += interval`), а не интервал от
/// фактического старта прошлого кадра: при захвате ~50 FPS (кадры через
/// 20 мс) порог «прошло >= 28 мс» давал 25 FPS (кадры через 40 мс), а
/// расписание чередует 20/40 мс и в среднем даёт ровно 30 FPS. Если
/// просрочили больше чем на интервал (загрузка/пауза), не копим долг и не
/// выдаём пачку кадров — начинаем отсчёт от текущего момента.
fn next_encode_deadline(previous_deadline_us: u64, now_us: u64, fps: u32) -> Option<u64> {
    let interval_us = (1_000_000u64 / u64::from(fps.max(1))).max(1);
    if previous_deadline_us == 0 {
        return Some(now_us.saturating_add(interval_us));
    }
    if now_us < previous_deadline_us {
        return None;
    }
    let scheduled = if now_us.saturating_sub(previous_deadline_us) > interval_us {
        now_us
    } else {
        previous_deadline_us
    };
    Some(scheduled.saturating_add(interval_us))
}

#[allow(clippy::too_many_arguments)]
fn process_host_frame(
    peers: &mut HashMap<String, HostVideoPeer>,
    pool: &mut EncoderPool,
    diagnostics: &Arc<Mutex<DiagnosticsCollector>>,
    feedback: &Sender<HostVideoFeedback>,
    pacing: &mut HostStreamPacing,
    last_error_feedback_us: &mut u64,
    frame_generation: u64,
    frame: &CapturedFrame,
) -> (usize, usize) {
    let source: Option<(capture::PixelFormat, usize, &[u8])> = match &frame.buffer {
        FrameBuffer::Cpu {
            format,
            stride,
            data,
        } => Some((*format, *stride, data.as_slice())),
        FrameBuffer::Dmabuf(_) => None,
    };
    let groups = {
        let entries: Vec<(&str, bool, Option<StreamKey>)> = peers
            .iter()
            .map(|(client_id, peer)| (client_id.as_str(), peer.active, peer.leased_key))
            .collect();
        active_stream_groups(&entries)
    };
    if groups.is_empty() {
        return (0, 0);
    }
    let mut encoded_groups: usize = 0;
    let mut replay_groups: usize = 0;
    let now = now_us();
    // Время отправки/презентации кадра, а не время захвата: иначе при
    // равномерном 30 FPS из ~50 FPS захвата RTP-метки шли бы с шагом
    // 20/40 мс и картинка дёргалась при формально верных 30 FPS.
    let emit_timestamp_us = now;
    let rtp_timestamp = ((emit_timestamp_us as u128 * 90_000 / 1_000_000) & 0xffff_ffff) as u32;
    let capture_delay_us = now.saturating_sub(frame.timestamp_us);
    for (key, client_ids) in groups {
        let pending_keyframe = client_ids
            .iter()
            .any(|id| peers.get(id).is_some_and(|peer| peer.keyframe_pending));
        let was_encoded_generation =
            pacing.last_encoded_generation.get(&key).copied() == Some(frame_generation);
        // Пейсинг по монотонным часам, а не по timestamp кадра: иначе
        // повторная отправка IDR из статичного кадра не проходит проверку.
        // Тот же захваченный кадр не кодируем повторно, кроме явного запроса
        // свежего IDR (клиент потерял опорный кадр / перегрузка).
        let Some(next_deadline) =
            host_stream_frame_due(pacing, &key, frame_generation, pending_keyframe, now)
        else {
            continue;
        };
        // Никогда не апскейлим: если запрошенное разрешение выше реального
        // кадра (игра запущена в низком разрешении), кадр не кодируется, пока
        // HostRuntime не пересчитает ключ по фактическому native-размеру.
        if key.width > frame.width || key.height > frame.height {
            pacing.mark_attempt(key, next_deadline, frame_generation);
            continue;
        }
        let Some((format, stride, data)) = source else {
            pacing.mark_attempt(key, next_deadline, frame_generation);
            diagnostics
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .record_drop();
            continue;
        };
        let nv12 = match capture::bgra_to_nv12_scaled(
            data,
            frame.width,
            frame.height,
            stride,
            format,
            key.width,
            key.height,
        ) {
            Ok(nv12) => nv12,
            Err(message) => {
                pacing.mark_attempt(key, next_deadline, frame_generation);
                diagnostics
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .record_drop();
                report_throttled_video_error(
                    feedback,
                    last_error_feedback_us,
                    client_ids.first().cloned(),
                    message,
                );
                continue;
            }
        };
        static HOST_FIRST_CAPTURE: std::sync::Once = std::sync::Once::new();
        HOST_FIRST_CAPTURE.call_once(|| {
            let stats = nv12_plane_stats(
                &nv12,
                key.width,
                key.height,
                key.width as usize,
                (key.width as usize) * (key.height as usize),
            );
            diagnostics::stream_log(
                "host",
                &format!(
                    "first capture NV12 stats: {stats} (w={}, h={}, src={}x{} stride={stride} format={format:?})",
                    key.width, key.height, frame.width, frame.height
                ),
            );
        });
        let encoded = match pool.encode(key, &nv12, emit_timestamp_us) {
            Ok(encoded) => encoded,
            Err(message) => {
                pacing.mark_attempt(key, next_deadline, frame_generation);
                diagnostics
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .record_drop();
                report_throttled_video_error(
                    feedback,
                    last_error_feedback_us,
                    client_ids.first().cloned(),
                    message,
                );
                continue;
            }
        };
        if encoded.keyframe {
            static HOST_FIRST_KEYFRAME: std::sync::Once = std::sync::Once::new();
            HOST_FIRST_KEYFRAME.call_once(|| match diagnostics::dump_binary(
                "host_first_keyframe.h264",
                &encoded.data,
            ) {
                Ok(path) => diagnostics::stream_log(
                    "host",
                    &format!(
                        "dumped first keyframe ({} bytes) to {}",
                        encoded.data.len(),
                        path.display()
                    ),
                ),
                Err(error) => diagnostics::stream_error("host", &error),
            });
        }
        encoded_groups += 1;
        if pending_keyframe && was_encoded_generation && encoded.keyframe {
            replay_groups += 1;
        }
        pacing.mark_attempt(key, next_deadline, frame_generation);
        if encoded.keyframe {
            for client_id in &client_ids {
                if let Some(peer) = peers.get_mut(client_id) {
                    peer.keyframe_pending = false;
                }
            }
        }
        {
            let mut collector = diagnostics
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            collector.record(Stage::Capture, capture_delay_us);
            collector.record(Stage::Encode, encoded.encode_us);
        }
        if deliver_encoded_frame(peers, diagnostics, &client_ids, key, &encoded, rtp_timestamp) {
            // Целый кадр выброшен до packetizer: следующему кадру нужен
            // IDR, иначе декодер клиента потеряет опорный кадр.
            pool.request_keyframe(key);
        }
    }
    (encoded_groups, replay_groups)
}

fn has_pending_keyframe(peers: &HashMap<String, HostVideoPeer>) -> bool {
    peers
        .values()
        .any(|peer| peer.active && peer.leased_key.is_some() && peer.keyframe_pending)
}

/// Решение о кодировании кадра для конкретного потока: возвращает дедлайн
/// следующего кадра, если пора кодировать, и None, если дедлайн ещё не наступил
/// или это поколение захвата уже закодировано и IDR не запрошен.
fn host_stream_frame_due(
    pacing: &HostStreamPacing,
    key: &StreamKey,
    frame_generation: u64,
    pending_keyframe: bool,
    now: u64,
) -> Option<u64> {
    let previous_deadline = pacing.next_encode_us.get(key).copied().unwrap_or(0);
    let next_deadline = next_encode_deadline(previous_deadline, now, key.fps)?;
    if !pending_keyframe
        && pacing.last_encoded_generation.get(key).copied() == Some(frame_generation)
    {
        return None;
    }
    Some(next_deadline)
}

/// Есть ли поток, которому пора кодировать кадр: дедлайн наступил, и либо
/// пришло новое поколение захвата, либо клиент запросил свежий IDR.
fn host_encode_needed(
    peers: &HashMap<String, HostVideoPeer>,
    pacing: &HostStreamPacing,
    frame_generation: u64,
    now: u64,
) -> bool {
    for peer in peers.values() {
        if !peer.active {
            continue;
        }
        let Some(key) = peer.leased_key else {
            continue;
        };
        let deadline = pacing.next_encode_us.get(&key).copied().unwrap_or(0);
        if deadline != 0 && now < deadline {
            continue;
        }
        let fresh =
            pacing.last_encoded_generation.get(&key).copied() != Some(frame_generation);
        if fresh || peer.keyframe_pending {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn host_video_loop(
    commands: Receiver<HostVideoCommand>,
    latest: Arc<LatestSignal<CapturedFrame>>,
    mut pool: EncoderPool,
    diagnostics: Arc<Mutex<DiagnosticsCollector>>,
    feedback: Sender<HostVideoFeedback>,
    stop: Arc<AtomicBool>,
) {
    let mut peers: HashMap<String, HostVideoPeer> = HashMap::new();
    let mut last_generation = latest.current_generation();
    let mut pacing = HostStreamPacing::default();
    let mut last_error_feedback_us = 0u64;
    let mut last_frame: Option<(u64, CapturedFrame)> = None;
    let mut captured_frames = 0u64;
    let mut encoded_groups = 0u64;
    let mut replay_frames = 0u64;
    let mut last_flow_log_us = now_us();
    while !stop.load(Ordering::Acquire) {
        drain_video_commands(
            &commands,
            &mut peers,
            &mut pool,
            &mut pacing,
            &feedback,
        );
        if !has_active_stream(&peers) {
            // Нет активных клиентов — не забираем кадры и ничего не кодируем.
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        let now = now_us();
        if now.saturating_sub(last_flow_log_us) >= 2_000_000 {
            last_flow_log_us = now;
            diagnostics::stream_log(
                "host",
                &format!(
                    "video flow: captured={captured_frames}, encoded_groups={encoded_groups}, replay_frames={replay_frames}, pending_keyframe={}",
                    has_pending_keyframe(&peers)
                ),
            );
        }
        let got_new = if let Some((generation, frame)) =
            latest.take_newer(last_generation)
        {
            last_generation = generation;
            captured_frames += 1;
            last_frame = Some((generation, frame));
            true
        } else {
            false
        };
        // Кодируем по дедлайну, даже если новый захваченный кадр ещё не
        // пришёл: так 30 FPS на ~50 FPS захвате получается равномерным
        // (33.3 мс), а не рваным 20/40 мс. Цикл просыпается каждую 1 мс,
        // поэтому дедлайн выдерживается с точностью ~1 мс.
        if let Some((generation, frame)) = last_frame.as_ref() {
            if host_encode_needed(&peers, &pacing, *generation, now_us()) {
                let (groups, replays) = process_host_frame(
                    &mut peers,
                    &mut pool,
                    &diagnostics,
                    &feedback,
                    &mut pacing,
                    &mut last_error_feedback_us,
                    *generation,
                    frame,
                );
                encoded_groups += groups as u64;
                replay_frames += replays as u64;
            }
        }
        if !got_new {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    for (_, mut peer) in peers.drain() {
        peer.active = false;
        release_peer_lease(&mut peer, &mut pool, &mut pacing);
    }
}

/* ───────────────────────── Client: очередь кадров/звука и потоки ───────────────────────── */

/// Сколько кадров можно накопить в очереди декодера, прежде чем признать,
/// что клиент не успевает за потоком. Запас покрывает разовый провал на
/// первой инициализации шейдеров/VA-API (десятки мс), чтобы не сбрасывать
/// цепочку опорных кадров из-за одного медленного кадра.
const VIDEO_QUEUE_MAX_FRAMES: usize = 8;

struct VideoQueueState {
    frames: VecDeque<DepacketizedVideo>,
    dropped: u64,
    overflows: u64,
    need_keyframe: bool,
    waiting_keyframe: bool,
    /// Троттлинг лога переполнения очереди.
    last_overflow_log_us: u64,
}

struct VideoQueue {
    state: Mutex<VideoQueueState>,
    cond: Condvar,
}

impl VideoQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(VideoQueueState {
                frames: VecDeque::new(),
                dropped: 0,
                overflows: 0,
                need_keyframe: true,
                waiting_keyframe: true,
                last_overflow_log_us: 0,
            }),
            cond: Condvar::new(),
        }
    }

    fn push(&self, frame: DepacketizedVideo) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if frame.keyframe {
            // IDR самодостаточен: всё, что накопилось до него, декодировать
            // уже незачем; декодер сбросит состояние на этом кадре. Ждать
            // ключевой кадр больше не нужно и запрашивать его тоже: иначе
            // клиент шлёт RequestKeyframe на каждый полученный IDR и Host
            // бесконечно перекодирует поток в ключевые кадры, съедая битрейт.
            let dropped = state.frames.len() as u64;
            state.dropped = state.dropped.saturating_add(dropped);
            state.frames.clear();
            state.waiting_keyframe = false;
            state.need_keyframe = false;
            state.frames.push_back(frame);
            self.cond.notify_one();
            return;
        }
        if state.waiting_keyframe {
            // P-кадр без опорного: декодировать его нельзя, в очередь не кладём.
            state.dropped = state.dropped.saturating_add(1);
            return;
        }
        if state.frames.len() >= VIDEO_QUEUE_MAX_FRAMES {
            // Декодер устойчиво медленнее потока: сбрасываем очередь и
            // запрашиваем ключевой кадр. Входящий P-кадр тоже отбрасываем —
            // после потери опорной цепочки он невалиден.
            let dropped_frames = state.frames.len() as u64;
            state.dropped = state.dropped.saturating_add(dropped_frames + 1);
            state.overflows = state.overflows.saturating_add(1);
            state.frames.clear();
            state.waiting_keyframe = true;
            state.need_keyframe = true;
            let now = now_us();
            if now.saturating_sub(state.last_overflow_log_us) >= 1_000_000 {
                state.last_overflow_log_us = now;
                diagnostics::stream_log(
                    "client",
                    &format!(
                        "video queue overflow: dropped {dropped_frames} buffered frames, waiting for keyframe (decoder is slower than the stream)"
                    ),
                );
            }
            return;
        }
        state.frames.push_back(frame);
        self.cond.notify_one();
    }

    fn pop_timeout(&self, timeout: Duration) -> Option<DepacketizedVideo> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.frames.is_empty() {
            let (next, _) = self
                .cond
                .wait_timeout(state, timeout)
                .unwrap_or_else(|error| error.into_inner());
            state = next;
        }
        state.frames.pop_front()
    }

    fn take_need_keyframe(&self) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let value = state.need_keyframe;
        state.need_keyframe = false;
        value
    }

    fn mark_need_keyframe(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.need_keyframe = true;
    }

    fn set_waiting_keyframe(&self, value: bool) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.waiting_keyframe = value;
        if value {
            state.need_keyframe = true;
        }
    }

    fn waiting_keyframe(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .waiting_keyframe
    }

    fn is_waiting_keyframe(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .waiting_keyframe
    }

    fn pending_len(&self) -> u32 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .frames
            .len() as u32
    }

    fn overflow_count(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .overflows
    }

    fn dropped_count(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .dropped
    }
}

struct AudioQueue {
    queue: Mutex<VecDeque<Vec<u8>>>,
    cond: Condvar,
    max_len: usize,
}

impl AudioQueue {
    fn new(max_len: usize) -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            cond: Condvar::new(),
            max_len: max_len.max(2),
        }
    }

    fn push(&self, packet: Vec<u8>) {
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while queue.len() >= self.max_len {
            queue.pop_front();
        }
        queue.push_back(packet);
        self.cond.notify_one();
    }

    fn pop_timeout(&self, timeout: Duration) -> Option<Vec<u8>> {
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if queue.is_empty() {
            let (next, _) = self
                .cond
                .wait_timeout(queue, timeout)
                .unwrap_or_else(|error| error.into_inner());
            queue = next;
        }
        queue.pop_front()
    }

    fn clear(&self) {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

struct VideoShared {
    displayed: AtomicU64,
    decoded_width: AtomicU32,
    decoded_height: AtomicU32,
    output_width: AtomicU32,
    output_height: AtomicU32,
    upscaled: AtomicBool,
}

impl VideoShared {
    fn new() -> Self {
        Self {
            displayed: AtomicU64::new(0),
            decoded_width: AtomicU32::new(0),
            decoded_height: AtomicU32::new(0),
            output_width: AtomicU32::new(0),
            output_height: AtomicU32::new(0),
            upscaled: AtomicBool::new(false),
        }
    }
}

pub type VideoSink = Box<dyn FnMut(FsrFrame) -> bool + Send>;

enum ClientCommand {
    SetFsr(FsrSettings),
    SetQuality {
        profile: Option<u8>,
        bitrate_kbps: Option<u32>,
        fps: Option<u32>,
    },
    SetGamepad(Option<String>),
    SetScreenSize { width: u32, height: u32 },
    SetDiagnostics { extended: bool },
}

pub struct ClientSession {
    status: Arc<Mutex<ClientStatus>>,
    commands: Sender<ClientCommand>,
    stop: Arc<AtomicBool>,
    fsr_settings: Arc<Mutex<FsrSettings>>,
    gamepad_id: Arc<Mutex<Option<String>>>,
    screen_size: Arc<Mutex<(u32, u32)>>,
    handles: Mutex<Vec<JoinHandle<()>>>,
}

impl ClientSession {
    pub fn start(config: ClientConfig, sink: VideoSink) -> Result<Self, String> {
        webrtc::webrtc_available()?;
        let decoder = VideoDecoder::open()?;
        let decoder_label = format!(
            "{} ({})",
            decoder.backend().label(),
            decoder.capabilities().vendor
        );
        if config.audio && !audio::opus_available() {
            return Err("Opus (libopus.so.0) unavailable: install libopus package".to_string());
        }
        let client_id = config
            .client_id
            .clone()
            .filter(|id| (8..=64).contains(&id.len()))
            .unwrap_or(signaling::generate_id(8)?);
        let name = config
            .name
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "Player".to_string());
        let version = config
            .version
            .clone()
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        let profile_raw = config
            .profile
            .clone()
            .unwrap_or_else(|| "1080p60".to_string());
        let profile_id = quality::parse_profile_id(&profile_raw)
            .ok_or_else(|| format!("unknown quality profile: {profile_raw}"))?;
        let profile_name = profile_label_lower(profile_id);
        let port = if config.port == 0 { default_port() } else { config.port };
        let signaling = SignalingClient::connect(
            &config.host,
            port,
            &config.invite_code,
            &client_id,
            &name,
            &version,
            CodecSupport {
                h264: true,
                hevc: false,
                av1: false,
            },
            &profile_name,
        )?;
        let fsr_settings = Arc::new(Mutex::new(config.fsr.normalized()));
        let gamepad_id = Arc::new(Mutex::new(config.gamepad_id.clone()));
        let screen_size = Arc::new(Mutex::new((
            config.screen_width.unwrap_or(1920).clamp(64, 8192) & !1,
            config.screen_height.unwrap_or(1080).clamp(64, 8192) & !1,
        )));
        let video_queue = Arc::new(VideoQueue::new());
        let audio_queue = Arc::new(AudioQueue::new(4));
        let input_mailbox: Arc<Mutex<Option<[u8; 40]>>> = Arc::new(Mutex::new(None));
        let gamepad_info: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        let session_hash = Arc::new(AtomicU32::new(0));
        let video_shared = Arc::new(VideoShared::new());
        let diagnostics = Arc::new(Mutex::new(DiagnosticsCollector::new(false)));
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(ClientStatus {
            running: true,
            state: "connecting".to_string(),
            client_id: client_id.clone(),
            name: name.clone(),
            host: config.host.clone(),
            port,
            profile: profile_name.clone(),
            profile_id,
            profile_requested: profile_name.clone(),
            decoder: decoder_label,
            decoder_available: true,
            fsr_enabled: config.fsr.enabled,
            fsr_sharpness: config.fsr.sharpness,
            fsr_target: fsr_target_text(&config.fsr),
            audio_ok: config.audio && audio::opus_available(),
            gamepad_id: config.gamepad_id.clone(),
            diagnostics_extended: false,
            ..ClientStatus::default()
        }));
        let (commands_tx, commands_rx) = mpsc::channel();
        let mut handles = Vec::new();

        // Видеопоток: декодер + FSR + вывод в нативный GPUI-рендерер.
        let video_stop = stop.clone();
        let video_queue_thread = video_queue.clone();
        let video_fsr = fsr_settings.clone();
        let video_screen = screen_size.clone();
        let video_shared_thread = video_shared.clone();
        let video_diag = diagnostics.clone();
        let video_status = status.clone();
        let video_handle = std::thread::Builder::new()
            .name("pw-stream-decode".to_string())
            .spawn(move || {
                client_video_loop(
                    decoder,
                    video_queue_thread,
                    video_fsr,
                    video_screen,
                    video_shared_thread,
                    video_diag,
                    video_status,
                    sink,
                    video_stop,
                );
            })
            .map_err(|error| {
                abort_client_threads(&stop, &mut handles);
                format!("decoder stream: {error}")
            })?;
        handles.push(video_handle);

        // Аудиопоток: Opus → вывод PCM.
        let audio_stop = stop.clone();
        let audio_queue_thread = audio_queue.clone();
        let audio_status = status.clone();
        let audio_enabled = config.audio && audio::opus_available();
        let audio_handle = std::thread::Builder::new()
            .name("pw-stream-audio-out".to_string())
            .spawn(move || {
                client_audio_loop(audio_queue_thread, audio_enabled, audio_status, audio_stop);
            })
            .map_err(|error| {
                abort_client_threads(&stop, &mut handles);
                format!("client audio stream: {error}")
            })?;
        handles.push(audio_handle);

        // Поток ввода: evdev-опрос 250 Гц, независимый от декодирования.
        let input_stop = stop.clone();
        let input_profiles_dir = config.gamepad_profiles_dir.clone();
        let input_gamepad_id = gamepad_id.clone();
        let input_gamepad_info = gamepad_info.clone();
        let input_mailbox_thread = input_mailbox.clone();
        let input_session_hash = session_hash.clone();
        let client_id_hash = gamepad_transport::id_hash(&client_id);
        let input_diag = diagnostics.clone();
        let input_handle = std::thread::Builder::new()
            .name("pw-stream-input".to_string())
            .spawn(move || {
                client_input_loop(
                    client_id_hash,
                    input_session_hash,
                    input_profiles_dir,
                    input_gamepad_id,
                    input_gamepad_info,
                    input_mailbox_thread,
                    input_diag,
                    input_stop,
                );
            })
            .map_err(|error| {
                abort_client_threads(&stop, &mut handles);
                format!("input stream: {error}")
            })?;
        handles.push(input_handle);

        // Сетевой поток: сигнализация, WebRTC, депакетизация, телеметрия.
        let net_stop = stop.clone();
        let net_status = status.clone();
        let net_diag = diagnostics.clone();
        let net_input_mailbox = input_mailbox.clone();
        let net_gamepad_info = gamepad_info.clone();
        let net_gamepad_id = gamepad_id.clone();
        let net_fsr = fsr_settings.clone();
        let net_screen = screen_size.clone();
        let net_video_queue = video_queue.clone();
        let net_audio_queue = audio_queue.clone();
        let net_video_shared = video_shared.clone();
        let net_session_hash = session_hash.clone();
        let network_handle = std::thread::Builder::new()
            .name("pw-stream-client".to_string())
            .spawn(move || {
                let mut runtime = ClientNetwork::new(
                    profile_id,
                    profile_name,
                    signaling,
                    net_status,
                    net_diag,
                    net_input_mailbox,
                    net_gamepad_info,
                    net_gamepad_id,
                    net_fsr,
                    net_screen,
                    net_video_queue,
                    net_audio_queue,
                    net_video_shared,
                    net_session_hash,
                    commands_rx,
                    net_stop,
                );
                runtime.run();
            })
            .map_err(|error| {
                abort_client_threads(&stop, &mut handles);
                format!("client session stream: {error}")
            })?;
        handles.push(network_handle);

        Ok(Self {
            status,
            commands: commands_tx,
            stop,
            fsr_settings,
            gamepad_id,
            screen_size,
            handles: Mutex::new(handles),
        })
    }

    pub fn status(&self) -> ClientStatus {
        self.status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn set_fsr(&self, settings: FsrSettings) -> Result<(), String> {
        let normalized = settings.normalized();
        {
            let mut current = self
                .fsr_settings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *current = normalized;
        }
        self.commands
            .send(ClientCommand::SetFsr(normalized))
            .map_err(|_| "client session already finished".to_string())
    }

    pub fn set_quality(
        &self,
        profile: Option<&str>,
        bitrate_kbps: Option<u32>,
        fps: Option<u32>,
    ) -> Result<(), String> {
        let profile_id = match profile {
            Some(name) => Some(
                quality::parse_profile_id(name)
                    .ok_or_else(|| format!("unknown quality profile: {name}"))?,
            ),
            None => None,
        };
        let bitrate = bitrate_kbps.map(|value| value.clamp(300, 25_000));
        let fps = fps.map(|value| value.clamp(30, 60));
        self.commands
            .send(ClientCommand::SetQuality {
                profile: profile_id,
                bitrate_kbps: bitrate,
                fps,
            })
            .map_err(|_| "client session already finished".to_string())
    }

    pub fn set_gamepad(&self, device_id: Option<String>) -> Result<(), String> {
        {
            let mut current = self
                .gamepad_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *current = device_id.clone();
        }
        self.commands
            .send(ClientCommand::SetGamepad(device_id))
            .map_err(|_| "client session already finished".to_string())
    }

    pub fn set_screen_size(&self, width: u32, height: u32) -> Result<(), String> {
        let width = width.clamp(64, 8192) & !1;
        let height = height.clamp(64, 8192) & !1;
        {
            let mut current = self
                .screen_size
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *current = (width, height);
        }
        self.commands
            .send(ClientCommand::SetScreenSize { width, height })
            .map_err(|_| "client session already finished".to_string())
    }

    pub fn set_diagnostics_extended(&self, extended: bool) -> Result<(), String> {
        self.commands
            .send(ClientCommand::SetDiagnostics { extended })
            .map_err(|_| "client session already finished".to_string())
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let handles = {
            let mut guard = self
                .handles
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *guard)
        };
        // Сетевой поток добавлен последним: сначала даём ему завершиться,
        // затем остальные потоки увидят stop и выйдут.
        for handle in handles.into_iter().rev() {
            let _ = handle.join();
        }
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        status.running = false;
        if status.state != "rejected" && status.state != "kicked" && status.state != "error" {
            status.state = "stopped".to_string();
        }
    }
}

fn abort_client_threads(stop: &Arc<AtomicBool>, handles: &mut Vec<JoinHandle<()>>) {
    stop.store(true, Ordering::Release);
    for handle in handles.drain(..) {
        let _ = handle.join();
    }
}

impl Drop for ClientSession {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Краткая статистика яркости/цветности NV12 (декодированного кадра или
/// кадра захвата) — чтобы по логу отличить серый кадр из захвата/декодера
/// от порчи после конвертации в BGRA.
fn nv12_plane_stats(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    chroma_offset: usize,
) -> String {
    let width = width as usize;
    let height = height as usize;
    let uv_start = chroma_offset;
    let uv_rows = height.div_ceil(2);
    let y_end = stride.saturating_mul(height);
    let uv_end = uv_start.saturating_add(stride.saturating_mul(uv_rows));
    let need = y_end.max(uv_end);
    if width == 0 || height == 0 || stride < width || data.len() < need {
        return format!(
            "nv12 invalid (w={width} h={height} stride={stride} chroma_offset={uv_start} len={} need={need})",
            data.len()
        );
    }
    let step_x = (width / 32).max(1);
    let step_y = (height / 18).max(1);
    let mut min_y = 255u32;
    let mut max_y = 0u32;
    let mut sum_y = 0u64;
    let mut count_y = 0u64;
    let mut cells = [[0u64; 4]; 4];
    let mut cell_counts = [[0u64; 4]; 4];
    for y in (0..height).step_by(step_y) {
        let row = y * stride;
        let cy = (y * 4 / height).min(3);
        for x in (0..width).step_by(step_x) {
            let value = u32::from(data[row + x]);
            min_y = min_y.min(value);
            max_y = max_y.max(value);
            sum_y += u64::from(value);
            count_y += 1;
            let cx = (x * 4 / width).min(3);
            cells[cy][cx] += u64::from(value);
            cell_counts[cy][cx] += 1;
        }
    }
    let uv_w = (width / 2).max(1);
    let uv_step_x = (uv_w / 16).max(1);
    let uv_step_y = (uv_rows / 9).max(1);
    let mut sum_u = 0u64;
    let mut sum_v = 0u64;
    let mut count_uv = 0u64;
    for y in (0..uv_rows).step_by(uv_step_y) {
        let row = uv_start + y * stride;
        for x in (0..uv_w).step_by(uv_step_x) {
            let offset = row + x * 2;
            if offset + 1 < data.len() {
                sum_u += u64::from(data[offset]);
                sum_v += u64::from(data[offset + 1]);
                count_uv += 1;
            }
        }
    }
    let mut grid = String::with_capacity(64);
    for (cy, row) in cells.iter().enumerate() {
        for (cx, value) in row.iter().enumerate() {
            let mean = *value as f64 / cell_counts[cy][cx].max(1) as f64;
            grid.push_str(&format!("{mean:.0} "));
        }
        grid.push('|');
    }
    format!(
        "Y[min={min_y} max={max_y} mean={:.1}] U[mean={:.1}] V[mean={:.1}] grid4x4={}",
        sum_y as f64 / count_y.max(1) as f64,
        sum_u as f64 / count_uv.max(1) as f64,
        sum_v as f64 / count_uv.max(1) as f64,
        grid
    )
}

fn nv12_sample_stats(frame: &crate::streaming::decoder::DecodedFrame) -> String {
    nv12_plane_stats(
        &frame.data,
        frame.width,
        frame.height,
        frame.stride as usize,
        frame.chroma_offset as usize,
    )
}

/// Краткая статистика готового BGRA-кадра (в порядке байт B,G,R,A).
fn bgra_sample_stats(data: &[u8], width: u32, height: u32) -> String {
    let w = width as usize;
    let h = height as usize;
    let expected = w.saturating_mul(h).saturating_mul(4);
    if w == 0 || h == 0 || data.len() < expected {
        return format!("bgra invalid (w={w} h={h} len={} expected={expected})", data.len());
    }
    let step_x = (w / 32).max(1);
    let step_y = (h / 18).max(1);
    let mut sums = [0u64; 4];
    let mut count = 0u64;
    let mut cells = [[0u64; 4]; 4];
    let mut cell_counts = [[0u64; 4]; 4];
    for y in (0..h).step_by(step_y) {
        let cy = (y * 4 / h).min(3);
        for x in (0..w).step_by(step_x) {
            let offset = (y * w + x) * 4;
            let b = u64::from(data[offset]);
            let g = u64::from(data[offset + 1]);
            let r = u64::from(data[offset + 2]);
            let a = u64::from(data[offset + 3]);
            sums[0] += b;
            sums[1] += g;
            sums[2] += r;
            sums[3] += a;
            count += 1;
            let cx = (x * 4 / w).min(3);
            cells[cy][cx] += (b + g + r) / 3;
            cell_counts[cy][cx] += 1;
        }
    }
    let mut grid = String::with_capacity(64);
    for (cy, row) in cells.iter().enumerate() {
        for (cx, value) in row.iter().enumerate() {
            let mean = *value as f64 / cell_counts[cy][cx].max(1) as f64;
            grid.push_str(&format!("{mean:.0} "));
        }
        grid.push('|');
    }
    let n = count.max(1) as f64;
    format!(
        "BGRA[b={:.1} g={:.1} r={:.1} a={:.1}] grid4x4={}",
        sums[0] as f64 / n,
        sums[1] as f64 / n,
        sums[2] as f64 / n,
        sums[3] as f64 / n,
        grid
    )
}

#[allow(clippy::too_many_arguments)]
fn client_video_loop(
    mut decoder: VideoDecoder,
    queue: Arc<VideoQueue>,
    fsr_settings: Arc<Mutex<FsrSettings>>,
    screen_size: Arc<Mutex<(u32, u32)>>,
    shared: Arc<VideoShared>,
    diagnostics: Arc<Mutex<DiagnosticsCollector>>,
    status: Arc<Mutex<ClientStatus>>,
    mut sink: VideoSink,
    stop: Arc<AtomicBool>,
) {
    let mut processor = FsrProcessor::new().ok();
    if let Some(proc) = processor.as_ref() {
        let mut guard = status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.fsr_device = Some(proc.device_name().to_string());
    }
    let mut waiting_keyframe = true;
    let mut fsr_failures = 0u32;
    let mut first_frame_logged = false;
    let mut first_skip_logged = false;
    let mut first_decoded_logged = false;
    let mut first_presented_logged = false;
    let mut first_no_output_logged = false;
    let mut unpresented_logged_us = 0u64;
    let mut last_skip_log_us = 0u64;
    let mut last_summary_us = now_us();
    let mut last_decode_us: u64;
    let mut last_fsr_us: u64;
    let mut last_render_us: u64;
    let mut decoded_frames = 0u64;
    let mut presented_frames = 0u64;
    let mut skipped_frames = 0u64;
    let mut first_nv12_logged = false;
    let mut first_bgra_logged = false;
    let mut last_frame_us = now_us();
    let mut last_nv12_stats = String::new();
    let mut last_bgra_stats = String::new();
    while !stop.load(Ordering::Acquire) {
        let Some(video) = queue.pop_timeout(Duration::from_millis(50)) else {
            let now = now_us();
            if now.saturating_sub(last_summary_us) >= 2_000_000
                && (decoded_frames > 0 || skipped_frames > 0)
            {
                last_summary_us = now;
                diagnostics::stream_log(
                    "client",
                    &format!(
                        "video idle: no frames for {} ms; decoded={}, presented={}, skipped={}, queue={}, displayed_total={}, last {}; last {}",
                        now.saturating_sub(last_frame_us) / 1000,
                        decoded_frames,
                        presented_frames,
                        skipped_frames,
                        queue.pending_len(),
                        shared.displayed.load(Ordering::Relaxed),
                        if last_nv12_stats.is_empty() { "n/a" } else { last_nv12_stats.as_str() },
                        if last_bgra_stats.is_empty() { "n/a" } else { last_bgra_stats.as_str() }
                    ),
                );
            }
            continue;
        };
        last_frame_us = now_us();
        if !first_frame_logged {
            first_frame_logged = true;
            diagnostics::stream_log(
                "client",
                &format!(
                    "first video frame assembled ({} bytes, keyframe={})",
                    video.annexb.len(),
                    video.keyframe
                ),
            );
        }
        if video.keyframe {
            static CLIENT_FIRST_FRAME_DUMP: std::sync::Once = std::sync::Once::new();
            CLIENT_FIRST_FRAME_DUMP.call_once(|| match diagnostics::dump_binary(
                "client_first_frame.h264",
                &video.annexb,
            ) {
                Ok(path) => diagnostics::stream_log(
                    "client",
                    &format!(
                        "dumped first received frame ({} bytes) to {}",
                        video.annexb.len(),
                        path.display()
                    ),
                ),
                Err(error) => diagnostics::stream_error("client", &error),
            });
        }
        // Переполнение очереди выставляет waiting_keyframe в самой очереди;
        // локальный флаг декодера должен учитывать его, иначе P-кадр попадёт
        // в декодер без опорного кадра.
        if waiting_keyframe || queue.is_waiting_keyframe() {
            if !video.keyframe {
                skipped_frames += 1;
                let now = now_us();
                if !first_skip_logged || now.saturating_sub(last_skip_log_us) >= 2_000_000 {
                    first_skip_logged = true;
                    last_skip_log_us = now;
                    diagnostics::stream_log(
                        "client",
                        &format!(
                            "waiting for keyframe: skipping P-frame ({} bytes; skipped={}, local_wait={}, queue_wait={})",
                            video.annexb.len(),
                            skipped_frames,
                            waiting_keyframe,
                            queue.is_waiting_keyframe()
                        ),
                    );
                }
                queue.mark_need_keyframe();
                queue.set_waiting_keyframe(true);
                waiting_keyframe = true;
                continue;
            }
            waiting_keyframe = false;
            queue.set_waiting_keyframe(false);
            decoder.reset_stream_state();
        }
        let decode_started = now_us();
        let decoded = match decoder.decode(&video.annexb, now_us()) {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                if !first_no_output_logged {
                    first_no_output_logged = true;
                    diagnostics::stream_log(
                        "client",
                        &format!(
                            "decoder produced no frame from {} bytes (keyframe={})",
                            video.annexb.len(),
                            video.keyframe
                        ),
                    );
                }
                diagnostics
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .record_drop();
                continue;
            }
            Err(error) => {
                diagnostics::stream_error("decoder", &error);
                waiting_keyframe = true;
                decoder.reset_stream_state();
                queue.mark_need_keyframe();
                queue.set_waiting_keyframe(true);
                diagnostics
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .record_drop();
                continue;
            }
        };
        let decode_us = now_us().saturating_sub(decode_started);
        last_decode_us = decode_us;
        decoded_frames += 1;
        let stats_due = now_us().saturating_sub(last_summary_us) >= 2_000_000;
        if !first_nv12_logged || stats_due {
            last_nv12_stats = nv12_sample_stats(&decoded);
        }
        if !first_nv12_logged {
            first_nv12_logged = true;
            let download_info = decoder
                .download_info()
                .unwrap_or_else(|| "n/a".to_string());
            diagnostics::stream_log(
                "client",
                &format!(
                    "first decoded NV12 stats: {} (keyframe={}, stride={}, chroma_offset={}, va={})",
                    last_nv12_stats,
                    video.keyframe,
                    decoded.stride,
                    decoded.chroma_offset,
                    download_info
                ),
            );
        }
        if !first_decoded_logged {
            first_decoded_logged = true;
            diagnostics::stream_log(
                "client",
                &format!(
                    "first frame decoded {}x{} in {:.1} ms (keyframe={})",
                    decoded.width,
                    decoded.height,
                    decode_us as f64 / 1000.0,
                    video.keyframe
                ),
            );
        }
        diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record(Stage::Decode, decode_us);
        shared
            .decoded_width
            .store(decoded.width, Ordering::Relaxed);
        shared
            .decoded_height
            .store(decoded.height, Ordering::Relaxed);

        let settings = *fsr_settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (screen_w, screen_h) = *screen_size
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let fsr_started = now_us();
        let frame_result: Result<FsrFrame, String> = if let Some(proc) = processor.as_mut() {
            let result = if settings.enabled {
                let (target_w, target_h) =
                    settings.resolve_target(decoded.width, decoded.height, screen_w, screen_h);
                proc.process(&decoded, target_w, target_h, settings.sharpness)
            } else {
                proc.process_convert(&decoded)
            };
            match result {
                Ok(frame) => {
                    fsr_failures = 0;
                    Ok(frame)
                }
                Err(error) => {
                    fsr_failures = fsr_failures.saturating_add(1);
                    diagnostics::stream_error("fsr", &error);
                    if fsr_failures >= 3 {
                        processor = None;
                        diagnostics::stream_error(
                            "fsr",
                            "Vulkan FSR unavailable, switching to CPU fallback",
                        );
                    }
                    Err(error)
                }
            }
        } else {
            Err("fsr processor unavailable".to_string())
        };
        let frame = match frame_result {
            Ok(frame) => frame,
            Err(_) => cpu_fsr_frame(&decoded, settings, screen_w, screen_h),
        };
        let fsr_us = now_us().saturating_sub(fsr_started);
        last_fsr_us = fsr_us;
        if !first_bgra_logged || stats_due {
            last_bgra_stats = bgra_sample_stats(&frame.data, frame.width, frame.height);
        }
        if !first_bgra_logged {
            first_bgra_logged = true;
            diagnostics::stream_log(
                "client",
                &format!(
                    "first converted BGRA stats: {} (w={}, h={}, len={})",
                    last_bgra_stats,
                    frame.width,
                    frame.height,
                    frame.data.len()
                ),
            );
        }
        diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record(Stage::Fsr, fsr_us);
        shared
            .output_width
            .store(frame.width, Ordering::Relaxed);
        shared
            .output_height
            .store(frame.height, Ordering::Relaxed);
        shared
            .upscaled
            .store(frame.upscaled, Ordering::Relaxed);
        let render_started = now_us();
        let presented = sink(frame);
        let render_us = now_us().saturating_sub(render_started);
        last_render_us = render_us;
        if presented {
            presented_frames += 1;
            shared.displayed.fetch_add(1, Ordering::Relaxed);
            diagnostics
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .record(Stage::Render, render_us);
            if !first_presented_logged {
                first_presented_logged = true;
                diagnostics::stream_log(
                    "client",
                    &format!(
                        "first frame presented to UI in {:.1} ms",
                        render_us as f64 / 1000.0
                    ),
                );
            }
        } else {
            let now = now_us();
            if unpresented_logged_us == 0 || now.saturating_sub(unpresented_logged_us) >= 2_000_000 {
                unpresented_logged_us = now;
                diagnostics::stream_log(
                    "client",
                    &format!(
                        "frame decoded but not attached to UI ({}x{}, sink returned false)",
                        decoded.width, decoded.height
                    ),
                );
            }
        }
        let now = now_us();
        if stats_due || now.saturating_sub(last_summary_us) >= 2_000_000 {
            last_summary_us = now;
            diagnostics::stream_log(
                "client",
                &format!(
                    "video stats: decoded={}, presented={}, skipped={}, queue={}, decode={:.1} ms, fsr={:.1} ms, render={:.1} ms, displayed_total={}; {}; {}",
                    decoded_frames,
                    presented_frames,
                    skipped_frames,
                    queue.pending_len(),
                    last_decode_us as f64 / 1000.0,
                    last_fsr_us as f64 / 1000.0,
                    last_render_us as f64 / 1000.0,
                    shared.displayed.load(Ordering::Relaxed),
                    last_nv12_stats,
                    last_bgra_stats
                ),
            );
        }
    }
}

fn cpu_fsr_frame(
    decoded: &crate::streaming::decoder::DecodedFrame,
    settings: FsrSettings,
    screen_w: u32,
    screen_h: u32,
) -> FsrFrame {
    let started = now_us();
    if settings.enabled {
        let (target_w, target_h) =
            settings.resolve_target(decoded.width, decoded.height, screen_w, screen_h);
        let data = fsr::nv12_to_bgra_cpu_scaled(decoded, target_w, target_h);
        FsrFrame {
            data,
            width: target_w,
            height: target_h,
            fsr_us: now_us().saturating_sub(started),
            upscaled: target_w != decoded.width || target_h != decoded.height,
        }
    } else {
        let data = fsr::nv12_to_bgra_cpu(decoded);
        FsrFrame {
            data,
            width: decoded.width,
            height: decoded.height,
            fsr_us: now_us().saturating_sub(started),
            upscaled: false,
        }
    }
}

fn client_audio_loop(
    queue: Arc<AudioQueue>,
    enabled: bool,
    status: Arc<Mutex<ClientStatus>>,
    stop: Arc<AtomicBool>,
) {
    let mut decoder = if enabled {
        match OpusDecoder::new() {
            Ok(decoder) => Some(decoder),
            Err(error) => {
                let mut guard = status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.audio_ok = false;
                guard.audio_error = Some(error.clone());
                diagnostics::stream_error("audio", &error);
                None
            }
        }
    } else {
        None
    };
    let mut output = if decoder.is_some() {
        Some(ClientAudioOutput::start())
    } else {
        None
    };
    let mut error_log_us = 0u64;
    while !stop.load(Ordering::Acquire) {
        let Some(packet) = queue.pop_timeout(Duration::from_millis(50)) else {
            continue;
        };
        let Some(decoder) = decoder.as_mut() else {
            continue;
        };
        match decoder.decode_20ms(&packet) {
            Ok(pcm) => {
                let samples = audio::float_to_i16(&pcm);
                if let Some(output) = output.as_ref() {
                    output.push(samples);
                }
            }
            Err(error) => {
                let now = now_us();
                if now.saturating_sub(error_log_us) >= 1_000_000 {
                    error_log_us = now;
                    diagnostics::stream_error("audio", &error);
                }
            }
        }
    }
    queue.clear();
    if let Some(mut output) = output.take() {
        output.stop();
    }
}

fn client_input_loop(
    client_hash: u32,
    session_hash: Arc<AtomicU32>,
    profiles_dir: Option<String>,
    gamepad_id: Arc<Mutex<Option<String>>>,
    gamepad_info: Arc<Mutex<Option<(String, String)>>>,
    mailbox: Arc<Mutex<Option<[u8; 40]>>>,
    diagnostics: Arc<Mutex<DiagnosticsCollector>>,
    stop: Arc<AtomicBool>,
) {
    let interval = Duration::from_millis(1000 / u64::from(INPUT_RATE_HZ));
    let mut next = Instant::now();
    let mut sequence = 0u32;
    let mut had_state = false;
    let mut next_gamepad_connect_ms = 0u64;
    while !stop.load(Ordering::Acquire) {
        let started = now_us();
        // Окно могло потерять фокус и штатный UI-модуль закрыл evdev-дескрипторы;
        // для удалённой игры контроллер должен продолжать работать.
        if !crate::gamepad::is_active() {
            let now = now_ms();
            if let (Some(dir), true) = (
                profiles_dir.as_deref(),
                now >= next_gamepad_connect_ms,
            ) {
                let _ = crate::gamepad::connect(dir);
                next_gamepad_connect_ms = now.saturating_add(1000);
            }
        }
        let selected = gamepad_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let state = gamepad_transport::capture_local_state(selected.as_deref());
        let mut encoded = None;
        match state {
            Some(state) => {
                sequence = sequence.wrapping_add(1);
                let packet = GamepadPacket::from_state(
                    client_hash,
                    session_hash.load(Ordering::Acquire),
                    sequence,
                    now_ms(),
                    &state,
                );
                encoded = Some(packet.encode());
                *gamepad_info
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some((state.device_id.clone(), state.name.clone()));
                had_state = true;
            }
            None => {
                if had_state {
                    sequence = sequence.wrapping_add(1);
                    let packet = GamepadPacket::neutral(
                        client_hash,
                        session_hash.load(Ordering::Acquire),
                        sequence,
                        now_ms(),
                    );
                    encoded = Some(packet.encode());
                    *gamepad_info
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                    had_state = false;
                } else {
                    *gamepad_info
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                }
            }
        }
        if let Some(bytes) = encoded {
            *mailbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(bytes);
        }
        let elapsed = now_us().saturating_sub(started);
        diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record(Stage::Input, elapsed);
        next += interval;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = Instant::now();
        }
    }
}

struct ClientNetwork {
    session_hash: Arc<AtomicU32>,
    profile_name: String,
    signaling: SignalingClient,
    webrtc: Option<WebRtcSession>,
    ice_servers: Vec<IceServer>,
    buffered_candidates: Vec<(i32, String)>,
    ice: IceCounters,
    depacketizer: H264RtpDepacketizer,
    status: Arc<Mutex<ClientStatus>>,
    diagnostics: Arc<Mutex<DiagnosticsCollector>>,
    input_mailbox: Arc<Mutex<Option<[u8; 40]>>>,
    gamepad_info: Arc<Mutex<Option<(String, String)>>>,
    gamepad_id: Arc<Mutex<Option<String>>>,
    fsr_settings: Arc<Mutex<FsrSettings>>,
    screen_size: Arc<Mutex<(u32, u32)>>,
    video_queue: Arc<VideoQueue>,
    audio_queue: Arc<AudioQueue>,
    video_shared: Arc<VideoShared>,
    commands_rx: Receiver<ClientCommand>,
    stop: Arc<AtomicBool>,
    desired_profile: Option<u8>,
    desired_bitrate_kbps: Option<u32>,
    desired_fps: Option<u32>,
    actual_profile_id: u8,
    actual_bitrate_kbps: u32,
    actual_fps: u32,
    actual_width: u32,
    actual_height: u32,
    slot: Option<u8>,
    ping_ms: f32,
    loss_percent: f32,
    jitter_ms: f32,
    last_stats_us: u64,
    last_stats_bytes: u64,
    last_lost_packets: u64,
    last_displayed: u64,
    last_dropped: u64,
    last_overflows: u64,
    /// Сколько 500-мс замеров ещё сообщать Host перегрузку после
    /// переполнения очереди (переполнения идут с интервалом ~1-2 с, а
    /// контроллеру нужна серия из 3 замеров подряд).
    overload_hold: u32,
    measured_bitrate_kbps: u32,
    measured_fps: f32,
    control_open: bool,
    input_open: bool,
    connected: bool,
    welcomed: bool,
    offer_applied: bool,
    ping_seq: u64,
    next_ping_us: u64,
    next_signal_ping_us: u64,
    last_keyframe_request_us: u64,
    last_error: Option<String>,
    last_status_publish_us: u64,
    last_audio_error_log_us: u64,
    last_video_error_log_us: u64,
    first_video_rtp_logged: bool,
    extended: bool,
    cleaned_up: bool,
    last_latency_ms: u32,
}

#[allow(clippy::too_many_arguments)]
impl ClientNetwork {
    fn new(
        profile_id: u8,
        profile_name: String,
        signaling: SignalingClient,
        status: Arc<Mutex<ClientStatus>>,
        diagnostics: Arc<Mutex<DiagnosticsCollector>>,
        input_mailbox: Arc<Mutex<Option<[u8; 40]>>>,
        gamepad_info: Arc<Mutex<Option<(String, String)>>>,
        gamepad_id: Arc<Mutex<Option<String>>>,
        fsr_settings: Arc<Mutex<FsrSettings>>,
        screen_size: Arc<Mutex<(u32, u32)>>,
        video_queue: Arc<VideoQueue>,
        audio_queue: Arc<AudioQueue>,
        video_shared: Arc<VideoShared>,
        session_hash: Arc<AtomicU32>,
        commands_rx: Receiver<ClientCommand>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            session_hash,
            profile_name,
            signaling,
            webrtc: None,
            ice_servers: Vec::new(),
            buffered_candidates: Vec::new(),
            ice: IceCounters::default(),
            depacketizer: H264RtpDepacketizer::new(),
            status,
            diagnostics,
            input_mailbox,
            gamepad_info,
            gamepad_id,
            fsr_settings,
            screen_size,
            video_queue,
            audio_queue,
            video_shared,
            commands_rx,
            stop,
            desired_profile: Some(profile_id),
            desired_bitrate_kbps: None,
            desired_fps: None,
            actual_profile_id: profile_id,
            actual_bitrate_kbps: 0,
            actual_fps: 0,
            actual_width: 0,
            actual_height: 0,
            slot: None,
            ping_ms: 0.0,
            loss_percent: 0.0,
            jitter_ms: 0.0,
            last_stats_us: 0,
            last_stats_bytes: 0,
            last_lost_packets: 0,
            last_displayed: 0,
            last_dropped: 0,
            last_overflows: 0,
            overload_hold: 0,
            measured_bitrate_kbps: 0,
            measured_fps: 0.0,
            control_open: false,
            input_open: false,
            connected: false,
            welcomed: false,
            offer_applied: false,
            ping_seq: 0,
            next_ping_us: 0,
            next_signal_ping_us: 0,
            last_keyframe_request_us: 0,
            last_error: None,
            last_status_publish_us: 0,
            last_audio_error_log_us: 0,
            last_video_error_log_us: 0,
            first_video_rtp_logged: false,
            extended: false,
            cleaned_up: false,
            last_latency_ms: webrtc::DEFAULT_LATENCY_MS,
        }
    }

    fn run(&mut self) {
        while !self.stop.load(Ordering::Acquire) {
            self.handle_commands();
            if self.handle_signaling() {
                break;
            }
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            if self.handle_transport() {
                break;
            }
            self.send_input();
            self.send_console_keepalive();
            self.send_keyframe_request();
            self.update_stats();
            let now = now_us();
            if now.saturating_sub(self.last_status_publish_us) >= 200_000 {
                self.publish_status();
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let was_running = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .running;
        if was_running {
            self.finish("stopped", None);
        } else {
            self.cleanup_network();
        }
    }

    fn finish(&mut self, state: &str, error: Option<String>) {
        self.stop.store(true, Ordering::Release);
        if error.is_some() {
            self.last_error = error.clone();
        }
        {
            let mut status = self
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            status.running = false;
            status.state = state.to_string();
            if let Some(error) = error {
                status.error = Some(error);
            }
        }
        self.cleanup_network();
        self.publish_status();
    }

    fn cleanup_network(&mut self) {
        if self.cleaned_up {
            return;
        }
        self.cleaned_up = true;
        let close = self.welcomed;
        if close {
            let _ = self.signaling.send(ClientSignalCommand::Close);
            std::thread::sleep(Duration::from_millis(20));
        }
        self.signaling.stop();
        if let Some(webrtc) = self.webrtc.take() {
            drop(webrtc);
        }
    }

    fn handle_commands(&mut self) {
        loop {
            let command = match self.commands_rx.try_recv() {
                Ok(command) => command,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            };
            match command {
                ClientCommand::SetFsr(settings) => {
                    let mut guard = self
                        .fsr_settings
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *guard = settings.normalized();
                }
                ClientCommand::SetQuality {
                    profile,
                    bitrate_kbps,
                    fps,
                } => {
                    if let Some(profile_id) = profile {
                        self.desired_profile = Some(profile_id);
                    }
                    if let Some(bitrate) = bitrate_kbps {
                        self.desired_bitrate_kbps = Some(bitrate);
                    } else if profile.is_some() {
                        self.desired_bitrate_kbps = None;
                    }
                    if let Some(fps) = fps {
                        self.desired_fps = Some(fps);
                    } else if profile.is_some() {
                        self.desired_fps = None;
                    }
                    let _ = self.send_desired_quality();
                    self.publish_status();
                }
                ClientCommand::SetGamepad(device_id) => {
                    let mut guard = self
                        .gamepad_id
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *guard = device_id;
                }
                ClientCommand::SetScreenSize { width, height } => {
                    let mut guard = self
                        .screen_size
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *guard = (width, height);
                }
                ClientCommand::SetDiagnostics { extended } => {
                    self.extended = extended;
                    self.diagnostics
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .set_extended(extended);
                }
            }
        }
    }

    fn handle_signaling(&mut self) -> bool {
        loop {
            let event = match self.signaling.events().try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.finish("error", Some("signaling connection broken".to_string()));
                    return true;
                }
            };
            match event {
                ClientSignalEvent::Welcome {
                    session_id,
                    slot,
                    ice_servers,
                } => {
                    self.welcomed = true;
                    self.session_hash.store(
                        gamepad_transport::id_hash(&session_id),
                        Ordering::Release,
                    );
                    self.ice_servers = ice_servers.clone();
                    if !ice_servers.is_empty() {
                        self.last_latency_ms = webrtc::DEFAULT_WAN_LATENCY_MS;
                    }
                    self.slot = slot;
                    {
                        let mut status = self
                            .status
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        status.session_id = session_id;
                        status.slot = slot;
                        status.state = "accepted".to_string();
                    }
                    if self.webrtc.is_none() {
                        match WebRtcSession::create(&WebRtcConfig::client_with_ice(&ice_servers)) {
                            Ok(session) => {
                                self.webrtc = Some(session);
                                self.apply_buffered_candidates();
                            }
                            Err(error) => {
                                self.finish("error", Some(error));
                                return true;
                            }
                        }
                    }
                    self.publish_status();
                }
                ClientSignalEvent::Rejected { reason } => {
                    self.finish("rejected", Some(reason));
                    return true;
                }
                ClientSignalEvent::Kick { reason } => {
                    self.finish("kicked", Some(reason));
                    return true;
                }
                ClientSignalEvent::Offer { sdp } => {
                    if self.webrtc.is_none() {
                        let config = WebRtcConfig::client_with_ice(&self.ice_servers);
                        match WebRtcSession::create(&config) {
                            Ok(session) => {
                                self.webrtc = Some(session);
                                self.apply_buffered_candidates();
                            }
                            Err(error) => {
                                self.finish("error", Some(error));
                                return true;
                            }
                        }
                    }
                    if let Some(webrtc) = self.webrtc.as_ref() {
                        if let Err(error) = webrtc.set_remote_sdp(&sdp, true) {
                            self.finish("error", Some(error));
                            return true;
                        }
                        self.offer_applied = true;
                        self.apply_buffered_candidates();
                        let mut status = self
                            .status
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        status.state = "negotiating".to_string();
                    }
                }
                ClientSignalEvent::Candidate {
                    mline_index,
                    candidate,
                } => {
                    let mline = mline_index.min(i32::MAX as u32) as i32;
                    let kind = self.ice.note_remote(&candidate);
                    diagnostics::stream_log(
                        "webrtc",
                        &format!(
                            "client: remote candidate {kind} (mline {mline}): {}",
                            candidate.trim()
                        ),
                    );
                    if self.offer_applied {
                        if let Some(webrtc) = self.webrtc.as_ref() {
                            let _ = webrtc.add_ice(mline, &candidate);
                        }
                    } else if self.buffered_candidates.len() < 64 {
                        self.buffered_candidates.push((mline, candidate));
                    }
                }
                ClientSignalEvent::Pong { seq: _, sent_at_ms } => {
                    if self.ping_ms <= 0.0 && self.ping_seq > 0 {
                        let rtt = now_ms().saturating_sub(sent_at_ms) as f32;
                        self.ping_ms = rtt.clamp(0.0, 2000.0);
                    }
                }
                ClientSignalEvent::Disconnected { reason } => {
                    self.finish("disconnected", Some(reason));
                    return true;
                }
            }
        }
        false
    }

    fn apply_buffered_candidates(&mut self) {
        if !self.offer_applied {
            return;
        }
        let candidates = std::mem::take(&mut self.buffered_candidates);
        if let Some(webrtc) = self.webrtc.as_ref() {
            for (mline, candidate) in candidates {
                let _ = webrtc.add_ice(mline, &candidate);
            }
        }
    }

    fn handle_transport(&mut self) -> bool {
        loop {
            let event = match self.webrtc.as_ref() {
                Some(webrtc) => match webrtc.poll_event(0) {
                    Ok(Some(event)) => event,
                    Ok(None) => break,
                    Err(error) => {
                        diagnostics::stream_error("webrtc", &error);
                        break;
                    }
                },
                None => break,
            };
            match event {
                TransportEvent::SdpAnswer(sdp) => {
                    let _ = self.signaling.send(ClientSignalCommand::Answer { sdp });
                    let mut status = self
                        .status
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    status.state = "negotiating".to_string();
                }
                TransportEvent::IceCandidate { mline, candidate } => {
                    let kind = self.ice.note_local(&candidate);
                    diagnostics::stream_log(
                        "webrtc",
                        &format!(
                            "client: local candidate {kind} (mline {mline}): {}",
                            candidate.trim()
                        ),
                    );
                    self.ice.note_nat_remap("client", "host", &candidate);
                    let _ = self.signaling.send(ClientSignalCommand::Candidate {
                        mline_index: mline.max(0) as u32,
                        candidate,
                    });
                }
                TransportEvent::ConnectionState(state) => {
                    let peer_state = PeerState::from_i32(state);
                    let metrics = match self.webrtc.as_ref() {
                        Some(webrtc) => webrtc.metrics(),
                        None => webrtc::WebRtcMetrics::default(),
                    };
                    let detail = format!(
                        "ice {}, gathering {}; {}",
                        webrtc::ice_connection_label(metrics.ice_state),
                        webrtc::ice_gathering_label(metrics.ice_gathering),
                        self.ice.summary()
                    );
                    diagnostics::stream_log(
                        "webrtc",
                        &format!("client: connection {peer_state:?} ({detail})"),
                    );
                    self.connected = peer_state == PeerState::Connected;
                    {
                        let mut status = self
                            .status
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if peer_state != PeerState::New {
                            status.state = match peer_state {
                                PeerState::Connected => "connected",
                                PeerState::Connecting => "connecting",
                                PeerState::Disconnected => "disconnected",
                                PeerState::Failed => "failed",
                                PeerState::Closed => "closed",
                                PeerState::New => "connecting",
                            }
                            .to_string();
                        }
                    }
                    if matches!(peer_state, PeerState::Failed | PeerState::Closed) {
                        let message = if peer_state == PeerState::Failed {
                            format!(
                                "WebRTC ICE failed: no connection to host ({detail}); {}",
                                self.ice.failure_hint()
                            )
                        } else {
                            format!("WebRTC connection closed ({detail})")
                        };
                        diagnostics::stream_error("webrtc", &message);
                        self.finish("error", Some(message));
                        return true;
                    }
                    if peer_state == PeerState::Connected {
                        let _ = self.send_desired_quality();
                        let _ = self.send_control(&ClientControl::RequestKeyframe);
                        self.last_keyframe_request_us = now_us();
                    }
                }
                TransportEvent::ChannelOpen(channel) => {
                    match channel {
                        CHANNEL_CONTROL => {
                            self.control_open = true;
                            let _ = self.send_desired_quality();
                            let _ = self.send_control(&ClientControl::RequestKeyframe);
                            self.last_keyframe_request_us = now_us();
                        }
                        CHANNEL_INPUT => self.input_open = true,
                        _ => {}
                    }
                    self.publish_status();
                }
                TransportEvent::ChannelClose(channel) => {
                    match channel {
                        CHANNEL_CONTROL => self.control_open = false,
                        CHANNEL_INPUT => self.input_open = false,
                        _ => {}
                    }
                    self.publish_status();
                }
                TransportEvent::ChannelMessage { channel, data } => {
                    if channel == CHANNEL_CONTROL {
                        self.handle_host_control(&data);
                    }
                }
                TransportEvent::MediaRtp { media, data, .. } => {
                    if media == MEDIA_VIDEO {
                        let started = now_us();
                        if !self.first_video_rtp_logged {
                            self.first_video_rtp_logged = true;
                            diagnostics::stream_log(
                                "client",
                                &format!("first video RTP packet ({} bytes)", data.len()),
                            );
                        }
                        match self.depacketizer.push(&data, started) {
                            Ok(Some(video)) => self.video_queue.push(video),
                            Ok(None) => {}
                            Err(error) => {
                                // Ошибка разбора RTP раньше терялась молча:
                                // клиент ждал кадры, не зная, что они отбрасываются.
                                let now = now_us();
                                if now.saturating_sub(self.last_video_error_log_us) >= 1_000_000 {
                                    self.last_video_error_log_us = now;
                                    diagnostics::stream_error(
                                        "client",
                                        &format!("video RTP: {error}"),
                                    );
                                }
                            }
                        }
                        let elapsed = now_us().saturating_sub(started);
                        self.diagnostics
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .record(Stage::Transport, elapsed);
                    } else if media == MEDIA_AUDIO {
                        match rtp::depacketize_opus(&data) {
                            Ok(audio_packet) => {
                                self.audio_queue.push(audio_packet.payload.to_vec());
                            }
                            Err(error) => {
                                let now = now_us();
                                if now.saturating_sub(self.last_audio_error_log_us) >= 1_000_000 {
                                    self.last_audio_error_log_us = now;
                                    diagnostics::stream_error("audio", &error);
                                }
                            }
                        }
                    }
                }
                TransportEvent::Error(message) => {
                    self.last_error = Some(message.clone());
                    diagnostics::stream_error("webrtc", &message);
                }
                _ => {}
            }
        }
        false
    }

    fn handle_host_control(&mut self, data: &[u8]) {
        let Ok(text) = std::str::from_utf8(data) else {
            return;
        };
        let Ok(message) = serde_json::from_str::<HostControl>(text) else {
            return;
        };
        match message {
            HostControl::QualityState {
                profile,
                profile_id,
                bitrate_kbps,
                fps,
                width,
                height,
            } => {
                self.actual_profile_id = profile_id;
                self.actual_bitrate_kbps = bitrate_kbps;
                self.actual_fps = fps;
                self.actual_width = width;
                self.actual_height = height;
                let mut status = self
                    .status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                status.profile = profile;
                status.profile_id = profile_id;
                if width > 0 && height > 0 {
                    status.width = width;
                    status.height = height;
                }
            }
            HostControl::Slot { slot } => {
                self.slot = Some(slot);
                let mut status = self
                    .status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                status.slot = Some(slot);
            }
            HostControl::Pong { seq: _, sent_at_ms } => {
                let rtt = now_ms().saturating_sub(sent_at_ms) as f32;
                self.ping_ms = rtt.clamp(0.0, 2000.0);
            }
        }
    }

    fn send_desired_quality(&mut self) -> bool {
        let profile = self
            .desired_profile
            .map(profile_label_lower)
            .unwrap_or_else(|| self.profile_name.clone());
        let message = ClientControl::SetQuality {
            profile: Some(profile),
            bitrate_kbps: self.desired_bitrate_kbps,
            fps: self.desired_fps,
        };
        self.send_control(&message)
    }

    fn send_control(&self, message: &ClientControl) -> bool {
        let Some(webrtc) = self.webrtc.as_ref() else {
            return false;
        };
        if !self.control_open {
            return false;
        }
        let Ok(bytes) = serde_json::to_vec(message) else {
            return false;
        };
        webrtc.send_channel(CHANNEL_CONTROL, &bytes).is_ok()
    }

    fn send_input(&mut self) {
        if !self.input_open {
            return;
        }
        let packet = self
            .input_mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(packet) = packet else {
            return;
        };
        if let Some(webrtc) = self.webrtc.as_ref() {
            let _ = webrtc.send_channel(CHANNEL_INPUT, &packet);
        }
    }

    fn send_console_keepalive(&mut self) {
        if !self.welcomed {
            return;
        }
        let now_us = now_us();
        if self.next_signal_ping_us == 0 {
            self.next_signal_ping_us = now_us + 5_000_000;
        }
        if now_us >= self.next_signal_ping_us {
            self.next_signal_ping_us = now_us + 5_000_000;
            self.ping_seq = self.ping_seq.wrapping_add(1);
            let _ = self.signaling.send(ClientSignalCommand::Ping {
                seq: self.ping_seq,
                sent_at_ms: now_ms(),
            });
        }
        if self.control_open {
            if self.next_ping_us == 0 {
                self.next_ping_us = now_us + 1_000_000;
            }
            if now_us >= self.next_ping_us {
                self.next_ping_us = now_us + 1_000_000;
                let _ = self.send_control(&ClientControl::Ping {
                    seq: self.ping_seq,
                    sent_at_ms: now_ms(),
                });
            }
        }
    }

    fn send_keyframe_request(&mut self) {
        let now_us = now_us();
        if !self.control_open
            || now_us.saturating_sub(self.last_keyframe_request_us) < 250_000
        {
            return;
        }
        let needed = self.video_queue.take_need_keyframe() || self.video_queue.waiting_keyframe();
        if needed && self.send_control(&ClientControl::RequestKeyframe) {
            self.last_keyframe_request_us = now_us;
        }
    }

    fn update_stats(&mut self) {
        let now_us = now_us();
        if self.last_stats_us == 0 {
            self.last_stats_us = now_us;
            self.last_stats_bytes = self.depacketizer.stats().bytes;
            self.last_displayed = self.video_shared.displayed.load(Ordering::Relaxed);
            return;
        }
        if now_us.saturating_sub(self.last_stats_us) < 500_000 {
            return;
        }
        let elapsed_us = now_us.saturating_sub(self.last_stats_us).max(1);
        if let Some(webrtc) = self.webrtc.as_ref() {
            webrtc.request_stats();
        }
        let receive_stats = self.depacketizer.stats().clone();
        let bytes_delta = receive_stats.bytes.saturating_sub(self.last_stats_bytes);
        let displayed = self.video_shared.displayed.load(Ordering::Relaxed);
        let frames_delta = displayed.saturating_sub(self.last_displayed);
        let bitrate_kbps =
            (bytes_delta as f64 * 8.0 / (elapsed_us as f64 / 1_000_000.0) / 1000.0).round() as u32;
        let fps = frames_delta as f32 * 1_000_000.0 / elapsed_us as f32;
        let total_packets = receive_stats.packets.saturating_add(receive_stats.lost);
        let loss = if total_packets > 0 {
            receive_stats.lost as f32 * 100.0 / total_packets as f32
        } else {
            0.0
        };
        if receive_stats.lost > self.last_lost_packets {
            // Потеря RTP-пакета могла оборвать опорный кадр: просим свежий
            // ключевой кадр, не дожидаясь планового IDR.
            self.video_queue.mark_need_keyframe();
        }
        self.last_lost_packets = receive_stats.lost;
        self.loss_percent = loss;
        self.jitter_ms = receive_stats.jitter_ms;
        self.measured_bitrate_kbps = bitrate_kbps;
        self.measured_fps = fps;
        let queue_frames = self.video_queue.pending_len();
        let dropped_total = self.video_queue.dropped_count();
        let dropped_delta = dropped_total.saturating_sub(self.last_dropped);
        self.last_dropped = dropped_total;
        // Переполнение очереди между 500-мс замерами может не попасть в
        // pending_len (декодер уже разобрал хвост). Сообщаем Host, что клиент
        // перегружен, иначе адаптация FPS 1080p60→30 занимала десятки секунд.
        let overflows_total = self.video_queue.overflow_count();
        let new_overflow = overflows_total > self.last_overflows;
        self.last_overflows = overflows_total;
        let reported_queue_frames =
            overload_queue_report(queue_frames, new_overflow, &mut self.overload_hold);
        let available_kbps = estimate_available_kbps(bitrate_kbps, loss);
        let network = NetworkMetrics {
            rtt_ms: self.ping_ms,
            jitter_ms: self.jitter_ms,
            loss_percent: loss,
            available_kbps,
            frames_per_second: fps,
            bitrate_kbps,
            queue_frames: reported_queue_frames,
        };
        {
            let mut collector = self
                .diagnostics
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            collector.update_network(network);
            for _ in 0..dropped_delta.min(1024) {
                collector.record_drop();
            }
        }
        let (decode_ms, render_ms) = {
            let collector = self
                .diagnostics
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let p50 = collector.snapshot().p50;
            ((p50.decode_us as f32) / 1000.0, (p50.render_us as f32) / 1000.0)
        };
        let telemetry = ClientControl::Stats {
            rtt_ms: self.ping_ms,
            jitter_ms: self.jitter_ms,
            loss_percent: loss,
            available_kbps,
            fps,
            decode_ms,
            render_ms,
            queue_frames: reported_queue_frames,
            bitrate_kbps: bitrate_kbps.max(self.actual_bitrate_kbps),
        };
        let _ = self.send_control(&telemetry);
        let wanted_latency = webrtc::adaptive_latency_ms(self.jitter_ms, loss, self.ping_ms);
        if wanted_latency.abs_diff(self.last_latency_ms) >= 2 {
            self.last_latency_ms = wanted_latency;
            if let Some(webrtc) = self.webrtc.as_ref() {
                webrtc.set_latency_ms(wanted_latency);
            }
        }
        self.last_stats_us = now_us;
        self.last_stats_bytes = receive_stats.bytes;
        self.last_displayed = displayed;
    }

    fn publish_status(&mut self) {
        self.last_status_publish_us = now_us();
        let fsr = *self
            .fsr_settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (screen_w, screen_h) = *self
            .screen_size
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let displayed = self.video_shared.displayed.load(Ordering::Relaxed);
        let decoded_w = self.video_shared.decoded_width.load(Ordering::Relaxed);
        let decoded_h = self.video_shared.decoded_height.load(Ordering::Relaxed);
        let out_w = self.video_shared.output_width.load(Ordering::Relaxed);
        let out_h = self.video_shared.output_height.load(Ordering::Relaxed);
        let upscaled = self.video_shared.upscaled.load(Ordering::Relaxed);
        let gamepad_info = self
            .gamepad_info
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let gamepad_id = self
            .gamepad_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let target_text = match fsr.target {
            FsrTarget::Auto => {
                let (w, h) = fsr.resolve_target(
                    decoded_w.max(2),
                    decoded_h.max(2),
                    screen_w,
                    screen_h,
                );
                format!("auto ({w}x{h})")
            }
            FsrTarget::Custom { width, height } => format!("{width}x{height}"),
        };
        let diagnostics = self
            .diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot();
        let profile = profile_label_lower(self.actual_profile_id);
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        status.running = !self.stop.load(Ordering::Acquire);
        status.ping_ms = self.ping_ms;
        status.loss_percent = self.loss_percent;
        status.jitter_ms = self.jitter_ms;
        status.bitrate_kbps = if self.measured_bitrate_kbps > 0 {
            self.measured_bitrate_kbps
        } else {
            self.actual_bitrate_kbps
        };
        status.fps = if self.measured_fps > 0.0 {
            self.measured_fps
        } else {
            self.actual_fps as f32
        };
        status.width = if decoded_w > 0 { decoded_w } else { self.actual_width };
        status.height = if decoded_h > 0 { decoded_h } else { self.actual_height };
        status.profile = profile;
        status.profile_id = self.actual_profile_id;
        status.profile_requested = self
            .desired_profile
            .map(profile_label_lower)
            .unwrap_or_else(|| self.profile_name.clone());
        status.fsr_enabled = fsr.enabled;
        status.fsr_sharpness = fsr.sharpness;
        status.fsr_target = target_text;
        status.fsr_output_width = out_w;
        status.fsr_output_height = out_h;
        status.fsr_upscaled = upscaled;
        status.gamepad_id = gamepad_id;
        status.gamepad_name = gamepad_info.as_ref().map(|(_, name)| name.clone());
        status.input_channel_open = self.input_open;
        status.control_channel_open = self.control_open;
        status.video_displayed = displayed;
        status.diagnostics_extended = self.extended;
        status.slot = self.slot;
        if let Some(error) = self.last_error.clone() {
            status.error = Some(error);
        }
        status.diagnostics = diagnostics;
    }
}

/* ───────────────────────── Диагностика/возможности (для UI) ───────────────────────── */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamingCapabilities {
    pub webrtc: bool,
    pub webrtc_error: Option<String>,
    pub encoder: String,
    pub encoder_reason: Option<String>,
    pub decoder: String,
    pub decoder_reason: Option<String>,
    pub opus: bool,
    pub pipewire: bool,
    pub wayland_session: bool,
    pub capture_backends: Vec<String>,
    pub gamepad_uinput: bool,
    pub fsr_device: Option<String>,
    pub fsr_error: Option<String>,
    /// Локальный диапазон портов ICE (`50000-50049` или `random`).
    pub ice_ports: String,
    /// STUN, который будет использован (или None, если выключен).
    pub stun_server: Option<String>,
    pub profiles: Vec<StreamingProfileInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamingProfileInfo {
    pub id: u8,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub default_bitrate_kbps: u32,
    pub max_bitrate_kbps: u32,
}

pub fn streaming_profiles() -> Vec<StreamingProfileInfo> {
    quality::PROFILES
        .iter()
        .map(|profile| StreamingProfileInfo {
            id: profile.id,
            label: profile.label.to_string(),
            width: profile.width,
            height: profile.height,
            fps: profile.fps,
            default_bitrate_kbps: profile.default_bitrate_kbps,
            max_bitrate_kbps: profile.max_bitrate_kbps,
        })
        .collect()
}

/// Проверка доступности всех нативных компонентов без запуска сессии.
pub fn streaming_capabilities() -> StreamingCapabilities {
    let webrtc_result = webrtc::webrtc_available();
    let encoder_caps = encoder::detect_encoder();
    let decoder_caps = decoder::detect_decoder();
    let fsr_result = FsrProcessor::new();
    StreamingCapabilities {
        webrtc: webrtc_result.is_ok(),
        webrtc_error: webrtc_result.err(),
        encoder: encoder_caps.backend.label().to_string(),
        encoder_reason: if encoder_caps.backend == encoder::EncoderBackend::None {
            Some(encoder_caps.reason_if_none)
        } else {
            None
        },
        decoder: decoder_caps.backend.label().to_string(),
        decoder_reason: if decoder_caps.backend == decoder::DecoderBackend::None {
            Some(decoder_caps.reason_if_none)
        } else {
            None
        },
        opus: audio::opus_available(),
        pipewire: audio::pipewire_available(),
        wayland_session: wayland_session(),
        capture_backends: capture::capture_capabilities(),
        gamepad_uinput: gamepad_transport::uinput_available(),
        fsr_device: fsr_result.as_ref().ok().map(|proc| proc.device_name().to_string()),
        fsr_error: fsr_result.err(),
        ice_ports: webrtc::ice_port_range_label(),
        stun_server: webrtc::resolve_stun_server(None),
        profiles: streaming_profiles(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_messages_roundtrip() {
        let quality = ClientControl::SetQuality {
            profile: Some("1080p60".into()),
            bitrate_kbps: Some(6000),
            fps: Some(60),
        };
        let text = serde_json::to_string(&quality).unwrap();
        assert!(text.contains("\"setQuality\""));
        assert!(text.contains("\"bitrateKbps\":6000"));
        let parsed: ClientControl = serde_json::from_str(&text).unwrap();
        match parsed {
            ClientControl::SetQuality { profile, bitrate_kbps, fps } => {
                assert_eq!(profile.as_deref(), Some("1080p60"));
                assert_eq!(bitrate_kbps, Some(6000));
                assert_eq!(fps, Some(60));
            }
            _ => panic!("invalid variant"),
        }
        let host = HostControl::QualityState {
            profile: "1080p60".into(),
            profile_id: quality::DEFAULT_PROFILE_ID,
            bitrate_kbps: 6000,
            fps: 60,
            width: 1920,
            height: 1080,
        };
        let text = serde_json::to_string(&host).unwrap();
        assert!(text.contains("\"qualityState\""));
        let parsed: HostControl = serde_json::from_str(&text).unwrap();
        match parsed {
            HostControl::QualityState { width, height, .. } => {
                assert_eq!((width, height), (1920, 1080));
            }
            _ => panic!("invalid variant"),
        }
    }

    #[test]
    fn client_config_defaults() {
        let config: ClientConfig =
            serde_json::from_str(r#"{"host":"127.0.0.1","inviteCode":"ABCDEFGH"}"#).unwrap();
        assert_eq!(config.port, signaling::DEFAULT_SIGNALING_PORT);
        assert!(config.audio);
        assert!(!config.fsr.enabled);
    }

    #[test]
    fn host_config_normalizes() {
        let config: HostConfig = serde_json::from_str(r#"{}"#).unwrap();
        let config = config.normalized();
        assert_eq!(config.width, 1920);
        assert_eq!(config.fps, 60);
        assert!(!config.prefer_dmabuf);
    }
    #[test]
    fn overload_report_holds_several_samples() {
        let mut hold = 0u32;
        assert_eq!(overload_queue_report(1, false, &mut hold), 1);
        assert_eq!(overload_queue_report(2, true, &mut hold), 8);
        for _ in 0..3 {
            assert_eq!(overload_queue_report(2, false, &mut hold), 8);
        }
        assert_eq!(overload_queue_report(2, false, &mut hold), 2);
    }

    #[test]
    fn video_queue_counts_overflows() {
        let queue = VideoQueue::new();
        queue.push(DepacketizedVideo {
            annexb: vec![0, 0, 0, 1, 0x65],
            timestamp: 0,
            keyframe: true,
            sequence: 1,
        });
        for sequence in 2..(VIDEO_QUEUE_MAX_FRAMES as u16 + 1) {
            queue.push(DepacketizedVideo {
                annexb: vec![0, 0, 0, 1, 0x41],
                timestamp: 0,
                keyframe: false,
                sequence,
            });
        }
        assert_eq!(queue.pending_len(), VIDEO_QUEUE_MAX_FRAMES as u32);
        assert_eq!(queue.overflow_count(), 0);
        queue.push(DepacketizedVideo {
            annexb: vec![0, 0, 0, 1, 0x41],
            timestamp: 0,
            keyframe: false,
            sequence: 99,
        });
        assert_eq!(queue.overflow_count(), 1);
    }

    #[test]
    fn frame_pacing_keeps_target_fps() {
        // 30 FPS на 60-герцовом захвате: кадр через 16.6 мс пропускаем,
        // через 33.3 мс — кодируем.
        assert_eq!(next_encode_deadline(0, 1_000_000, 30), Some(1_033_333));
        assert_eq!(next_encode_deadline(1_033_333, 1_016_667, 30), None);
        assert_eq!(next_encode_deadline(1_033_333, 1_033_333, 30), Some(1_066_666));
        // 60 FPS: каждый кадр 60-герцового захвата кодируется.
        assert_eq!(next_encode_deadline(0, 1_000_000, 60), Some(1_016_666));
        assert_eq!(next_encode_deadline(1_016_666, 1_016_667, 60), Some(1_033_332));
        // Захват 50 FPS (кадры через 20 мс) должен в среднем давать 30 FPS,
        // а не 25 FPS, как при гейте по времени прошлого старта.
        let mut deadline = 0u64;
        let mut encoded = 0u32;
        for t in (0..=1_000_000u64).step_by(20_000) {
            if let Some(next) = next_encode_deadline(deadline, t, 30) {
                deadline = next;
                encoded += 1;
            }
        }
        assert_eq!(encoded, 31, "one second at 30 FPS including boundaries");
    }

    #[test]
    fn timer_pacing_produces_uniform_30fps() {
        // Захват идёт через 20 мс (~50 FPS), цикл Host просыпается каждую 1 мс.
        // Таймерный пейсинг обязан выдавать равномерные ~33 мс, а не 20/40 мс.
        let key = StreamKey::new(1280, 720, 30, 3000);
        let mut pacing = HostStreamPacing::default();
        let mut last_capture_generation = 0u64;
        let mut frame_generation = 0u64;
        let mut encoded_times: Vec<u64> = Vec::new();
        for now in (0..=1_000_000u64).step_by(1_000) {
            let generation = now / 20_000;
            if generation > last_capture_generation {
                last_capture_generation = generation;
                frame_generation = generation;
            }
            if let Some(next) = host_stream_frame_due(
                &pacing,
                &key,
                frame_generation,
                false,
                now,
            ) {
                pacing.next_encode_us.insert(key, next);
                pacing.last_encoded_generation.insert(key, frame_generation);
                encoded_times.push(now);
            }
        }
        assert_eq!(encoded_times.len(), 31);
        for pair in encoded_times.windows(2) {
            let delta = pair[1].saturating_sub(pair[0]);
            assert!(
                (32_000..=34_000).contains(&delta),
                "intervals must be uniform ~33 ms, got {delta} us"
            );
        }
    }

    #[test]
    fn failed_pacing_attempt_advances_deadline_and_generation() {
        let key = StreamKey::new(1280, 720, 30, 3000);
        let mut pacing = HostStreamPacing::default();
        pacing.mark_attempt(key, 1_033_333, 7);
        assert_eq!(
            host_stream_frame_due(&pacing, &key, 7, false, 1_010_000),
            None
        );
        assert_eq!(
            host_stream_frame_due(&pacing, &key, 7, false, 1_033_333),
            None,
            "same generation must not be retried without a keyframe request"
        );
        assert_eq!(
            host_stream_frame_due(&pacing, &key, 7, true, 1_040_000),
            Some(1_066_666),
            "pending keyframe may retry the same generation at the next slot"
        );
        assert_eq!(
            host_stream_frame_due(&pacing, &key, 8, false, 1_040_000),
            Some(1_066_666),
            "a new capture generation is encoded on the next frame slot"
        );
    }

    #[test]
    fn keyframe_clears_waiting_and_request_flags() {
        let queue = VideoQueue::new();
        assert!(queue.is_waiting_keyframe());
        assert!(queue.take_need_keyframe());
        queue.set_waiting_keyframe(true);
        queue.push(DepacketizedVideo {
            annexb: vec![0, 0, 0, 1, 0x65],
            timestamp: 0,
            keyframe: true,
            sequence: 1,
        });
        assert!(!queue.is_waiting_keyframe());
        assert!(
            !queue.take_need_keyframe(),
            "receiving a keyframe must clear the keyframe request flag"
        );
        let frame = queue.pop_timeout(Duration::from_millis(1)).expect("keyframe queued");
        assert!(frame.keyframe);
    }

    #[test]
    fn only_active_selected_streams_are_encoded() {
        let low = StreamKey::new(1280, 720, 60, 2500);
        let medium = StreamKey::new(1920, 1080, 60, 6000);
        let groups = active_stream_groups(&[
            ("inactive", false, Some(low)),
            ("not-selected", false, None),
            ("active", true, Some(medium)),
            ("active-no-lease", true, None),
        ]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups.get(&medium).map(Vec::len), Some(1));
        assert!(groups.get(&low).is_none());
    }

    /// Сквозная проверка на реальном окружении: X11-захват → VA-API/NVENC →
    /// webrtcbin → локальный клиент. Запускать вручную с доступными
    /// GPU/дисплеем/GStreamer webrtcbin:
    /// cargo test -p protewine-core --offline streaming::session::tests::live_loopback -- --ignored --nocapture
    #[test]
    #[ignore = "requires X11, hardware codec and GStreamer webrtcbin"]
    fn live_loopback_streaming_negotiation() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let host_config: HostConfig = serde_json::from_str(
            r#"{"target":{"kind":"x11Monitor","index":0},"width":1280,"height":720,"fps":30,"port":0,"audio":false}"#,
        )
        .unwrap();
        let host = match HostSession::start(host_config) {
            Ok(host) => host,
            Err(error) => {
                eprintln!("live_loopback_streaming_negotiation SKIP: {error}");
                return;
            }
        };
        let host_status = host.status();
        let port = host_status.port;
        let invite = host_status.invite_code.clone();
        println!("host port={port} invite={invite} encoder={} capture={}x{}", host_status.encoder, host_status.capture_width, host_status.capture_height);
        let client_config: ClientConfig = serde_json::from_str(&format!(
            r#"{{"host":"127.0.0.1","port":{port},"inviteCode":"{invite}","name":"Smoke","profile":"low","audio":false,"screenWidth":640,"screenHeight":360}}"#
        ))
        .unwrap();
        let frames = std::sync::Arc::new(AtomicU64::new(0));
        let frames_sink = frames.clone();
        let client = ClientSession::start(
            client_config,
            Box::new(move |frame: FsrFrame| -> bool {
                if frame.width > 0 && frame.height > 0 {
                    frames_sink.fetch_add(1, Ordering::Relaxed);
                    true
                } else {
                    false
                }
            }),
        )
        .expect("client start");
        let deadline = std::time::Instant::now() + Duration::from_secs(25);
        let mut accepted = false;
        let mut connected_at = None;
        while std::time::Instant::now() < deadline {
            let hs = host.status();
            if !accepted {
                if let Some(pending) = hs.pending.first() {
                    host.accept(&pending.client_id, None).expect("host accept");
                    accepted = true;
                    println!("accepted {} on port {port}", pending.client_id);
                }
            }
            let cs = client.status();
            if cs.state == "connected" && connected_at.is_none() {
                connected_at = Some(std::time::Instant::now());
                println!("client connected slot={:?} decoder={}", cs.slot, cs.decoder);
            }
            if connected_at.is_some() && frames.load(Ordering::Relaxed) > 0 {
                println!(
                    "VIDEO OK frames={} client={:?} host_clients={:?}",
                    frames.load(Ordering::Relaxed),
                    (cs.state, cs.width, cs.height, cs.fsr_output_width, cs.fsr_output_height, cs.video_displayed),
                    hs.clients.iter().map(|c| (&c.client_id, c.state.clone(), c.input_ready)).collect::<Vec<_>>()
                );
                assert!(frames.load(Ordering::Relaxed) > 0);
                client.stop();
                host.stop();
                return;
            }
            if accepted && cs.error.is_some() || hs.last_error.is_some() {
                println!("status err: client={:?} host={:?}", cs.error, hs.last_error);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let cs = client.status();
        let hs = host.status();
        client.stop();
        host.stop();
        panic!(
            "live check timeout: accepted={accepted} frames={} client_state={} client_err={:?} host_last_error={:?} host_clients={} pending={}",
            frames.load(Ordering::Relaxed),
            cs.state,
            cs.error,
            hs.last_error,
            hs.clients.len(),
            hs.pending.len()
        );
    }


    #[test]
    fn available_kbps_is_unknown_without_loss() {
        assert_eq!(estimate_available_kbps(6_000, 0.0), 0);
        assert_eq!(estimate_available_kbps(6_000, 0.5), 0);
        assert_eq!(estimate_available_kbps(0, 0.0), 0);
        let with_loss = estimate_available_kbps(6_000, 10.0);
        assert!(with_loss > 0 && with_loss < 6_000, "{with_loss}");
    }

    #[test]
    fn pixel_stats_detect_uniform_grey_and_invalid_geometry() {
        let width: u32 = 4;
        let height: u32 = 4;
        let stride: usize = 4;
        let mut data: Vec<u8> = vec![128; stride * height as usize + stride * 2];
        data[stride * height as usize + 1] = 128;
        let frame = crate::streaming::decoder::DecodedFrame {
            width,
            height,
            stride: stride as u32,
            chroma_offset: (stride * height as usize) as u32,
            data,
            timestamp_us: 0,
            decode_us: 0,
            backend: crate::streaming::decoder::DecoderBackend::None,
        };
        let stats = nv12_sample_stats(&frame);
        assert!(stats.contains("Y[min=128 max=128 mean=128.0]"), "{stats}");
        assert!(stats.contains("U[mean=128.0]"), "{stats}");
        assert!(stats.contains("V[mean=128.0]"), "{stats}");

        let broken = crate::streaming::decoder::DecodedFrame {
            chroma_offset: 0,
            data: vec![128; 4],
            ..frame
        };
        assert!(nv12_sample_stats(&broken).contains("nv12 invalid"));

        let bgra: Vec<u8> = vec![64, 64, 64, 255].repeat((width * height) as usize);
        let bgra_stats = bgra_sample_stats(&bgra, width, height);
        assert!(bgra_stats.contains("BGRA[b=64.0 g=64.0 r=64.0 a=255.0]"), "{bgra_stats}");
        assert!(bgra_sample_stats(&bgra[..8], width, height).contains("bgra invalid"));
    }

}
