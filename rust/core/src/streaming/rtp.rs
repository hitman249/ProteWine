//! RTP-пакетизация и депакетизация без контейнеров и без GStreamer-кодеков.
//!
//! Host отдаёт готовые закодированные кадры (Annex-B H.264 или Opus-пакеты),
//! упаковывает их в RTP (RFC 6184 / RFC 7587) с MTU 1200 байт и отправляет в
//! `webrtcbin` как `application/x-rtp` буферы. Client разбирает RTP обратно в
//! кадры и передаёт их аппаратному декодеру. Никаких очередей и повторных
//! передач устаревших кадров здесь нет.

use serde::{Deserialize, Serialize};

pub const RTP_HEADER_SIZE: usize = 12;
pub const DEFAULT_MTU: usize = 1200;
pub const H264_PAYLOAD_TYPE: u8 = 96;
pub const OPUS_PAYLOAD_TYPE: u8 = 111;
pub const H264_CLOCK_RATE: u32 = 90_000;
pub const OPUS_CLOCK_RATE: u32 = 48_000;
const MAX_RTP_PAYLOAD: usize = DEFAULT_MTU - RTP_HEADER_SIZE;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RtpHeader {
    pub version: u8,
    pub padding: bool,
    pub extension: bool,
    pub csrc_count: u8,
    pub marker: bool,
    pub payload_type: u8,
    pub sequence: u16,
    pub timestamp: u32,
    pub ssrc: u32,
}

/// Разобранный RTP-пакет (borrowed payload).
#[derive(Debug, Clone)]
pub struct RtpPacket<'a> {
    pub header: RtpHeader,
    pub payload: &'a [u8],
}

/// Разбор фиксированной части RTP и пропуск CSRC/расширений.
pub fn parse_rtp(packet: &[u8]) -> Result<RtpPacket<'_>, String> {
    if packet.len() < RTP_HEADER_SIZE {
        return Err(format!("RTP packet shorter than header: {} bytes", packet.len()));
    }
    let b0 = packet[0];
    let version = b0 >> 6;
    if version != 2 {
        return Err(format!("unknown RTP version: {version}"));
    }
    let padding = (b0 & 0x20) != 0;
    let extension = (b0 & 0x10) != 0;
    let csrc_count = b0 & 0x0f;
    let b1 = packet[1];
    let marker = (b1 & 0x80) != 0;
    let payload_type = b1 & 0x7f;
    let sequence = u16::from_be_bytes([packet[2], packet[3]]);
    let timestamp = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
    let ssrc = u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]);
    let mut offset = RTP_HEADER_SIZE + usize::from(csrc_count) * 4;
    if extension {
        if packet.len() < offset + 4 {
            return Err("RTP extension header truncated".to_string());
        }
        let words = u16::from_be_bytes([packet[offset + 2], packet[offset + 3]]) as usize;
        offset += 4 + words * 4;
    }
    if offset > packet.len() {
        return Err("RTP header longer than packet".to_string());
    }
    let mut payload = &packet[offset..];
    if padding {
        let Some(&pad) = payload.last() else {
            return Err("RTP padding missing".to_string());
        };
        let pad_len = usize::from(pad);
        if pad_len == 0 || pad_len > payload.len() {
            return Err("invalid RTP padding".to_string());
        }
        payload = &payload[..payload.len() - pad_len];
    }
    Ok(RtpPacket {
        header: RtpHeader {
            version,
            padding,
            extension,
            csrc_count,
            marker,
            payload_type,
            sequence,
            timestamp,
            ssrc,
        },
        payload,
    })
}

/// Запись RTP-заголовка в начало пакета.
pub fn write_rtp_header(
    out: &mut Vec<u8>,
    payload_type: u8,
    marker: bool,
    sequence: u16,
    timestamp: u32,
    ssrc: u32,
) {
    out.extend_from_slice(&[0x80, ((marker as u8) << 7) | (payload_type & 0x7f)]);
    out.extend_from_slice(&sequence.to_be_bytes());
    out.extend_from_slice(&timestamp.to_be_bytes());
    out.extend_from_slice(&ssrc.to_be_bytes());
}

/// Разбиение Annex-B потока на NAL-единицы без стартовых кодов.
pub fn split_annexb(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut index = 0usize;
    while index + 3 <= data.len() {
        if data[index] == 0 && data[index + 1] == 0 {
            if data[index + 2] == 1 {
                starts.push((index, 3));
                index += 3;
                continue;
            }
            if index + 3 < data.len() && data[index + 2] == 0 && data[index + 3] == 1 {
                starts.push((index, 4));
                index += 4;
                continue;
            }
        }
        index += 1;
    }
    if starts.is_empty() {
        // Некоторые кодировщики отдают один NAL без стартового кода.
        return if data.is_empty() { Vec::new() } else { vec![data] };
    }
    let mut result = Vec::new();
    for (position, (start, prefix)) in starts.iter().enumerate() {
        let begin = start + prefix;
        let end = starts
            .get(position + 1)
            .map(|(next, _)| *next)
            .unwrap_or(data.len());
        if begin < end {
            result.push(&data[begin..end]);
        }
    }
    result
}

/// NAL-тип H.264.
pub fn h264_nal_type(nal: &[u8]) -> u8 {
    nal.first().map(|byte| byte & 0x1f).unwrap_or(0)
}

pub fn h264_is_keyframe_nal(nal: &[u8]) -> bool {
    matches!(h264_nal_type(nal), 5 | 7 | 8)
}

/// Упаковщик H.264 в RTP: Single NAL / FU-A с MTU и SPS/PPS перед IDR.
pub struct H264RtpPacketizer {
    ssrc: u32,
    payload_type: u8,
    max_payload: usize,
    sequence: u16,
    sps_pps: Vec<Vec<u8>>,
}

impl H264RtpPacketizer {
    pub fn new(ssrc: u32) -> Self {
        Self {
            ssrc,
            payload_type: H264_PAYLOAD_TYPE,
            max_payload: MAX_RTP_PAYLOAD,
            sequence: 0,
            sps_pps: Vec::new(),
        }
    }

    pub fn with_mtu(ssrc: u32, mtu: usize) -> Self {
        let mtu = mtu.clamp(512, 1500);
        Self {
            ssrc,
            payload_type: H264_PAYLOAD_TYPE,
            max_payload: mtu - RTP_HEADER_SIZE,
            sequence: 0,
            sps_pps: Vec::new(),
        }
    }

    pub fn set_mtu(&mut self, mtu: usize) {
        self.max_payload = mtu.clamp(512, 1500) - RTP_HEADER_SIZE;
    }

    pub fn payload_type(&self) -> u8 {
        self.payload_type
    }

    pub fn ssrc(&self) -> u32 {
        self.ssrc
    }

    pub fn sps_pps(&self) -> &[Vec<u8>] {
        &self.sps_pps
    }

    /// Упаковать кадр в RTP-пакеты с указанным 90 кГц timestamp.
    pub fn packetize(&mut self, annexb: &[u8], timestamp: u32) -> Vec<Vec<u8>> {
        let mut nals: Vec<Vec<u8>> = split_annexb(annexb)
            .into_iter()
            .map(|nal| nal.to_vec())
            .collect();
        if nals.is_empty() {
            return Vec::new();
        }

        let is_keyframe = nals.iter().any(|nal| h264_nal_type(nal) == 5);
        let mut has_sps = false;
        let mut has_pps = false;
        for nal in &nals {
            match h264_nal_type(nal) {
                7 => {
                    has_sps = true;
                    self.sps_pps.retain(|cached| h264_nal_type(cached) != 7);
                    self.sps_pps.push(nal.clone());
                }
                8 => {
                    has_pps = true;
                    self.sps_pps.retain(|cached| h264_nal_type(cached) != 8);
                    self.sps_pps.push(nal.clone());
                }
                _ => {}
            }
        }

        // Повторная передача SPS/PPS перед ключевым кадром: декодер и
        // клиент после переподключения не должны зависеть от первого пакета.
        if is_keyframe && (!has_sps || !has_pps) {
            let mut prefix = Vec::new();
            for cached in &self.sps_pps {
                if !(has_sps && h264_nal_type(cached) == 7)
                    && !(has_pps && h264_nal_type(cached) == 8)
                {
                    prefix.push(cached.clone());
                }
            }
            prefix.extend(nals);
            nals = prefix;
        }

        let total = nals.len();
        let mut packets = Vec::new();
        for (nal_index, nal) in nals.iter().enumerate() {
            let is_last_nal = nal_index + 1 == total;
            self.emit_nal(nal, timestamp, is_last_nal, &mut packets);
        }
        packets
    }

    fn emit_nal(&mut self, nal: &[u8], timestamp: u32, last_nal: bool, out: &mut Vec<Vec<u8>>) {
        if nal.is_empty() {
            return;
        }
        if nal.len() <= self.max_payload {
            let mut packet = Vec::with_capacity(RTP_HEADER_SIZE + nal.len());
            write_rtp_header(
                &mut packet,
                self.payload_type,
                last_nal,
                self.sequence,
                timestamp,
                self.ssrc,
            );
            packet.extend_from_slice(nal);
            self.sequence = self.sequence.wrapping_add(1);
            out.push(packet);
            return;
        }

        // FU-A: заголовок NAL не несёт оригинальный first byte, только тип.
        let indicator = (nal[0] & 0xe0) | 28;
        let nal_type = nal[0] & 0x1f;
        let fragment_payload = self.max_payload.saturating_sub(2).max(1);
        let body = &nal[1..];
        let chunks: Vec<&[u8]> = body.chunks(fragment_payload).collect();
        let chunk_count = chunks.len();
        for (index, chunk) in chunks.iter().enumerate() {
            let start = index == 0;
            let end = index + 1 == chunk_count;
            let mut packet = Vec::with_capacity(RTP_HEADER_SIZE + 2 + chunk.len());
            let marker = last_nal && end;
            write_rtp_header(
                &mut packet,
                self.payload_type,
                marker,
                self.sequence,
                timestamp,
                self.ssrc,
            );
            packet.push(indicator);
            packet.push((if start { 0x80 } else { 0 }) | (if end { 0x40 } else { 0 }) | nal_type);
            packet.extend_from_slice(chunk);
            self.sequence = self.sequence.wrapping_add(1);
            out.push(packet);
        }
    }
}

/// Статистика приёма RTP (используется Quality Controller и диагностикой).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtpReceiveStats {
    pub packets: u64,
    pub lost: u64,
    pub reordered: u64,
    pub bytes: u64,
    pub jitter_ms: f32,
    pub last_sequence: u16,
    pub last_timestamp: u32,
    pub last_arrival_us: u64,
    pub last_jitter_us: f64,
}

/// Депакетизатор H.264 RTP в Annex-B кадры.
pub struct H264RtpDepacketizer {
    ssrc: Option<u32>,
    stats: RtpReceiveStats,
    fu: Option<FuBuffer>,
    frame: Vec<u8>,
    frame_timestamp: u32,
    frame_keyframe: bool,
    highest_sequence: Option<u16>,
}

struct FuBuffer {
    nal_type: u8,
    indicator: u8,
    data: Vec<u8>,
    timestamp: u32,
}

#[derive(Debug, Clone)]
pub struct DepacketizedVideo {
    pub annexb: Vec<u8>,
    pub timestamp: u32,
    pub keyframe: bool,
    pub sequence: u16,
}

impl H264RtpDepacketizer {
    pub fn new() -> Self {
        Self {
            ssrc: None,
            stats: RtpReceiveStats::default(),
            fu: None,
            frame: Vec::new(),
            frame_timestamp: 0,
            frame_keyframe: false,
            highest_sequence: None,
        }
    }

    pub fn stats(&self) -> &RtpReceiveStats {
        &self.stats
    }

    pub fn reset(&mut self) {
        self.fu = None;
        self.frame.clear();
        self.highest_sequence = None;
    }

    /// Принять RTP-пакет. `arrival_us` — монотонное время приёма.
    pub fn push(&mut self, packet: &[u8], arrival_us: u64) -> Result<Option<DepacketizedVideo>, String> {
        let parsed = parse_rtp(packet)?;
        let header = parsed.header;
        if header.payload_type != H264_PAYLOAD_TYPE {
            return Ok(None);
        }
        if let Some(ssrc) = self.ssrc {
            if ssrc != header.ssrc {
                // Поток от другого SSRC (например, после renegotiation):
                // переключаемся только после явного reset.
                return Ok(None);
            }
        } else {
            self.ssrc = Some(header.ssrc);
        }
        self.stats.packets = self.stats.packets.wrapping_add(1);
        self.stats.bytes = self.stats.bytes.wrapping_add(packet.len() as u64);

        // Оценка потерь и jitter по RFC 3550: следим за максимальным seq,
        // а не за последним кадром, иначе пакеты внутри кадра считались бы
        // потерями.
        match self.highest_sequence {
            Some(highest) => {
                let gap = header.sequence.wrapping_sub(highest);
                if gap == 0 || gap >= 3000 {
                    self.stats.reordered = self.stats.reordered.wrapping_add(1);
                } else {
                    if gap > 1 {
                        self.stats.lost = self.stats.lost.wrapping_add(u64::from(gap - 1));
                    }
                    self.highest_sequence = Some(header.sequence);
                }
            }
            None => self.highest_sequence = Some(header.sequence),
        }
        if self.stats.packets > 1 {
            let delta_us = arrival_us.saturating_sub(self.stats.last_arrival_us) as f64;
            let clock_delta = f64::from(header.timestamp.wrapping_sub(self.stats.last_timestamp)) / f64::from(H264_CLOCK_RATE) * 1_000_000.0;
            let diff = (delta_us - clock_delta).abs();
            self.stats.last_jitter_us =
                self.stats.last_jitter_us + (diff - self.stats.last_jitter_us) / 16.0;
        }
        self.stats.last_sequence = header.sequence;
        self.stats.last_timestamp = header.timestamp;
        self.stats.last_arrival_us = arrival_us;
        self.stats.jitter_ms = (self.stats.last_jitter_us / 1000.0) as f32;

        let payload = parsed.payload;
        if payload.is_empty() {
            return Ok(None);
        }
        // Начало нового кадра при незавершённом предыдущем (потерян пакет с
        // marker): отбрасываем неполный кадр, чтобы не склеить его с новым.
        if !self.frame.is_empty() && header.timestamp != self.frame_timestamp {
            let delta = header.timestamp.wrapping_sub(self.frame_timestamp);
            if delta < 0x8000_0000 {
                self.frame.clear();
                self.frame_keyframe = false;
            } else {
                return Ok(None);
            }
        }
        if let Some(fu) = self.fu.as_ref() {
            if fu.timestamp != header.timestamp {
                self.fu = None;
            }
        }
        let nal_type = payload[0] & 0x1f;

        match nal_type {
            24 => {
                // STAP-A: [header][size][nal]...
                let mut offset = 1usize;
                while offset + 2 <= payload.len() {
                    let size = u16::from_be_bytes([payload[offset], payload[offset + 1]]) as usize;
                    offset += 2;
                    if size == 0 || offset + size > payload.len() {
                        break;
                    }
                    self.append_nal(&payload[offset..offset + size], header.timestamp);
                    offset += size;
                }
            }
            28 => {
                // FU-A: индикатор + фрагментный заголовок + данные
                if payload.len() < 2 {
                    return Err("FU-A packet without fragment header".to_string());
                }
                let fragment_header = payload[1];
                let start = (fragment_header & 0x80) != 0;
                let end = (fragment_header & 0x40) != 0;
                let original_type = fragment_header & 0x1f;
                if start {
                    if self.fu.is_some() {
                        self.stats.reordered = self.stats.reordered.wrapping_add(1);
                    }
                    let indicator = (payload[0] & 0xe0) | original_type;
                    let mut data = Vec::with_capacity(payload.len() - 1);
                    data.push(indicator);
                    data.extend_from_slice(&payload[2..]);
                    self.fu = Some(FuBuffer {
                        nal_type: original_type,
                        indicator,
                        data,
                        timestamp: header.timestamp,
                    });
                } else if let Some(fu) = self.fu.as_mut() {
                    if fu.nal_type == original_type && fu.timestamp == header.timestamp {
                        fu.data.extend_from_slice(&payload[2..]);
                        let _ = fu.indicator;
                    } else {
                        self.fu = None;
                    }
                }
                if end {
                    if let Some(fu) = self.fu.take() {
                        self.append_nal(&fu.data, header.timestamp);
                    }
                }
            }
            0 | 1..=23 => {
                self.append_nal(payload, header.timestamp);
            }
            _ => {
                // Неизвестный тип NAL пропускаем: поток может включать SEI/AUD.
            }
        }

        if header.marker {
            if self.frame.is_empty() {
                return Ok(None);
            }
            let video = DepacketizedVideo {
                annexb: std::mem::take(&mut self.frame),
                timestamp: self.frame_timestamp,
                keyframe: self.frame_keyframe,
                sequence: header.sequence,
            };
            self.frame_keyframe = false;
            return Ok(Some(video));
        }
        Ok(None)
    }

    fn append_nal(&mut self, nal: &[u8], timestamp: u32) {
        if nal.is_empty() {
            return;
        }
        if self.frame.is_empty() {
            self.frame_timestamp = timestamp;
        }
        let nal_type = h264_nal_type(nal);
        if matches!(nal_type, 7 | 8 | 5) {
            self.frame_keyframe = true;
        }
        self.frame.extend_from_slice(&[0, 0, 0, 1]);
        self.frame.extend_from_slice(nal);
    }
}

impl Default for H264RtpDepacketizer {
    fn default() -> Self {
        Self::new()
    }
}

/// Упаковщик Opus в RTP (RFC 7587, clock-rate 48000, стерео).
pub struct OpusRtpPacketizer {
    ssrc: u32,
    payload_type: u8,
    sequence: u16,
}

impl OpusRtpPacketizer {
    pub fn new(ssrc: u32) -> Self {
        Self {
            ssrc,
            payload_type: OPUS_PAYLOAD_TYPE,
            sequence: 0,
        }
    }

    pub fn packetize(&mut self, opus_packet: &[u8], timestamp: u32) -> Vec<u8> {
        let mut packet = Vec::with_capacity(RTP_HEADER_SIZE + opus_packet.len());
        write_rtp_header(
            &mut packet,
            self.payload_type,
            false,
            self.sequence,
            timestamp,
            self.ssrc,
        );
        packet.extend_from_slice(opus_packet);
        self.sequence = self.sequence.wrapping_add(1);
        packet
    }
}

/// Разобранный Opus RTP-пакет.
#[derive(Debug, Clone)]
pub struct DepacketizedAudio<'a> {
    pub payload: &'a [u8],
    pub timestamp: u32,
    pub sequence: u16,
}

pub fn depacketize_opus<'a>(packet: &'a [u8]) -> Result<DepacketizedAudio<'a>, String> {
    let parsed = parse_rtp(packet)?;
    if parsed.header.payload_type != OPUS_PAYLOAD_TYPE {
        return Err(format!(
            "expected Opus payload type {OPUS_PAYLOAD_TYPE}, got {}",
            parsed.header.payload_type
        ));
    }
    Ok(DepacketizedAudio {
        payload: parsed.payload,
        timestamp: parsed.header.timestamp,
        sequence: parsed.header.sequence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nal(nal_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut data = vec![0, 0, 0, 1, 0x60 | (nal_type & 0x1f)];
        data.extend_from_slice(payload);
        data
    }

    #[test]
    fn h264_small_nal_roundtrip() {
        let mut packetizer = H264RtpPacketizer::new(0x11223344);
        let mut depacketizer = H264RtpDepacketizer::new();
        let mut frame = nal(7, &[1, 2, 3]);
        frame.extend(nal(8, &[4, 5]));
        frame.extend(nal(5, &[9, 8, 7, 6]));

        let packets = packetizer.packetize(&frame, 90000);
        assert!(!packets.is_empty());
        let mut output = None;
        for (index, packet) in packets.iter().enumerate() {
            let parsed = parse_rtp(packet).unwrap();
            assert_eq!(parsed.header.payload_type, H264_PAYLOAD_TYPE);
            let _ = index;
            let maybe = depacketizer.push(packet, 1000 + index as u64 * 100).unwrap();
            if maybe.is_some() {
                output = maybe;
            }
        }
        let output = output.expect("frame must complete on marker");
        assert!(output.keyframe);
        assert_eq!(output.timestamp, 90000);
        let nals = split_annexb(&output.annexb);
        assert_eq!(nals.len(), 3);
        assert_eq!(h264_nal_type(nals[0]), 7);
        assert_eq!(h264_nal_type(nals[2]), 5);
        assert_eq!(depacketizer.stats().packets, packets.len() as u64);
    }

    #[test]
    fn h264_fragment_roundtrip() {
        let mut packetizer = H264RtpPacketizer::with_mtu(0x55667788, 900);
        let mut depacketizer = H264RtpDepacketizer::new();
        let payload: Vec<u8> = (0..4000u32).map(|value| (value % 251) as u8).collect();
        let mut frame = nal(7, &[0x42, 0x00, 0x1e]);
        frame.extend(nal(8, &[0xce, 0x3c, 0x80]));
        frame.extend(nal(5, &payload));
        let packets = packetizer.packetize(&frame, 45000);
        assert!(packets.len() > 4, "frame must split into FU-A");
        assert!(packets.iter().all(|packet| packet.len() <= 900));
        let mut output = None;
        for packet in &packets {
            if let Some(video) = depacketizer.push(packet, 5000).unwrap() {
                output = Some(video);
            }
        }
        let output = output.unwrap();
        assert!(output.keyframe);
        let nals = split_annexb(&output.annexb);
        assert_eq!(nals.len(), 3);
        assert_eq!(&nals[2][1..], payload.as_slice());
    }

    #[test]
    fn h264_repeats_parameters_before_keyframe() {
        let mut packetizer = H264RtpPacketizer::new(1);
        let key = {
            let mut frame = nal(7, &[1]);
            frame.extend(nal(8, &[2]));
            frame.extend(nal(5, &[3]));
            packetizer.packetize(&frame, 0)
        };
        let _ = key;
        let mut second_key = nal(5, &[4]);
        let packets = packetizer.packetize(&second_key, 3000);
        assert_eq!(packets.len(), 3, "SPS/PPS must repeat before IDR");
        let _ = &mut second_key;
    }

    #[test]
    fn depacketizer_discards_incomplete_frame_on_new_timestamp() {
        let mut rx = H264RtpDepacketizer::new();
        let sps = vec![0x67, 0x42, 0x00, 0x1e];
        let p1 = vec![0x41, 0x9a, 0x01, 0x02];
        let mut pkt1 = vec![0x80, 96, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0, 0, 0, 1];
        pkt1.extend_from_slice(&sps);
        rx.push(&pkt1, 0).unwrap();
        let mut pkt2 = vec![0x80, 96, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0, 0, 0, 1];
        pkt2.extend_from_slice(&p1);
        assert!(rx.push(&pkt2, 1000).unwrap().is_none());
        let idr = vec![0x65, 0x88, 0x84, 0x00];
        let mut pkt3 = vec![0x80, 96, 0x00, 0x03, 0x00, 0x00, 0x00, 0x02, 0, 0, 0, 1];
        pkt3.extend_from_slice(&idr);
        pkt3[1] = 0xe0; // marker
        let frame = rx.push(&pkt3, 2000).unwrap().expect("new frame must complete");
        assert!(frame.keyframe);
        assert!(!frame.annexb.windows(sps.len()).any(|w| w == sps.as_slice()));
        assert!(!frame.annexb.windows(p1.len()).any(|w| w == p1.as_slice()));
        assert!(frame.annexb.ends_with(&[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00]));
    }

    #[test]
    fn opus_roundtrip() {
        let mut packetizer = OpusRtpPacketizer::new(0xaabbccdd);
        let packet = packetizer.packetize(&[0xf8, 0xff, 0xfe, 1, 2, 3], 48000);
        let parsed = depacketize_opus(&packet).unwrap();
        assert_eq!(parsed.timestamp, 48000);
        assert_eq!(parsed.payload, &[0xf8, 0xff, 0xfe, 1, 2, 3]);
    }
}
