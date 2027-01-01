//! Удалённый геймпад: клиентский evdev-снимок → DataChannel → uinput на Host.
//!
//! Клиент использует существующую подсистему `crate::gamepad` (evdev +
//! RetroArch/SDL-раскладки), шлёт полное состояние с частотой до 250 Гц.
//! Host создаёт на каждого игрока отдельное виртуальное устройство
//! `/dev/uinput` (XInput/DirectInput-совместимый набор кнопок и осей),
//! проверяет Client ID/Session ID/Sequence и при потере связи немедленно
//! отпускает все кнопки/стики/триггеры.

use std::ffi::c_int;
use std::os::fd::RawFd;

use serde::{Deserialize, Serialize};

use crate::gamepad::{
    self, STREAM_BUTTON_ACCEPT, STREAM_BUTTON_BACK, STREAM_BUTTON_DOWN,
    STREAM_BUTTON_GUIDE, STREAM_BUTTON_LEFT, STREAM_BUTTON_LEFT_SHOULDER,
    STREAM_BUTTON_LEFT_STICK, STREAM_BUTTON_RIGHT, STREAM_BUTTON_RIGHT_SHOULDER,
    STREAM_BUTTON_RIGHT_STICK, STREAM_BUTTON_SELECT, STREAM_BUTTON_START,
    STREAM_BUTTON_UP, STREAM_BUTTON_X, STREAM_BUTTON_Y, StreamingGamepadState,
};
use crate::streaming::diagnostics::{stream_error, stream_log};

pub const PACKET_MAGIC: [u8; 4] = *b"PWG1";
pub const PACKET_SIZE: usize = 40;
pub const INPUT_RATE_HZ: u32 = 250;
/// Максимальное число слотов виртуальных контроллеров (4 клиента).
pub const MAX_SLOTS: usize = 4;

const MAX_STICK: i32 = 32767;
const MAX_TRIGGER: u16 = 32767;

/// Полный снимок геймпада с идентификацией и номером последовательности.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GamepadPacket {
    pub client_id: u32,
    pub session_id: u32,
    pub sequence: u32,
    pub timestamp_ms: u64,
    pub buttons: u32,
    /// Стики −32767..32767.
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
    /// Триггеры 0..32767.
    pub left_trigger: u16,
    pub right_trigger: u16,
}

fn to_i16(value: f32) -> i16 {
    (value.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

fn to_trigger(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * f32::from(i16::MAX)).round() as u16
}

impl GamepadPacket {
    pub fn from_state(
        client_id: u32,
        session_id: u32,
        sequence: u32,
        timestamp_ms: u64,
        state: &StreamingGamepadState,
    ) -> Self {
        Self {
            client_id,
            session_id,
            sequence,
            timestamp_ms,
            buttons: state.buttons,
            left_x: to_i16(state.left_x),
            left_y: to_i16(state.left_y),
            right_x: to_i16(state.right_x),
            right_y: to_i16(state.right_y),
            left_trigger: to_trigger(state.left_trigger),
            right_trigger: to_trigger(state.right_trigger),
        }
    }

    /// Нейтральное состояние (аварийное отпускание всех органов управления).
    pub fn neutral(client_id: u32, session_id: u32, sequence: u32, timestamp_ms: u64) -> Self {
        Self {
            client_id,
            session_id,
            sequence,
            timestamp_ms,
            buttons: 0,
            left_x: 0,
            left_y: 0,
            right_x: 0,
            right_y: 0,
            left_trigger: 0,
            right_trigger: 0,
        }
    }

    pub fn encode(&self) -> [u8; PACKET_SIZE] {
        let mut out = [0u8; PACKET_SIZE];
        out[0..4].copy_from_slice(&PACKET_MAGIC);
        out[4..8].copy_from_slice(&self.client_id.to_le_bytes());
        out[8..12].copy_from_slice(&self.session_id.to_le_bytes());
        out[12..16].copy_from_slice(&self.sequence.to_le_bytes());
        out[16..24].copy_from_slice(&self.timestamp_ms.to_le_bytes());
        out[24..28].copy_from_slice(&self.buttons.to_le_bytes());
        out[28..30].copy_from_slice(&self.left_x.to_le_bytes());
        out[30..32].copy_from_slice(&self.left_y.to_le_bytes());
        out[32..34].copy_from_slice(&self.right_x.to_le_bytes());
        out[34..36].copy_from_slice(&self.right_y.to_le_bytes());
        out[36..38].copy_from_slice(&self.left_trigger.to_le_bytes());
        out[38..40].copy_from_slice(&self.right_trigger.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, String> {
        if data.len() != PACKET_SIZE {
            return Err(format!(
                "gamepad packet: expected {PACKET_SIZE} bytes, got {}",
                data.len()
            ));
        }
        if data[0..4] != PACKET_MAGIC {
            return Err("gamepad packet: invalid magic".to_string());
        }
        let u32_at = |offset: usize| {
            u32::from_le_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]])
        };
        let u16_at = |offset: usize| u16::from_le_bytes([data[offset], data[offset + 1]]);
        let i16_at = |offset: usize| i16::from_le_bytes([data[offset], data[offset + 1]]);
        let timestamp_ms = u64::from_le_bytes([
            data[16], data[17], data[18], data[19], data[20], data[21], data[22], data[23],
        ]);
        let packet = Self {
            client_id: u32_at(4),
            session_id: u32_at(8),
            sequence: u32_at(12),
            timestamp_ms,
            buttons: u32_at(24),
            left_x: i16_at(28),
            left_y: i16_at(30),
            right_x: i16_at(32),
            right_y: i16_at(34),
            left_trigger: u16_at(36),
            right_trigger: u16_at(38),
        };
        // Ограничение допустимых значений осей/триггеров (защита от мусора).
        if packet.left_trigger > MAX_TRIGGER || packet.right_trigger > MAX_TRIGGER {
            return Err("gamepad packet: trigger out of range".to_string());
        }
        Ok(packet)
    }
}

/// Проверка порядка пакетов: старые/повторные sequence игнорируются.
#[derive(Debug, Default)]
pub struct SequenceValidator {
    last: Option<u32>,
}

impl SequenceValidator {
    pub fn accept(&mut self, sequence: u32) -> bool {
        match self.last {
            None => {
                self.last = Some(sequence);
                true
            }
            Some(last) => {
                let delta = sequence.wrapping_sub(last);
                if delta == 0 || delta >= 0x8000_0000 {
                    false
                } else {
                    self.last = Some(sequence);
                    true
                }
            }
        }
    }

    pub fn reset(&mut self) {
        self.last = None;
    }
}

/* ───────────────────── Linux uinput ───────────────────── */

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;

const BUS_USB: u16 = 0x03;

const fn ioc(dir: u64, ty: u8, nr: u8, size: usize) -> libc::c_ulong {
    ((dir << 30) | ((size as u64) << 16) | ((ty as u64) << 8) | nr as u64) as libc::c_ulong
}

const UI_DEV_CREATE: libc::c_ulong = ioc(0, b'U', 1, 0);
const UI_DEV_DESTROY: libc::c_ulong = ioc(0, b'U', 2, 0);
const UI_DEV_SETUP: libc::c_ulong = ioc(1, b'U', 3, std::mem::size_of::<UinputSetup>());
const UI_ABS_SETUP: libc::c_ulong = ioc(1, b'U', 4, std::mem::size_of::<UinputAbsSetup>());
const UI_SET_EVBIT: libc::c_ulong = ioc(1, b'U', 100, std::mem::size_of::<c_int>());
const UI_SET_KEYBIT: libc::c_ulong = ioc(1, b'U', 101, std::mem::size_of::<c_int>());
const UI_SET_ABSBIT: libc::c_ulong = ioc(1, b'U', 103, std::mem::size_of::<c_int>());

#[repr(C)]
#[derive(Clone, Copy)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InputAbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct UinputAbsSetup {
    code: u16,
    absinfo: InputAbsInfo,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InputEvent {
    time: libc::timeval,
    type_: u16,
    code: u16,
    value: i32,
}

const BUTTON_CODES: [(u32, u16); 11] = [
    (STREAM_BUTTON_ACCEPT, BTN_SOUTH),
    (STREAM_BUTTON_BACK, BTN_EAST),
    (STREAM_BUTTON_X, BTN_WEST),
    (STREAM_BUTTON_Y, BTN_NORTH),
    (STREAM_BUTTON_LEFT_SHOULDER, BTN_TL),
    (STREAM_BUTTON_RIGHT_SHOULDER, BTN_TR),
    (STREAM_BUTTON_LEFT_STICK, BTN_THUMBL),
    (STREAM_BUTTON_RIGHT_STICK, BTN_THUMBR),
    (STREAM_BUTTON_SELECT, BTN_SELECT),
    (STREAM_BUTTON_START, BTN_START),
    (STREAM_BUTTON_GUIDE, BTN_MODE),
];

/// Установить состояние осей/кнопок на виртуальном устройстве (сравнение со
/// снимком, чтобы не генерировать лишний поток событий).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct AppliedState {
    buttons: u32,
    left_x: i32,
    left_y: i32,
    right_x: i32,
    right_y: i32,
    left_trigger: i32,
    right_trigger: i32,
    hat_x: i32,
    hat_y: i32,
}

fn packet_state(packet: &GamepadPacket) -> AppliedState {
    let left_x = i32::from(packet.left_x);
    let left_y = -i32::from(packet.left_y); // evdev Y растёт вниз
    let right_x = i32::from(packet.right_x);
    let right_y = -i32::from(packet.right_y);
    let hat_x = i32::from(packet.buttons & STREAM_BUTTON_RIGHT != 0)
        - i32::from(packet.buttons & STREAM_BUTTON_LEFT != 0);
    let hat_y = i32::from(packet.buttons & STREAM_BUTTON_DOWN != 0)
        - i32::from(packet.buttons & STREAM_BUTTON_UP != 0);
    let _ = (STREAM_BUTTON_ACCEPT, STREAM_BUTTON_BACK, STREAM_BUTTON_GUIDE);
    AppliedState {
        buttons: packet.buttons,
        left_x,
        left_y,
        right_x,
        right_y,
        left_trigger: i32::from(packet.left_trigger) * 255 / i32::from(MAX_TRIGGER).max(1),
        right_trigger: i32::from(packet.right_trigger) * 255 / i32::from(MAX_TRIGGER).max(1),
        hat_x,
        hat_y,
    }
}

fn abs_setup(code: u16, minimum: i32, maximum: i32) -> UinputAbsSetup {
    UinputAbsSetup {
        code,
        absinfo: InputAbsInfo {
            value: if minimum < 0 && maximum > 0 { 0 } else { minimum },
            minimum,
            maximum,
            fuzz: 0,
            flat: 0,
            resolution: 0,
        },
    }
}

/// Виртуальный XInput-совместимый контроллер Host для одного слота.
pub struct VirtualGamepad {
    fd: RawFd,
    slot: u8,
    name: String,
    applied: AppliedState,
    alive: bool,
    events_sent: u64,
}

impl VirtualGamepad {
    pub fn open(slot: u8) -> Result<Self, String> {
        if usize::from(slot) >= MAX_SLOTS {
            return Err(format!("virtual gamepad slot {slot} out of range"));
        }
        let path = std::ffi::CString::new("/dev/uinput").unwrap();
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let reason = std::io::Error::last_os_error();
            let message = format!(
                "virtual gamepad: /dev/uinput unavailable ({reason}). \
                 Write access to /dev/uinput is required (input or uinput group)"
            );
            stream_error("gamepad", &message);
            return Err(message);
        }
        let name = format!("ProteWine Virtual Gamepad {}", u32::from(slot) + 1);
        let outcome = (|| -> Result<Self, String> {
            let mut setup = UinputSetup {
                id: InputId {
                    bustype: BUS_USB,
                    vendor: 0x045e,
                    product: 0x02d1,
                    version: 0x0114,
                },
                name: [0u8; 80],
                ff_effects_max: 0,
            };
            let bytes = name.as_bytes();
            let take = bytes.len().min(79);
            setup.name[..take].copy_from_slice(&bytes[..take]);
            ioctl_ptr(fd, UI_DEV_SETUP, &setup, "UI_DEV_SETUP")?;

            ioctl_arg(fd, UI_SET_EVBIT, i32::from(EV_KEY), "UI_SET_EVBIT(EV_KEY)")?;
            ioctl_arg(fd, UI_SET_EVBIT, i32::from(EV_ABS), "UI_SET_EVBIT(EV_ABS)")?;
            ioctl_arg(fd, UI_SET_EVBIT, i32::from(EV_SYN), "UI_SET_EVBIT(EV_SYN)")?;
            for (_, code) in BUTTON_CODES {
                ioctl_arg(fd, UI_SET_KEYBIT, i32::from(code), "UI_SET_KEYBIT")?;
            }
            for (code, minimum, maximum) in [
                (ABS_X, -MAX_STICK, MAX_STICK),
                (ABS_Y, -MAX_STICK, MAX_STICK),
                (ABS_RX, -MAX_STICK, MAX_STICK),
                (ABS_RY, -MAX_STICK, MAX_STICK),
                (ABS_Z, 0, 255),
                (ABS_RZ, 0, 255),
                (ABS_HAT0X, -1, 1),
                (ABS_HAT0Y, -1, 1),
            ] {
                ioctl_arg(fd, UI_SET_ABSBIT, i32::from(code), "UI_SET_ABSBIT")?;
                let setup = abs_setup(code, minimum, maximum);
                ioctl_ptr(fd, UI_ABS_SETUP, &setup, "UI_ABS_SETUP")?;
            }
            if unsafe { libc::ioctl(fd, UI_DEV_CREATE) } < 0 {
                return Err(format!(
                    "virtual gamepad: UI_DEV_CREATE: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(Self {
                fd,
                slot,
                name: name.clone(),
                applied: AppliedState::default(),
                alive: true,
                events_sent: 0,
            })
        })();
        match outcome {
            Ok(device) => {
                stream_log(
                    "gamepad",
                    &format!("created virtual controller \"{}\" (slot {})", device.name, slot),
                );
                Ok(device)
            }
            Err(error) => {
                unsafe { libc::close(fd) };
                stream_error("gamepad", &error);
                Err(error)
            }
        }
    }

    pub fn slot(&self) -> u8 {
        self.slot
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Применить пакет клиента и отправить изменившиеся evdev-события.
    pub fn apply(&mut self, packet: &GamepadPacket) -> Result<(), String> {
        if !self.alive {
            return Err("virtual gamepad already closed".to_string());
        }
        let next = packet_state(packet);
        if next == self.applied {
            return Ok(());
        }
        let prev = self.applied;
        let mut events = Vec::with_capacity(24);
        if next.left_x != prev.left_x {
            events.push(key_abs(ABS_X, next.left_x));
        }
        if next.left_y != prev.left_y {
            events.push(key_abs(ABS_Y, next.left_y));
        }
        if next.right_x != prev.right_x {
            events.push(key_abs(ABS_RX, next.right_x));
        }
        if next.right_y != prev.right_y {
            events.push(key_abs(ABS_RY, next.right_y));
        }
        if next.left_trigger != prev.left_trigger {
            events.push(key_abs(ABS_Z, next.left_trigger));
        }
        if next.right_trigger != prev.right_trigger {
            events.push(key_abs(ABS_RZ, next.right_trigger));
        }
        if next.hat_x != prev.hat_x {
            events.push(key_abs(ABS_HAT0X, next.hat_x));
        }
        if next.hat_y != prev.hat_y {
            events.push(key_abs(ABS_HAT0Y, next.hat_y));
        }
        for (bit, code) in BUTTON_CODES {
            let before = prev.buttons & bit != 0;
            let after = next.buttons & bit != 0;
            if before != after {
                events.push(key_key(code, i32::from(after)));
            }
        }
        // Всегда добавляем SYN_REPORT, чтобы изменения стали атомарными.
        events.push(InputEvent {
            time: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            type_: EV_SYN,
            code: SYN_REPORT,
            value: 0,
        });
        self.write_events(&events)?;
        self.applied = next;
        self.events_sent += events.len() as u64;
        Ok(())
    }

    /// Немедленно отпустить все кнопки/триггеры и вернуть стики в центр.
    pub fn release_all(&mut self) {
        if !self.alive {
            return;
        }
        let neutral = Self::neutral_for(&self.applied);
        let _ = self.write_events(&neutral);
        self.applied = AppliedState::default();
    }

    fn neutral_for(_prev: &AppliedState) -> Vec<InputEvent> {
        let mut events = Vec::with_capacity(24);
        let axes: [(u16, i32, i32); 8] = [
            (ABS_X, 0, 0),
            (ABS_Y, 0, 0),
            (ABS_RX, 0, 0),
            (ABS_RY, 0, 0),
            (ABS_Z, 0, 0),
            (ABS_RZ, 0, 0),
            (ABS_HAT0X, 0, 0),
            (ABS_HAT0Y, 0, 0),
        ];
        for (code, value, _) in axes {
            events.push(key_abs(code, value));
        }
        for (_, code) in BUTTON_CODES {
            events.push(key_key(code, 0));
        }
        events.push(InputEvent {
            time: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            type_: EV_SYN,
            code: SYN_REPORT,
            value: 0,
        });
        events
    }

    fn write_events(&self, events: &[InputEvent]) -> Result<(), String> {
        let bytes = unsafe {
            std::slice::from_raw_parts(
                events.as_ptr() as *const u8,
                events.len() * std::mem::size_of::<InputEvent>(),
            )
        };
        let written = unsafe { libc::write(self.fd, bytes.as_ptr() as *const libc::c_void, bytes.len()) };
        if written < 0 {
            let error = format!("uinput write: {}", std::io::Error::last_os_error());
            stream_error("gamepad", &error);
            Err(error)
        } else {
            Ok(())
        }
    }

    pub fn events_sent(&self) -> u64 {
        self.events_sent
    }
}

fn key_abs(code: u16, value: i32) -> InputEvent {
    InputEvent {
        time: libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        },
        type_: EV_ABS,
        code,
        value,
    }
}

fn key_key(code: u16, value: i32) -> InputEvent {
    InputEvent {
        time: libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        },
        type_: EV_KEY,
        code,
        value,
    }
}

fn ioctl_arg(fd: RawFd, request: libc::c_ulong, value: i32, label: &str) -> Result<(), String> {
    if unsafe { libc::ioctl(fd, request, libc::c_ulong::from(value as u32)) } < 0 {
        Err(format!(
            "uinput {label}: {}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

fn ioctl_ptr<T>(fd: RawFd, request: libc::c_ulong, value: &T, label: &str) -> Result<(), String> {
    if unsafe { libc::ioctl(fd, request, value as *const T) } < 0 {
        Err(format!(
            "uinput {label}: {}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

impl Drop for VirtualGamepad {
    fn drop(&mut self) {
        if self.alive {
            self.release_all();
            unsafe {
                let _ = libc::ioctl(self.fd, UI_DEV_DESTROY);
                let _ = libc::close(self.fd);
            }
            self.alive = false;
        }
    }
}

/// Проверка наличия /dev/uinput для диагностики без создания устройства.
pub fn uinput_available() -> bool {
    let path = std::ffi::CString::new("/dev/uinput").unwrap();
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
    if fd >= 0 {
        unsafe { libc::close(fd) };
        true
    } else {
        false
    }
}

/// Хеш идентификаторов клиента/сессии для заголовка пакета (u32).
pub fn id_hash(text: &str) -> u32 {
    crc32fast::hash(text.as_bytes())
}

/// Собрать актуальный снимок выбранного локального геймпада (Client).
pub fn capture_local_state(device_id: Option<&str>) -> Option<StreamingGamepadState> {
    let _ = gamepad::poll();
    gamepad::streaming_state(device_id)
}

/// Проверить пакет Host: magic/размеры (уже в decode), Client ID и Session ID.
pub fn validate_packet(
    packet: &GamepadPacket,
    expected_client_id: u32,
    expected_session_id: u32,
    validator: &mut SequenceValidator,
) -> bool {
    if packet.client_id != expected_client_id || packet.session_id != expected_session_id {
        return false;
    }
    validator.accept(packet.sequence)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_roundtrip_and_validation() {
        let state = StreamingGamepadState {
            device_id: "dev".to_string(),
            name: "Pad".to_string(),
            buttons: STREAM_BUTTON_ACCEPT | STREAM_BUTTON_START,
            left_x: 0.5,
            left_y: -0.25,
            right_x: -1.0,
            right_y: 1.0,
            left_trigger: 1.0,
            right_trigger: 0.25,
        };
        let packet = GamepadPacket::from_state(11, 22, 7, 1234, &state);
        let encoded = packet.encode();
        assert_eq!(encoded.len(), PACKET_SIZE);
        let decoded = GamepadPacket::decode(&encoded).unwrap();
        assert_eq!(decoded, packet);
        assert!(decoded.left_x > 16000 && decoded.left_x < 17000);
        assert_eq!(decoded.left_trigger, 32767);
    }

    #[test]
    fn decode_rejects_wrong_magic_and_trigger() {
        let mut raw = [0u8; PACKET_SIZE];
        raw[0..4].copy_from_slice(b"XXXX");
        assert!(GamepadPacket::decode(&raw).is_err());
        let mut raw = GamepadPacket::neutral(1, 2, 3, 4).encode();
        raw[0..4].copy_from_slice(&PACKET_MAGIC);
        raw[36..38].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(GamepadPacket::decode(&raw).is_err());
    }

    #[test]
    fn sequence_ignores_old_and_bad_ids() {
        let mut validator = SequenceValidator::default();
        assert!(validator.accept(1));
        assert!(validator.accept(2));
        assert!(!validator.accept(2));
        assert!(!validator.accept(1));
        assert!(validator.accept(5));
        assert!(!validator.accept(4));
        assert!(!validator.accept(3));
        assert!(validator.accept(6));

        let packet = GamepadPacket::neutral(100, 200, 1, 0);
        let mut v = SequenceValidator::default();
        assert!(validate_packet(&packet, 100, 200, &mut v));
        assert!(!validate_packet(&packet, 99, 200, &mut v));
        assert!(!validate_packet(&packet, 100, 201, &mut v));
        assert!(!validate_packet(&packet, 100, 200, &mut v));
    }

    #[test]
    fn applied_state_maps_dpad_and_y() {
        let packet = GamepadPacket {
            left_x: 32767,
            left_y: 32767,
            right_trigger: 32767,
            buttons: STREAM_BUTTON_UP | STREAM_BUTTON_RIGHT,
            ..GamepadPacket::neutral(1, 1, 1, 0)
        };
        let state = packet_state(&packet);
        assert_eq!(state.left_x, 32767);
        assert_eq!(state.left_y, -32767);
        assert_eq!(state.hat_x, 1);
        assert_eq!(state.hat_y, -1);
        assert_eq!(state.right_trigger, 255);
    }

    #[test]
    fn id_hash_is_stable() {
        assert_eq!(id_hash("session-1"), id_hash("session-1"));
        assert_ne!(id_hash("client-a"), id_hash("client-b"));
    }
}
