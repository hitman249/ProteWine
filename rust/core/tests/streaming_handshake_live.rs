//! Живой прогон рукопожатия стриминга через настоящую сигнализацию по TCP
//! (Host-сервер + Client) с двумя webrtcbin: offer/answer, обмен ICE-кандидатами
//! и переход в Connected/каналы. Повторяет порядок вызовов из session.rs, чтобы
//! отличить ошибку сетевого слоя от ошибки в протоколе приложения.
//!
//! cargo test -p protewine-core --offline --test streaming_handshake_live -- --ignored --nocapture

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use protewine_core::streaming::signaling::{
    CodecSupport, ClientSignalCommand, ClientSignalEvent, IceServer, PeerInfo, SignalingClient,
    SignalingCommand, SignalingEvent, SignalingServer,
};
use protewine_core::streaming::webrtc::{
    webrtc_available, PeerState, TransportEvent, WebRtcConfig, WebRtcSession,
};

struct HostState {
    server: SignalingServer,
    webrtc: Option<Arc<Mutex<WebRtcSession>>>,
    answer_received: bool,
    pending_candidates: Vec<(u32, String)>,
    client_id: Option<String>,
    connected: bool,
    channels: [bool; 2],
    client_errors: Vec<String>,
}

fn host_step(state: &mut HostState) {
    while let Ok(event) = state.server.events().try_recv() {
        match event {
            SignalingEvent::Hello(info) => host_accept(state, &info),
            SignalingEvent::Answer { client_id, sdp } => {
                if let Some(webrtc) = state.webrtc.as_ref() {
                    let result = webrtc.lock().unwrap().set_remote_sdp(&sdp, false);
                    if result.is_ok() {
                        state.answer_received = true;
                        let pending = std::mem::take(&mut state.pending_candidates);
                        for (mline, candidate) in pending {
                            let _ = webrtc.lock().unwrap().add_ice(mline as i32, &candidate);
                        }
                    } else {
                        eprintln!("host: set_remote_sdp failed for {client_id}: {result:?}");
                    }
                }
            }
            SignalingEvent::Candidate { client_id, mline_index, candidate } => {
                if let Some(webrtc) = state.webrtc.as_ref() {
                    if !state.answer_received {
                        state.pending_candidates.push((mline_index, candidate));
                    } else {
                        let _ = webrtc.lock().unwrap().add_ice(mline_index as i32, &candidate);
                    }
                }
                let _ = client_id;
            }
            SignalingEvent::Disconnected { reason, .. } => {
                eprintln!("host: signaling disconnected: {reason}");
            }
            _ => {}
        }
    }
    let Some(webrtc) = state.webrtc.as_ref() else { return };
    let webrtc = webrtc.clone();
    let events = {
        let guard = webrtc.lock().unwrap();
        let mut events = Vec::new();
        while let Ok(Some(event)) = guard.poll_event(0) {
            events.push(event);
        }
        events
    };
    for event in events {
        match event {
            TransportEvent::SdpOffer(sdp) => {
                if let Some(client_id) = state.client_id.as_deref() {
                    let _ = state
                        .server
                        .send_to(client_id, SignalingCommand::Offer { sdp });
                }
            }
            TransportEvent::IceCandidate { mline, candidate } => {
                if let Some(client_id) = state.client_id.as_deref() {
                    let _ = state.server.send_to(
                        client_id,
                        SignalingCommand::Candidate {
                            mline_index: mline.max(0) as u32,
                            candidate,
                        },
                    );
                }
            }
            TransportEvent::ConnectionState(value) => {
                let peer_state = PeerState::from_i32(value);
                println!("host state {peer_state:?}");
                if peer_state == PeerState::Connected {
                    state.connected = true;
                }
            }
            TransportEvent::ChannelOpen(channel) => {
                println!("host channel open {channel}");
                if (0..2).contains(&channel) {
                    state.channels[channel as usize] = true;
                }
            }
            other => println!("host event {other:?}"),
        }
    }
}

fn host_accept(state: &mut HostState, info: &PeerInfo) {
    println!("host: hello from {} ({})", info.name, info.client_id);
    state.client_id = Some(info.client_id.clone());
    let config = WebRtcConfig::host(0x1111, 0x2222);
    let session = WebRtcSession::create(&config).expect("host session");
    state.webrtc = Some(Arc::new(Mutex::new(session)));
    let sent = state.server.send_to(
        &info.client_id,
        SignalingCommand::Accept {
            slot: 0,
            ice_servers: Vec::<IceServer>::new(),
        },
    );
    println!("host: accept sent={sent}");
}

fn main_test() {
    if let Err(error) = webrtc_available() {
        eprintln!("streaming_handshake_live SKIP: {error}");
        return;
    }
    let mut state = HostState {
        server: SignalingServer::start(0, "TESTCODE".to_string(), "session1".to_string())
            .expect("signaling server"),
        webrtc: None,
        answer_received: false,
        pending_candidates: Vec::new(),
        client_id: None,
        connected: false,
        channels: [false; 2],
        client_errors: Vec::new(),
    };
    let port = state.server.port;
    let mut signaling = SignalingClient::connect(
        "127.0.0.1",
        port,
        "TESTCODE",
        "client-12345678",
        "Player",
        "1.0.0",
        CodecSupport { h264: true, hevc: false, av1: false },
        "medium",
    )
    .expect("signaling client");
    let mut client: Option<WebRtcSession> = None;
    let mut ice_servers: Vec<IceServer> = Vec::new();
    let mut buffered_candidates: Vec<(i32, String)> = Vec::new();
    let mut offer_applied = false;
    let mut client_connected = false;
    let mut client_channels = [false; 2];
    let mut client_got_video = false;
    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        host_step(&mut state);
        while let Ok(event) = signaling.events().try_recv() {
            match event {
                ClientSignalEvent::Welcome { slot, ice_servers: servers, .. } => {
                    println!("client: accepted slot={slot:?}");
                    ice_servers = servers;
                    client = Some(
                        WebRtcSession::create(&WebRtcConfig::client_with_ice(&ice_servers))
                            .expect("client session"),
                    );
                }
                ClientSignalEvent::Offer { sdp } => {
                    println!("client: offer {} bytes", sdp.len());
                    if client.is_none() {
                        client = Some(
                            WebRtcSession::create(&WebRtcConfig::client_with_ice(&ice_servers))
                                .expect("client session"),
                        );
                    }
                    client
                        .as_ref()
                        .unwrap()
                        .set_remote_sdp(&sdp, true)
                        .expect("client set remote offer");
                    offer_applied = true;
                    for (mline, candidate) in buffered_candidates.drain(..) {
                        let _ = client.as_ref().unwrap().add_ice(mline, &candidate);
                    }
                }
                ClientSignalEvent::Candidate { mline_index, candidate } => {
                    if offer_applied {
                        if let Some(session) = client.as_ref() {
                            let _ = session.add_ice(mline_index as i32, &candidate);
                        }
                    } else if buffered_candidates.len() < 64 {
                        buffered_candidates.push((mline_index as i32, candidate));
                    }
                }
                ClientSignalEvent::Rejected { reason } => {
                    eprintln!("client: rejected: {reason}");
                    return;
                }
                ClientSignalEvent::Disconnected { reason } => {
                    eprintln!("client: disconnected: {reason}");
                    return;
                }
                _ => {}
            }
        }
        if let Some(session) = client.as_ref() {
            while let Ok(Some(event)) = session.poll_event(0) {
                match event {
                    TransportEvent::SdpAnswer(sdp) => {
                        println!("client: answer {} bytes", sdp.len());
                        signaling.send(ClientSignalCommand::Answer { sdp });
                    }
                    TransportEvent::IceCandidate { mline, candidate } => {
                        signaling.send(ClientSignalCommand::Candidate {
                            mline_index: mline.max(0) as u32,
                            candidate,
                        });
                    }
                    TransportEvent::ConnectionState(value) => {
                        let peer_state = PeerState::from_i32(value);
                        println!("client state {peer_state:?}");
                        if peer_state == PeerState::Connected {
                            client_connected = true;
                        }
                        if matches!(peer_state, PeerState::Failed | PeerState::Closed) {
                            panic!("client connection state {peer_state:?}");
                        }
                    }
                    TransportEvent::ChannelOpen(channel) => {
                        println!("client channel open {channel}");
                        if (0..2).contains(&channel) {
                            client_channels[channel as usize] = true;
                        }
                    }
                    TransportEvent::MediaRtp { media, data, .. } => {
                        if media == 0 && data.len() > 12 {
                            client_got_video = true;
                        }
                    }
                    TransportEvent::Error(message) => {
                        state.client_errors.push(message.clone());
                        eprintln!("client error: {message}");
                    }
                    _ => {}
                }
            }
        }
        // Host отправляет RTP, чтобы клиент получил медиа-поток после Connected.
        if state.connected && client_connected {
            if let Some(webrtc) = state.webrtc.as_ref() {
                let mut seq: u16 = 1;
                let mut ts: u32 = 0;
                for _ in 0..5 {
                    let mut packet = vec![0x80, 96, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
                    packet[2..4].copy_from_slice(&seq.to_be_bytes());
                    packet[4..8].copy_from_slice(&ts.to_be_bytes());
                    packet[8..12].copy_from_slice(&0x1111u32.to_be_bytes());
                    packet.extend_from_slice(&[0x65, 0x88, 0x84, 0x21, 0xA0, 0x00, 0x2F]);
                    let _ = webrtc.lock().unwrap().push_rtp(0, &packet);
                    seq = seq.wrapping_add(1);
                    ts = ts.wrapping_add(1500);
                }
            }
        }
        if state.connected
            && client_connected
            && state.channels == [true, true]
            && client_channels == [true, true]
            && client_got_video
        {
            println!("SIGNALING HANDSHAKE OK");
            signaling.stop();
            state.server.stop();
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!(
        "timeout: host_connected={} client_connected={client_connected} host_channels={:?} client_channels={client_channels:?} video={client_got_video} errors={:?}",
        state.connected, state.channels, state.client_errors
    );
}

#[test]
#[ignore = "requires GStreamer webrtcbin and localhost TCP signaling"]
fn live_signaling_handshake() {
    main_test();
}

/// Проверка, что STUN из `PROTEWINE_STUN` реально даёт srflx-кандидаты
/// (нужно для соединения через NAT: проброс портов на роутере покрывает
/// только сигнализацию TCP 8555, медиа идёт по эфемерным UDP-портам ICE).
///
/// PROTEWINE_STUN=stun:stun.cloudflare.com:3478 \
///   cargo test -p protewine-core --offline --test streaming_handshake_live \
///   live_stun_gathers_srflx_candidate -- --ignored --nocapture
#[test]
#[ignore = "requires a reachable STUN server over UDP"]
fn live_stun_gathers_srflx_candidate() {
    if let Err(error) = webrtc_available() {
        eprintln!("live_stun_gathers_srflx_candidate SKIP: {error}");
        return;
    }
    let config = WebRtcConfig::host(0x1111, 0x2222);
    let Some(stun) = config.stun_server.clone() else {
        eprintln!("live_stun_gathers_srflx_candidate SKIP: PROTEWINE_STUN is not set");
        return;
    };
    println!("stun_server: {stun}");
    let session = WebRtcSession::create(&config).expect("host session");
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut kinds = std::collections::BTreeMap::new();
    while Instant::now() < deadline {
        while let Ok(Some(event)) = session.poll_event(0) {
            if let TransportEvent::IceCandidate { candidate, .. } = event {
                println!("candidate: {}", candidate.trim());
                *kinds
                    .entry(protewine_core::streaming::webrtc::candidate_kind(&candidate))
                    .or_insert(0u32) += 1;
            }
        }
        if kinds.get("srflx").copied().unwrap_or(0) > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("candidate kinds: {kinds:?}");
    assert!(
        kinds.get("srflx").copied().unwrap_or(0) > 0,
        "no srflx candidate gathered with STUN {stun}: {kinds:?}"
    );
}

/// Локальные ICE-порты должны попадать в заданный диапазон (по умолчанию
/// 50000-50049), чтобы их можно было детерминированно пробросить на роутере
/// (перехват `nice_agent_add_stream` в webrtc_shim.c).
///
/// cargo test -p protewine-core --offline --test streaming_handshake_live \
///   live_ice_port_range_is_respected -- --ignored --nocapture
#[test]
#[ignore = "requires GStreamer webrtcbin and libnice"]
fn live_ice_port_range_is_respected() {
    use protewine_core::streaming::webrtc::{ice_port_range, WebRtcConfig, WebRtcSession};

    if let Err(error) = webrtc_available() {
        eprintln!("live_ice_port_range_is_respected SKIP: {error}");
        return;
    }
    let Some((min, max)) = ice_port_range() else {
        eprintln!("live_ice_port_range_is_respected SKIP: port range disabled");
        return;
    };
    if min == max {
        // Один порт физически не может занять больше одного сокета: в этом
        // тесте host и client живут в одном процессе и делят диапазон.
        eprintln!("live_ice_port_range_is_respected SKIP: single port {min} fits one ICE socket only");
        return;
    }
    let session = WebRtcSession::create(&WebRtcConfig::host(0x1111, 0x2222)).expect("host");
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut checked = 0usize;
    let mut outside = Vec::new();
    while Instant::now() < deadline {
        while let Ok(Some(event)) = session.poll_event(0) {
            if let TransportEvent::IceCandidate { candidate, .. } = event {
                let fields: Vec<&str> = candidate.split_whitespace().collect();
                // candidate:<n> <comp> <UDP|TCP> <prio> <ip> <port> typ <kind> ...
                // TCP-active кандидаты всегда имеют порт 9 (исходящее соединение),
                // остальные (UDP и TCP-passive) должны браться из диапазона.
                // Проверяем только локальные (host) кандидаты: у srflx порт
                // внешний, его выбирает NAT (не наш диапазон).
                let is_host = fields
                    .windows(2)
                    .any(|window| window[0] == "typ" && window[1] == "host");
                let active_tcp = fields
                    .windows(2)
                    .any(|window| window[0] == "tcptype" && window[1] == "active");
                if !is_host || active_tcp {
                    continue;
                }
                if let Some(port) = fields.get(5).and_then(|value| value.parse::<u16>().ok()) {
                    checked += 1;
                    println!("candidate port {port} (range {min}-{max}): {}", candidate.trim());
                    if !(min..=max).contains(&port) {
                        outside.push(port);
                    }
                }
            }
        }
        // GstWebRTCICEGatheringState::Complete == 2: сбор кандидатов закончен.
        if session.metrics().ice_gathering == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("checked {checked} udp candidate ports, outside={outside:?}");
    assert!(checked >= 2, "expected UDP and TCP-passive host candidates, got {checked}");
    assert!(
        outside.is_empty(),
        "UDP candidate ports {outside:?} outside configured range {min}-{max}"
    );
}
