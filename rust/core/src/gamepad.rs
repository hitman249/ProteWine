//! Геймпады Linux (`evdev`) и раскладки RetroArch `joypad-autoconfig`.
//!
//! Устройство читается через `/dev/input/event*`: кнопки и оси нумеруются
//! ровно так же, как это делает драйвер `udev_joypad` RetroArch. Файлы
//! `*.cfg` из `retroarch-joypad-autoconfig` разбираются в Rust и сопоставляются
//! с устройством по имени и VID/PID. Пользовательские действия (`up`, `down`,
//! `accept`…) считаются из RetroPad-раскладки, поэтому новая раскладка в
//! апстриме подхватывается без изменения кода.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;

const EV_BITS_BYTES: usize = 8;
const KEY_BITS_BYTES: usize = 96;
const ABS_BITS_BYTES: usize = 8;

const KEY_UP: u32 = 103;
const KEY_DOWN: u32 = 108;
const BTN_MISC: u32 = 0x100;
const KEY_MAX_CODE: u32 = 0x2ff;
const ABS_MAX_CODE: u16 = 0x3f;
const ABS_MISC: u16 = 0x28;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;
const ABS_HAT3Y: u16 = 0x17;

const BTN_JOYSTICK: u32 = 0x120;
const BTN_GAMEPAD: u32 = 0x130;
const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;
const BTN_TRIGGER_HAPPY: u32 = 0x2c0;
const BTN_TRIGGER_HAPPY_END: u32 = 0x2e7;

const REL_X: usize = 0;
const REL_Y: usize = 1;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_MAX: u16 = 0x3f;
/// Удержание крестовины/стика: повтор как у клавиатуры.
const AXIS_THRESHOLD: f32 = 0.5;
/// Отклонение аналоговой оси от исходного положения для захвата в перенастройке.
const CAPTURE_AXIS_RATIO: f32 = 0.5;
/// Как часто пересканируем `/dev/input` в активном окне (горячее подключение).
const RESCAN_INTERVAL: Duration = Duration::from_millis(750);

const EVENT_SIZE: usize = 24;

const DIR_UP_KEYS: &[&str] = &[
    "input_up_btn",
    "input_up_axis",
    "input_l_y_minus_axis",
    "input_l_y_minus_btn",
];
const DIR_DOWN_KEYS: &[&str] = &[
    "input_down_btn",
    "input_down_axis",
    "input_l_y_plus_axis",
    "input_l_y_plus_btn",
];
const DIR_LEFT_KEYS: &[&str] = &[
    "input_left_btn",
    "input_left_axis",
    "input_l_x_minus_axis",
    "input_l_x_minus_btn",
];
const DIR_RIGHT_KEYS: &[&str] = &[
    "input_right_btn",
    "input_right_axis",
    "input_l_x_plus_axis",
    "input_l_x_plus_btn",
];
const A_BUTTON_KEYS: &[&str] = &["input_a_btn", "input_a_axis"];
const B_BUTTON_KEYS: &[&str] = &["input_b_btn", "input_b_axis"];
const START_KEYS: &[&str] = &["input_start_btn", "input_start_axis"];
const SHOULDER_LEFT_KEYS: &[&str] = &["input_l_btn", "input_l_axis"];
const SHOULDER_RIGHT_KEYS: &[&str] = &["input_r_btn", "input_r_axis"];
const X_BUTTON_KEYS: &[&str] = &["input_x_btn", "input_x_axis"];
const Y_BUTTON_KEYS: &[&str] = &["input_y_btn", "input_y_axis"];
const SELECT_KEYS: &[&str] = &["input_select_btn", "input_select_axis"];
const GUIDE_KEYS: &[&str] = &["input_menu_toggle_btn", "input_menu_toggle"];
const LEFT_STICK_KEYS: &[&str] = &["input_l3_btn", "input_l3_axis"];
const RIGHT_STICK_KEYS: &[&str] = &["input_r3_btn", "input_r3_axis"];
const LEFT_TRIGGER_KEYS: &[&str] = &["input_l2_btn", "input_l2_axis"];
const RIGHT_TRIGGER_KEYS: &[&str] = &["input_r2_btn", "input_r2_axis"];

/// Кнопки, у которых профиль RetroArch задаёт физическую маркировку.
const LABEL_KEYS: &[&str] = &[
    "input_b_btn",
    "input_a_btn",
    "input_y_btn",
    "input_x_btn",
    "input_start_btn",
    "input_select_btn",
    "input_l_btn",
    "input_r_btn",
    "input_l2_btn",
    "input_r2_btn",
    "input_l2_axis",
    "input_r2_axis",
    "input_l3_btn",
    "input_r3_btn",
    "input_l3_axis",
    "input_r3_axis",
    "input_up_btn",
    "input_down_btn",
    "input_left_btn",
    "input_right_btn",
    "input_up_axis",
    "input_down_axis",
    "input_left_axis",
    "input_right_axis",
    "input_l_x_plus_axis",
    "input_l_x_minus_axis",
    "input_l_y_plus_axis",
    "input_l_y_minus_axis",
    "input_r_x_plus_axis",
    "input_r_x_minus_axis",
    "input_r_y_plus_axis",
    "input_r_y_minus_axis",
    "input_menu_toggle_btn",
    "input_menu_toggle",
];

/// Список устройств, которые udev помечает как джойстик, но они не являются
/// контроллерами: SDL blacklist (`linux_not_joystick.h` в RetroArch).
const NOT_JOYSTICK_IDS: &[(u16, u16)] = &[
    (0x045e, 0x009d),
    (0x045e, 0x00b0),
    (0x045e, 0x00b4),
    (0x045e, 0x0730),
    (0x045e, 0x0745),
    (0x045e, 0x0748),
    (0x045e, 0x0750),
    (0x045e, 0x0768),
    (0x045e, 0x0773),
    (0x045e, 0x07a5),
    (0x045e, 0x07b2),
    (0x045e, 0x0800),
    (0x046d, 0xc30a),
    (0x04d9, 0x8008),
    (0x04d9, 0x8009),
    (0x04d9, 0xa0df),
    (0x04d9, 0xa292),
    (0x04d9, 0xa293),
    (0x04f2, 0xa13c),
    (0x056a, 0x0010),
    (0x056a, 0x0011),
    (0x056a, 0x0012),
    (0x056a, 0x0013),
    (0x056a, 0x0014),
    (0x056a, 0x0015),
    (0x056a, 0x0016),
    (0x056a, 0x0017),
    (0x056a, 0x0018),
    (0x056a, 0x0019),
    (0x056a, 0x00d1),
    (0x056a, 0x030e),
    (0x09da, 0x054f),
    (0x09da, 0x1410),
    (0x09da, 0x3043),
    (0x09da, 0x31b5),
    (0x09da, 0x3997),
    (0x09da, 0x3f8b),
    (0x09da, 0x51f4),
    (0x09da, 0x5589),
    (0x09da, 0x7b22),
    (0x09da, 0x7f2d),
    (0x09da, 0x8090),
    (0x09da, 0x9033),
    (0x09da, 0x9066),
    (0x09da, 0x9090),
    (0x09da, 0x90c0),
    (0x09da, 0xf012),
    (0x09da, 0xf32a),
    (0x09da, 0xf613),
    (0x09da, 0xf624),
    (0x0e6f, 0x018a),
    (0x1532, 0x0266),
    (0x1532, 0x0282),
    (0x1b1c, 0x1b3c),
    (0x1d57, 0xad03),
    (0x1e7d, 0x2e4a),
    (0x20a0, 0x422d),
    (0x20d6, 0x0002),
    (0x2516, 0x001f),
    (0x2516, 0x0028),
    (0x256c, 0x006d),
    (0x256c, 0x006e),
    (0x26ce, 0x01a2),
    (0x3297, 0x1969),
    (0x3434, 0x0121),
    (0x3434, 0x0163),
    (0x3434, 0x0211),
    (0x3434, 0x02a0),
    (0x3434, 0x0353),
    (0x3434, 0xd030),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    LeftShoulder,
    LeftTrigger,
    LeftStick,
    RightShoulder,
    RightTrigger,
    RightStick,
    Accept,
    Back,
    X,
    Y,
    LeftStickX,
    LeftStickY,
    RightStickX,
    RightStickY,
    Start,
    Select,
    Guide,
}

impl Action {
    /// Порядок совпадает с порядком действий в попапе перенастройки.
    const ALL: [Action; 21] = [
        Action::Up,
        Action::Down,
        Action::Left,
        Action::Right,
        Action::LeftShoulder,
        Action::LeftTrigger,
        Action::LeftStick,
        Action::RightShoulder,
        Action::RightTrigger,
        Action::RightStick,
        Action::Accept,
        Action::Back,
        Action::X,
        Action::Y,
        Action::LeftStickX,
        Action::LeftStickY,
        Action::RightStickX,
        Action::RightStickY,
        Action::Start,
        Action::Select,
        Action::Guide,
    ];

    const COUNT: usize = Self::ALL.len();

    fn index(self) -> usize {
        match self {
            Action::Up => 0,
            Action::Down => 1,
            Action::Left => 2,
            Action::Right => 3,
            Action::LeftShoulder => 4,
            Action::LeftTrigger => 5,
            Action::LeftStick => 6,
            Action::RightShoulder => 7,
            Action::RightTrigger => 8,
            Action::RightStick => 9,
            Action::Accept => 10,
            Action::Back => 11,
            Action::X => 12,
            Action::Y => 13,
            Action::LeftStickX => 14,
            Action::LeftStickY => 15,
            Action::RightStickX => 16,
            Action::RightStickY => 17,
            Action::Start => 18,
            Action::Select => 19,
            Action::Guide => 20,
        }
    }

    /// Действия, чей выход в SDL — ось (стик/триггер), а не кнопка.
    fn is_axis_control(self) -> bool {
        matches!(
            self,
            Action::LeftTrigger
                | Action::RightTrigger
                | Action::LeftStickX
                | Action::LeftStickY
                | Action::RightStickX
                | Action::RightStickY
        )
    }

    fn from_name(name: &str) -> Option<Action> {
        match name.to_ascii_lowercase().as_str() {
            "up" => Some(Action::Up),
            "down" => Some(Action::Down),
            "left" => Some(Action::Left),
            "right" => Some(Action::Right),
            "accept" | "a" | "confirm" => Some(Action::Accept),
            "back" | "b" | "cancel" => Some(Action::Back),
            "x" => Some(Action::X),
            "y" => Some(Action::Y),
            "leftshoulder" | "left_shoulder" | "l1" => Some(Action::LeftShoulder),
            "rightshoulder" | "right_shoulder" | "r1" => Some(Action::RightShoulder),
            "lefttrigger" | "left_trigger" | "l2" => Some(Action::LeftTrigger),
            "righttrigger" | "right_trigger" | "r2" => Some(Action::RightTrigger),
            "leftstick" | "left_stick" | "l3" => Some(Action::LeftStick),
            "rightstick" | "right_stick" | "r3" => Some(Action::RightStick),
            "start" => Some(Action::Start),
            "select" => Some(Action::Select),
            "guide" | "home" | "mode" => Some(Action::Guide),
            "leftstickx" | "left_stick_x" | "leftx" | "lx" => Some(Action::LeftStickX),
            "leftsticky" | "left_stick_y" | "lefty" | "ly" => Some(Action::LeftStickY),
            "rightstickx" | "right_stick_x" | "rightx" | "rx" => Some(Action::RightStickX),
            "rightsticky" | "right_stick_y" | "righty" | "ry" => Some(Action::RightStickY),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BindingSpec {
    Button { code: u16 },
    Axis { code: u16, sign: i8 },
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MappingConfigFile {
    #[serde(default)]
    devices: Vec<MappingConfigDevice>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MappingConfigDevice {
    #[serde(default)]
    key: String,
    #[serde(default)]
    actions: HashMap<String, BindingSpec>,
}

/// Переопределения действий для одного устройства: индекс — `Action::index()`.
type ActionOverrides = [Option<DirectBinding>; Action::COUNT];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GamepadDevice {
    pub id: String,
    /// Стабильный ключ устройства для пользовательской раскладки (`vid:pid` или имя).
    pub key: String,
    pub name: String,
    pub device_name: String,
    pub profile: Option<String>,
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub bus_type: u16,
    pub version_id: u16,
    pub fallback: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionEvent {
    pub device_id: String,
    pub action: Action,
    pub pressed: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    Connected,
    Disconnected,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GamepadChange {
    pub kind: ChangeKind,
    pub device: GamepadDevice,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturedBinding {
    pub device_id: String,
    pub binding: BindingSpec,
}

/// Полный снимок состояния контроллера для удалённой игры (Streaming).
/// Кнопки упакованы в биты, стики/триггеры нормализованы: стики −1..1,
/// триггеры 0..1. Используется существующей подсистемой evdev/раскладок.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamingGamepadState {
    pub device_id: String,
    pub name: String,
    /// Битовая маска кнопок (см. `STREAM_BUTTON_*`).
    pub buttons: u32,
    pub left_x: f32,
    pub left_y: f32,
    pub right_x: f32,
    pub right_y: f32,
    pub left_trigger: f32,
    pub right_trigger: f32,
}

pub const STREAM_BUTTON_ACCEPT: u32 = 1 << 0;
pub const STREAM_BUTTON_BACK: u32 = 1 << 1;
pub const STREAM_BUTTON_X: u32 = 1 << 2;
pub const STREAM_BUTTON_Y: u32 = 1 << 3;
pub const STREAM_BUTTON_LEFT_SHOULDER: u32 = 1 << 4;
pub const STREAM_BUTTON_RIGHT_SHOULDER: u32 = 1 << 5;
pub const STREAM_BUTTON_LEFT_STICK: u32 = 1 << 6;
pub const STREAM_BUTTON_RIGHT_STICK: u32 = 1 << 7;
pub const STREAM_BUTTON_START: u32 = 1 << 8;
pub const STREAM_BUTTON_SELECT: u32 = 1 << 9;
pub const STREAM_BUTTON_GUIDE: u32 = 1 << 10;
pub const STREAM_BUTTON_UP: u32 = 1 << 11;
pub const STREAM_BUTTON_DOWN: u32 = 1 << 12;
pub const STREAM_BUTTON_LEFT: u32 = 1 << 13;
pub const STREAM_BUTTON_RIGHT: u32 = 1 << 14;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PollReport {
    pub events: Vec<ActionEvent>,
    pub changes: Vec<GamepadChange>,
    /// Идёт захват следующей кнопки для переназначения.
    pub capturing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captured: Option<CapturedBinding>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionBindingReport {
    pub action: Action,
    pub label: String,
    pub default_label: String,
    pub overridden: bool,
    pub binding: Option<BindingSpec>,
    pub default_binding: Option<BindingSpec>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DescribeDevice {
    pub id: String,
    pub key: String,
    pub name: String,
    pub device_name: String,
    pub profile: Option<String>,
    pub fallback: bool,
    pub vendor_id: u16,
    pub product_id: u16,
    pub bus_type: u16,
    pub version_id: u16,
    pub actions: Vec<ActionBindingReport>,
    pub sdl_mappings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DescribeReport {
    pub devices: Vec<DescribeDevice>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectReport {
    pub devices: Vec<GamepadDevice>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct InputAbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct InputEvent {
    _time: libc::timeval,
    type_: u16,
    code: u16,
    value: i32,
}

const _: () = assert!(std::mem::size_of::<InputEvent>() == EVENT_SIZE);

const fn ev_ioctl(nr: u8, size: usize) -> libc::c_ulong {
    // _IOC(_IOC_READ, 'E', nr, size): чтение структуры из evdev.
    ((2u64 << 30) | ((size as u64) << 16) | ((b'E' as u64) << 8) | nr as u64) as libc::c_ulong
}

fn eviocg_name(len: usize) -> libc::c_ulong {
    ev_ioctl(0x06, len)
}

fn eviocg_id() -> libc::c_ulong {
    ev_ioctl(0x02, std::mem::size_of::<InputId>())
}

fn eviocg_bit(event_type: u16, len: usize) -> libc::c_ulong {
    ev_ioctl(0x20 + event_type as u8, len)
}

fn eviocg_abs(code: u16) -> libc::c_ulong {
    ev_ioctl(0x40 + code as u8, std::mem::size_of::<InputAbsInfo>())
}

unsafe fn ioctl_buf(fd: RawFd, request: libc::c_ulong, ptr: *mut libc::c_void) -> libc::c_int {
    unsafe { libc::ioctl(fd, request, ptr) }
}

fn bit_is_set(bits: &[u8], bit: usize) -> bool {
    bits.get(bit / 8)
        .is_some_and(|byte| (byte & (1 << (bit % 8))) != 0)
}

fn any_bit_set(bits: &[u8], start: usize, end_inclusive: usize) -> bool {
    (start..=end_inclusive).any(|bit| bit_is_set(bits, bit))
}

fn any_bit_below(bits: &[u8], end_exclusive: usize) -> bool {
    (0..end_exclusive).any(|bit| bit_is_set(bits, bit))
}

fn is_not_joystick(name: &str, vendor_id: u16, product_id: u16) -> bool {
    if name.ends_with(" System Control") || name.ends_with(" Consumer Control") {
        return true;
    }

    NOT_JOYSTICK_IDS
        .iter()
        .any(|(vendor, product)| *vendor == vendor_id && *product == product_id)
}

fn caps_look_like_joystick(
    ev_bits: &[u8],
    key_bits: &[u8],
    abs_bits: &[u8],
    rel_bits: &[u8],
) -> bool {
    if !bit_is_set(ev_bits, EV_KEY as usize) {
        return false;
    }

    let gamepad_keys = any_bit_set(key_bits, BTN_JOYSTICK as usize, BTN_GAMEPAD as usize + 0x0f)
        || any_bit_set(key_bits, BTN_DPAD_UP as usize, BTN_DPAD_RIGHT as usize)
        || any_bit_set(key_bits, BTN_TRIGGER_HAPPY as usize, BTN_TRIGGER_HAPPY_END as usize);
    let misc_keys = any_bit_set(key_bits, BTN_MISC as usize, BTN_MISC as usize + 9);
    let has_hat = any_bit_set(abs_bits, ABS_HAT0X as usize, ABS_HAT3Y as usize);
    let has_abs_axis = any_bit_below(abs_bits, ABS_MISC as usize) || has_hat;
    let has_rel_xy = bit_is_set(ev_bits, EV_REL as usize)
        && bit_is_set(rel_bits, REL_X)
        && bit_is_set(rel_bits, REL_Y);

    let pointer_like = has_rel_xy || (bit_is_set(key_bits, 0x14a) && !gamepad_keys && !has_hat);
    (gamepad_keys || misc_keys || (has_hat && has_abs_axis)) && !pointer_like
}

fn udev_joystick_tag(path: &Path) -> Option<bool> {
    let name = path.file_name()?.to_str()?;
    let dev = fs::read_to_string(format!("/sys/class/input/{name}/dev")).ok()?;
    let (major, minor) = dev.trim().split_once(':')?;
    let data =
        fs::read_to_string(format!("/run/udev/data/c{}:{}", major.trim(), minor.trim())).ok()?;

    for line in data.lines() {
        if let Some(value) = line.strip_prefix("E:ID_INPUT_JOYSTICK=") {
            return Some(value.trim() == "1");
        }
    }

    // udev есть, но тега джойстика нет: решает проверка capability, чтобы
    // не потерять геймпад на системе со старыми udev-правилами.
    None
}

fn read_device_name(fd: RawFd) -> String {
    let mut buffer = [0u8; 256];
    let result = unsafe {
        ioctl_buf(
            fd,
            eviocg_name(buffer.len()),
            buffer.as_mut_ptr().cast::<libc::c_void>(),
        )
    };

    if result < 0 {
        return String::new();
    }

    let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).trim().to_string()
}

fn read_device_id(fd: RawFd) -> InputId {
    let mut id = InputId::default();
    let result = unsafe {
        ioctl_buf(
            fd,
            eviocg_id(),
            (&mut id as *mut InputId).cast::<libc::c_void>(),
        )
    };

    if result < 0 {
        InputId::default()
    } else {
        id
    }
}

fn read_abs_info(fd: RawFd, code: u16) -> Option<InputAbsInfo> {
    let mut info = InputAbsInfo::default();
    let result = unsafe {
        ioctl_buf(
            fd,
            eviocg_abs(code),
            (&mut info as *mut InputAbsInfo).cast::<libc::c_void>(),
        )
    };

    (result >= 0).then_some(info)
}

fn read_bits(fd: RawFd, event_type: u16, len: usize) -> Option<Vec<u8>> {
    let mut bits = vec![0u8; len];
    let result = unsafe {
        ioctl_buf(
            fd,
            eviocg_bit(event_type, len),
            bits.as_mut_ptr().cast::<libc::c_void>(),
        )
    };

    (result >= 0).then_some(bits)
}

#[derive(Debug, Clone)]
struct DeviceTemplate {
    path: String,
    name: String,
    vendor_id: u16,
    product_id: u16,
    bus_type: u16,
    version_id: u16,
    buttons: Vec<u16>,
    axes: Vec<u16>,
    /// Кнопки в порядке SDL (`BTN_JOYSTICK..KEY_MAX`, затем остальные KEY).
    sdl_buttons: Vec<u16>,
    /// Оси в порядке SDL (без цифровых hats).
    sdl_axes: Vec<u16>,
    /// SDL-индекс каждого hats-слота (`ABS_HATnX/Y`).
    sdl_hats: [Option<usize>; 4],
    abs_info: HashMap<u16, InputAbsInfo>,
    initial_axes: HashMap<u16, i32>,
}

fn open_device(path: &Path) -> Option<(File, DeviceTemplate)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    let fd = file.as_raw_fd();

    let ev_bits = read_bits(fd, 0, EV_BITS_BYTES)?;
    if !bit_is_set(&ev_bits, EV_KEY as usize) {
        return None;
    }

    let key_bits = read_bits(fd, EV_KEY, KEY_BITS_BYTES)?;
    let abs_bits = read_bits(fd, EV_ABS, ABS_BITS_BYTES)?;
    let rel_bits = read_bits(fd, EV_REL, ABS_BITS_BYTES)?;
    let name = read_device_name(fd);
    if name.is_empty() {
        return None;
    }

    let id = read_device_id(fd);
    if is_not_joystick(&name, id.vendor, id.product) {
        return None;
    }

    match udev_joystick_tag(path) {
        Some(false) => return None,
        Some(true) => {}
        None => {
            if !caps_look_like_joystick(&ev_bits, &key_bits, &abs_bits, &rel_bits) {
                return None;
            }
        }
    }

    let buttons = collect_button_codes(&key_bits);
    let sdl_buttons = collect_sdl_button_codes(&key_bits);
    let mut axes = Vec::new();
    let mut abs_info = HashMap::new();
    let mut initial_axes = HashMap::new();

    for code in 0..=ABS_MAX_CODE {
        if !bit_is_set(&abs_bits, code as usize) {
            continue;
        }
        let Some(info) = read_abs_info(fd, code) else {
            continue;
        };
        abs_info.insert(code, info);
        initial_axes.insert(code, info.value);
        let is_hat = (ABS_HAT0X..=ABS_HAT3Y).contains(&code);
        if !is_hat && code < ABS_MISC && info.maximum > info.minimum {
            axes.push(code);
        }
    }

    let (sdl_hats, sdl_axes) = build_sdl_axes(&abs_info);

    Some((
        file,
        DeviceTemplate {
            path: path.to_string_lossy().into_owned(),
            name,
            vendor_id: id.vendor,
            product_id: id.product,
            bus_type: id.bustype,
            version_id: id.version,
            buttons,
            axes,
            sdl_buttons,
            sdl_axes,
            sdl_hats,
            abs_info,
            initial_axes,
        },
    ))
}

/// Порядок нумерации кнопок в `udev_joypad.c`: сначала диапазон KEY_UP..KEY_DOWN,
/// затем BTN_MISC..KEY_MAX, затем остальные KEY-коды. Раскладки RetroArch
/// хранят именно этот индекс кнопки.
fn collect_button_codes(key_bits: &[u8]) -> Vec<u16> {
    let mut buttons = Vec::new();
    let mut push = |code: u32| {
        if buttons.len() < 64 && bit_is_set(key_bits, code as usize) {
            buttons.push(code as u16);
        }
    };

    for code in KEY_UP..=KEY_DOWN {
        push(code);
    }
    for code in BTN_MISC..KEY_MAX_CODE {
        push(code);
    }
    for code in 0..KEY_UP {
        push(code);
    }
    for code in (KEY_DOWN + 1)..BTN_MISC {
        push(code);
    }

    buttons
}

/// Нумерация кнопок в `SDL_sysjoystick.c`: сначала `BTN_JOYSTICK..KEY_MAX`,
/// затем все остальные KEY-коды. Именно этот индекс попадает в SDL-раскладку.
fn collect_sdl_button_codes(key_bits: &[u8]) -> Vec<u16> {
    let mut buttons = Vec::new();
    for code in BTN_JOYSTICK..KEY_MAX_CODE {
        if bit_is_set(key_bits, code as usize) {
            buttons.push(code as u16);
        }
    }
    for code in 0..BTN_JOYSTICK {
        if bit_is_set(key_bits, code as usize) {
            buttons.push(code as u16);
        }
    }
    buttons
}

/// Копия `GuessIfAxesAreDigitalHat` из SDL2 без hints: диапазон -1..1
/// или отсутствие fuzz/flat/resolution считаются цифровым hat.
fn is_digital_hat(x: Option<&InputAbsInfo>, y: Option<&InputAbsInfo>) -> bool {
    if x.is_none() && y.is_none() {
        return false;
    }

    let small_range = |info: Option<&InputAbsInfo>| {
        info.is_none_or(|value| value.minimum == -1 && value.maximum == 1)
    };
    if small_range(x) && small_range(y) {
        return true;
    }

    let no_resolution = |info: Option<&InputAbsInfo>| {
        info.is_none_or(|value| value.fuzz == 0 && value.flat == 0 && value.resolution == 0)
    };
    no_resolution(x) && no_resolution(y)
}

fn build_sdl_axes(abs_info: &HashMap<u16, InputAbsInfo>) -> ([Option<usize>; 4], Vec<u16>) {
    let mut hats: [Option<usize>; 4] = [None; 4];
    let mut digital = [false; 4];
    let mut count = 0usize;

    for hat in 0..4 {
        let x_code = ABS_HAT0X + hat as u16 * 2;
        let y_code = x_code + 1;
        let x_info = abs_info.get(&x_code);
        let y_info = abs_info.get(&y_code);
        if is_digital_hat(x_info, y_info) {
            hats[hat] = Some(count);
            digital[hat] = true;
            count += 1;
        }
    }

    let mut axes = Vec::new();
    for code in 0..ABS_MAX {
        if !abs_info.contains_key(&code) {
            continue;
        }
        if (ABS_HAT0X..=ABS_HAT3Y).contains(&code) {
            let hat = ((code - ABS_HAT0X) / 2) as usize;
            if digital[hat] {
                continue;
            }
        }
        axes.push(code);
    }

    (hats, axes)
}

#[derive(Debug, Clone)]
struct ProfileVariant {
    device: Option<String>,
    display_name: Option<String>,
    vendor_id: Option<u16>,
    product_id: Option<u16>,
}

#[derive(Debug, Clone)]
struct Profile {
    file: String,
    variants: Vec<ProfileVariant>,
    fields: HashMap<String, String>,
}

fn parse_cfg_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
        return rest.trim().to_string();
    }

    trimmed
        .split('#')
        .next()
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

fn parse_cfg(text: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        if !key.starts_with("input_") {
            continue;
        }

        fields.insert(key, parse_cfg_value(value));
    }

    fields
}

fn parse_u16(value: &str) -> Option<u16> {
    value.trim().parse::<u16>().ok()
}

fn build_profile(file: &str, fields: HashMap<String, String>) -> Option<Profile> {
    if let Some(driver) = fields.get("input_driver")
        && !driver.eq_ignore_ascii_case("udev")
    {
        return None;
    }

    let mut variants = Vec::new();
    let suffixes = ["", "_alt1", "_alt2", "_alt3", "_alt4", "_al1", "_al2", "_al3"];

    for suffix in suffixes {
        let device = fields
            .get(&format!("input_device{suffix}"))
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let vendor_id = fields
            .get(&format!("input_vendor_id{suffix}"))
            .and_then(|value| parse_u16(value));
        let product_id = fields
            .get(&format!("input_product_id{suffix}"))
            .and_then(|value| parse_u16(value));
        let display_name = fields
            .get(&format!("input_device_display_name{suffix}"))
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or_else(|| fields.get("input_device_display_name").cloned());

        if device.is_none() && vendor_id.is_none() && product_id.is_none() {
            continue;
        }

        variants.push(ProfileVariant {
            device,
            display_name,
            vendor_id,
            product_id,
        });
    }

    if variants.is_empty() {
        return None;
    }

    Some(Profile {
        file: file.to_string(),
        variants,
        fields,
    })
}

fn load_profiles(dir: &str) -> Vec<Profile> {
    let root = Path::new(dir);
    if !root.is_dir() {
        return Vec::new();
    }

    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let entry_path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(entry_path);
            } else if file_type.is_file()
                && entry_path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("cfg"))
            {
                files.push(entry_path);
            }
        }
    }
    files.sort();

    let mut profiles = Vec::new();
    for file in files {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let fields = parse_cfg(&text);
        let file_name = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(profile) = build_profile(&file_name, fields) {
            profiles.push(profile);
        }
    }

    profiles
}

fn normalize_name(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<&str>>()
        .join(" ")
        .to_lowercase()
}

fn name_matches(device: &str, profile: &str) -> bool {
    let device = normalize_name(device);
    let profile = normalize_name(profile);
    if device.is_empty() || profile.is_empty() {
        return false;
    }
    if device == profile {
        return true;
    }

    let device_compact: String = device.replace(' ', "");
    let profile_compact: String = profile.replace(' ', "");
    if device_compact == profile_compact {
        return true;
    }

    let doubled = format!("{device_compact}{device_compact}");
    let doubled_profile = format!("{profile_compact}{profile_compact}");
    profile_compact == doubled || device_compact == doubled_profile
}

fn match_profile<'a>(
    profiles: &'a [Profile],
    template: &DeviceTemplate,
) -> Option<(&'a Profile, ProfileVariant)> {
    let mut best: Option<(i32, &'a Profile, ProfileVariant)> = None;

    for profile in profiles {
        for variant in &profile.variants {
            let has_name = variant.device.is_some();
            let has_ids = variant.vendor_id.is_some() || variant.product_id.is_some();
            let name_match = variant
                .device
                .as_deref()
                .is_some_and(|device| name_matches(&template.name, device));
            let ids_unknown = template.vendor_id == 0 && template.product_id == 0;
            let ids_match = (ids_unknown && name_match)
                || (variant
                    .vendor_id
                    .is_none_or(|vendor| vendor == template.vendor_id)
                    && variant
                        .product_id
                        .is_none_or(|product| product == template.product_id));

            let score = match (has_name, has_ids) {
                (true, true) if name_match && ids_match => 100,
                (true, false) if name_match => 90,
                (false, true) if ids_match => 80,
                _ => 0,
            };

            if score > 0 && best.as_ref().is_none_or(|(current, _, _)| score > *current) {
                best = Some((score, profile, variant.clone()));
            }
        }
    }

    best.map(|(_, profile, variant)| (profile, variant))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawBinding {
    Button(u16),
    Axis { index: u16, sign: i8 },
    Hat { hat: u16, direction: HatDirection },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HatDirection {
    Up,
    Down,
    Left,
    Right,
}

fn parse_raw_binding(value: &str) -> Option<RawBinding> {
    let value = value.trim().trim_matches('"').trim();
    if value.is_empty() || value == "---" {
        return None;
    }

    if let Some(rest) = value.strip_prefix('+')
        && let Ok(index) = rest.trim().parse::<u16>()
    {
        return Some(RawBinding::Axis { index, sign: 1 });
    }
    if let Some(rest) = value.strip_prefix('-')
        && let Ok(index) = rest.trim().parse::<u16>()
    {
        return Some(RawBinding::Axis { index, sign: -1 });
    }

    if let Some(rest) = value.strip_prefix('h') {
        let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        let hat = digits.parse::<u16>().ok()?;
        let direction = match &rest[digits.len()..].to_ascii_lowercase()[..] {
            "up" => HatDirection::Up,
            "down" => HatDirection::Down,
            "left" => HatDirection::Left,
            "right" => HatDirection::Right,
            _ => return None,
        };
        return Some(RawBinding::Hat { hat, direction });
    }

    value.parse::<u16>().ok().map(RawBinding::Button)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DirectBinding {
    Key(u16),
    Axis { code: u16, sign: i8 },
}

fn resolve_binding(raw: RawBinding, template: &DeviceTemplate) -> Option<DirectBinding> {
    match raw {
        RawBinding::Button(index) => template
            .buttons
            .get(index as usize)
            .copied()
            .map(DirectBinding::Key),
        RawBinding::Axis { index, sign } => template
            .axes
            .get(index as usize)
            .copied()
            .map(|code| DirectBinding::Axis { code, sign }),
        RawBinding::Hat { hat, direction } => {
            if hat > 3 {
                return None;
            }
            let vertical = matches!(direction, HatDirection::Up | HatDirection::Down);
            let code = ABS_HAT0X + hat * 2 + u16::from(vertical);
            let sign = match direction {
                HatDirection::Up | HatDirection::Left => -1,
                HatDirection::Down | HatDirection::Right => 1,
            };
            Some(DirectBinding::Axis { code, sign })
        }
    }
}

fn collect_bindings(
    fields: &HashMap<String, String>,
    keys: &[&str],
    template: &DeviceTemplate,
) -> Vec<DirectBinding> {
    let mut bindings = Vec::new();

    for key in keys {
        let Some(raw) = fields
            .get(*key)
            .and_then(|value| parse_raw_binding(value))
        else {
            continue;
        };
        let Some(direct) = resolve_binding(raw, template) else {
            continue;
        };
        if !bindings.contains(&direct) {
            bindings.push(direct);
        }
    }

    bindings
}

fn fallback_bindings() -> [Vec<DirectBinding>; Action::COUNT] {
    let axis = |code: u16, sign: i8| DirectBinding::Axis { code, sign };
    let key = DirectBinding::Key;
    let mut bindings: [Vec<DirectBinding>; Action::COUNT] =
        std::array::from_fn(|_| Vec::new());


    // Сначала аппаратная крестовина (hat или отдельные кнопки), затем
    // левый стик: так SDL-поля dp* не перекрывают физический D-pad стиком.
    bindings[Action::Up.index()] = vec![
        axis(ABS_HAT0Y, -1),
        key(BTN_DPAD_UP),
        axis(ABS_Y, -1),
    ];
    bindings[Action::Down.index()] = vec![
        axis(ABS_HAT0Y, 1),
        key(BTN_DPAD_DOWN),
        axis(ABS_Y, 1),
    ];
    bindings[Action::Left.index()] = vec![
        axis(ABS_HAT0X, -1),
        key(BTN_DPAD_LEFT),
        axis(ABS_X, -1),
    ];
    bindings[Action::Right.index()] = vec![
        axis(ABS_HAT0X, 1),
        key(BTN_DPAD_RIGHT),
        axis(ABS_X, 1),
    ];
    bindings[Action::Accept.index()] = vec![key(BTN_SOUTH)];
    bindings[Action::Back.index()] = vec![key(BTN_EAST)];
    bindings[Action::X.index()] = vec![key(BTN_NORTH)];
    bindings[Action::Y.index()] = vec![key(BTN_WEST)];
    bindings[Action::LeftShoulder.index()] = vec![key(BTN_TL)];
    bindings[Action::RightShoulder.index()] = vec![key(BTN_TR)];
    bindings[Action::LeftTrigger.index()] = vec![axis(ABS_Z, 1), key(BTN_TL2)];
    bindings[Action::RightTrigger.index()] = vec![axis(ABS_RZ, 1), key(BTN_TR2)];
    bindings[Action::LeftStick.index()] = vec![key(BTN_THUMBL)];
    bindings[Action::RightStick.index()] = vec![key(BTN_THUMBR)];
    bindings[Action::Start.index()] = vec![key(BTN_START)];
    bindings[Action::Select.index()] = vec![key(BTN_SELECT)];
    bindings[Action::Guide.index()] = vec![key(BTN_MODE)];
    bindings[Action::LeftStickX.index()] = vec![axis(ABS_X, 1)];
    bindings[Action::LeftStickY.index()] = vec![axis(ABS_Y, 1)];
    bindings[Action::RightStickX.index()] = vec![axis(ABS_RX, 1)];
    bindings[Action::RightStickY.index()] = vec![axis(ABS_RY, 1)];

    bindings
}

struct DeviceMapping {
    display_name: String,
    profile: Option<String>,
    fallback: bool,
    bindings: [Vec<DirectBinding>; Action::COUNT],
}

fn device_key(template: &DeviceTemplate) -> String {
    if template.vendor_id != 0 || template.product_id != 0 {
        format!("{:04x}:{:04x}", template.vendor_id, template.product_id)
    } else {
        format!("name:{}", normalize_name(&template.name))
    }
}

fn binding_supported(template: &DeviceTemplate, binding: DirectBinding) -> bool {
    match binding {
        DirectBinding::Key(code) => template.sdl_buttons.contains(&code),
        DirectBinding::Axis { code, .. } => template.abs_info.contains_key(&code),
    }
}

fn apply_overrides(
    bindings: &mut [Vec<DirectBinding>; Action::COUNT],
    template: &DeviceTemplate,
    overrides: Option<&ActionOverrides>,
) {
    let Some(list) = overrides else {
        return;
    };

    for action in Action::ALL {
        if let Some(binding) = list[action.index()]
            && binding_supported(template, binding)
        {
            bindings[action.index()] = vec![binding];
        }
    }
}

fn build_mapping(
    template: &DeviceTemplate,
    profiles: &[Profile],
    overrides: Option<&ActionOverrides>,
) -> DeviceMapping {
    let fallback = fallback_bindings();
    let mut bindings: [Vec<DirectBinding>; Action::COUNT] =
        std::array::from_fn(|_| Vec::new());
    let mut display_name = template.name.clone();
    let mut profile_file = None;
    let mut fallback_mode = true;

    if let Some((profile, variant)) = match_profile(profiles, template) {
        let fields = &profile.fields;
        let label_a = fields
            .get("input_a_btn_label")
            .or_else(|| fields.get("input_a_axis_label"))
            .map(|label| label.trim().to_ascii_lowercase());
        let nintendo_style = label_a.as_deref() == Some("a");
        let (accept_keys, back_keys): (&[&str], &[&str]) = if nintendo_style {
            (A_BUTTON_KEYS, B_BUTTON_KEYS)
        } else {
            (B_BUTTON_KEYS, A_BUTTON_KEYS)
        };
        // Профили RetroArch подписывают физические X/Y как X/Y, поэтому
        // сначала ищем кнопку по метке, а без меток — по ключам, как раньше.
        let x_keys: &[&str] = if nintendo_style {
            X_BUTTON_KEYS
        } else {
            Y_BUTTON_KEYS
        };
        let y_keys: &[&str] = if nintendo_style {
            Y_BUTTON_KEYS
        } else {
            X_BUTTON_KEYS
        };

        bindings[Action::Up.index()] = collect_bindings(fields, DIR_UP_KEYS, template);
        bindings[Action::Down.index()] = collect_bindings(fields, DIR_DOWN_KEYS, template);
        bindings[Action::Left.index()] = collect_bindings(fields, DIR_LEFT_KEYS, template);
        bindings[Action::Right.index()] = collect_bindings(fields, DIR_RIGHT_KEYS, template);

        bindings[Action::Accept.index()] = collect_bindings(fields, accept_keys, template);
        bindings[Action::Back.index()] = collect_bindings(fields, back_keys, template);
        bindings[Action::X.index()] = profile_binding_by_label(fields, template, "x")
            .or_else(|| profile_binding(fields, x_keys, template))
            .into_iter()
            .collect();
        bindings[Action::Y.index()] = profile_binding_by_label(fields, template, "y")
            .or_else(|| profile_binding(fields, y_keys, template))
            .into_iter()
            .collect();

        bindings[Action::LeftShoulder.index()] =
            collect_bindings(fields, SHOULDER_LEFT_KEYS, template);
        bindings[Action::RightShoulder.index()] =
            collect_bindings(fields, SHOULDER_RIGHT_KEYS, template);
        bindings[Action::LeftTrigger.index()] =
            collect_bindings(fields, LEFT_TRIGGER_KEYS, template);
        bindings[Action::RightTrigger.index()] =
            collect_bindings(fields, RIGHT_TRIGGER_KEYS, template);
        bindings[Action::LeftStick.index()] =
            collect_bindings(fields, LEFT_STICK_KEYS, template);
        bindings[Action::RightStick.index()] =
            collect_bindings(fields, RIGHT_STICK_KEYS, template);
        bindings[Action::Start.index()] = collect_bindings(fields, START_KEYS, template);
        bindings[Action::Select.index()] = collect_bindings(fields, SELECT_KEYS, template);
        bindings[Action::Guide.index()] = collect_bindings(fields, GUIDE_KEYS, template);

        bindings[Action::LeftStickX.index()] = stick_axis_binding(
            fields,
            template,
            "input_l_x_plus_axis",
            "input_l_x_minus_axis",
        )
        .into_iter()
        .collect();
        bindings[Action::LeftStickY.index()] = stick_axis_binding(
            fields,
            template,
            "input_l_y_plus_axis",
            "input_l_y_minus_axis",
        )
        .into_iter()
        .collect();
        bindings[Action::RightStickX.index()] = stick_axis_binding(
            fields,
            template,
            "input_r_x_plus_axis",
            "input_r_x_minus_axis",
        )
        .into_iter()
        .collect();
        bindings[Action::RightStickY.index()] = stick_axis_binding(
            fields,
            template,
            "input_r_y_plus_axis",
            "input_r_y_minus_axis",
        )
        .into_iter()
        .collect();

        display_name = variant
            .display_name
            .or_else(|| variant.device.clone())
            .unwrap_or_else(|| template.name.clone());
        profile_file = Some(profile.file.clone());
        fallback_mode = false;
    }

    for index in 0..bindings.len() {
        if bindings[index].is_empty() {
            bindings[index] = fallback[index].clone();
        }
    }

    apply_overrides(&mut bindings, template, overrides);

    DeviceMapping {
        display_name,
        profile: profile_file,
        fallback: fallback_mode,
        bindings,
    }
}

impl From<BindingSpec> for DirectBinding {
    fn from(spec: BindingSpec) -> Self {
        match spec {
            BindingSpec::Button { code } => DirectBinding::Key(code),
            BindingSpec::Axis { code, sign } => DirectBinding::Axis { code, sign },
        }
    }
}

impl From<DirectBinding> for BindingSpec {
    fn from(binding: DirectBinding) -> Self {
        match binding {
            DirectBinding::Key(code) => BindingSpec::Button { code },
            DirectBinding::Axis { code, sign } => BindingSpec::Axis { code, sign },
        }
    }
}

fn matched_profile<'a>(profiles: &'a [Profile], template: &DeviceTemplate) -> Option<&'a Profile> {
    match_profile(profiles, template).map(|(profile, _)| profile)
}

fn first_binding(
    fields: &HashMap<String, String>,
    keys: &[&str],
    template: &DeviceTemplate,
) -> Option<DirectBinding> {
    collect_bindings(fields, keys, template).into_iter().next()
}

fn profile_binding(
    fields: &HashMap<String, String>,
    keys: &[&str],
    template: &DeviceTemplate,
) -> Option<DirectBinding> {
    first_binding(fields, keys, template)
}

fn insert_binding_label(
    labels: &mut HashMap<DirectBinding, String>,
    template: &DeviceTemplate,
    fields: &HashMap<String, String>,
    key: &str,
) {
    let Some(raw) = fields.get(key).and_then(|value| parse_raw_binding(value)) else {
        return;
    };
    let Some(direct) = resolve_binding(raw, template) else {
        return;
    };
    let Some(label) = fields.get(&format!("{key}_label")) else {
        return;
    };
    let label = label.trim();
    if label.is_empty() {
        return;
    }

    labels
        .entry(direct)
        .or_insert_with(|| label.to_string());
}

fn build_label_map(
    template: &DeviceTemplate,
    profiles: &[Profile],
) -> HashMap<DirectBinding, String> {
    let mut labels = HashMap::new();
    let Some(profile) = matched_profile(profiles, template) else {
        return labels;
    };

    for key in LABEL_KEYS {
        insert_binding_label(&mut labels, template, &profile.fields, key);
    }

    let mut keys: Vec<String> = profile.fields.keys().cloned().collect();
    keys.sort();
    for key in keys {
        insert_binding_label(&mut labels, template, &profile.fields, &key);
    }

    labels
}

fn raw_binding_alias(binding: DirectBinding) -> Option<String> {
    match binding {
        DirectBinding::Key(code) => match code {
            BTN_SOUTH => Some("A".to_string()),
            BTN_EAST => Some("B".to_string()),
            BTN_NORTH => Some("X".to_string()),
            BTN_WEST => Some("Y".to_string()),
            BTN_TL => Some("L1".to_string()),
            BTN_TR => Some("R1".to_string()),
            BTN_TL2 => Some("L2".to_string()),
            BTN_TR2 => Some("R2".to_string()),
            BTN_SELECT => Some("Select".to_string()),
            BTN_START => Some("Start".to_string()),
            BTN_MODE => Some("Guide".to_string()),
            BTN_THUMBL => Some("L3".to_string()),
            BTN_THUMBR => Some("R3".to_string()),
            BTN_DPAD_UP => Some("D-Pad Up".to_string()),
            BTN_DPAD_DOWN => Some("D-Pad Down".to_string()),
            BTN_DPAD_LEFT => Some("D-Pad Left".to_string()),
            BTN_DPAD_RIGHT => Some("D-Pad Right".to_string()),
            _ => None,
        },
        DirectBinding::Axis { code, sign } => {
            if (ABS_HAT0X..=ABS_HAT3Y).contains(&code) {
                let vertical = (code - ABS_HAT0X) % 2 == 1;
                let direction = match (vertical, sign < 0) {
                    (true, true) => "Up",
                    (true, false) => "Down",
                    (false, true) => "Left",
                    (false, false) => "Right",
                };
                return Some(format!("D-Pad {direction}"));
            }
            match code {
                ABS_X => Some(format!("Left Stick X{}", if sign > 0 { "+" } else { "-" })),
                ABS_Y => Some(format!("Left Stick Y{}", if sign > 0 { "+" } else { "-" })),
                ABS_RX => Some(format!("Right Stick X{}", if sign > 0 { "+" } else { "-" })),
                ABS_RY => Some(format!("Right Stick Y{}", if sign > 0 { "+" } else { "-" })),
                ABS_Z => Some("Left Trigger".to_string()),
                ABS_RZ => Some("Right Trigger".to_string()),
                _ => None,
            }
        }
    }
}

fn binding_label(
    binding: Option<DirectBinding>,
    labels: &HashMap<DirectBinding, String>,
) -> String {
    let Some(binding) = binding else {
        return "Not assigned".to_string();
    };
    let alias = raw_binding_alias(binding);

    if let Some(label) = labels.get(&binding) {
        if let Some(alias) = alias
            && !label.to_lowercase().contains(&alias.to_lowercase())
        {
            return format!("{label} ({alias})");
        }
        return label.clone();
    }

    if let Some(alias) = alias {
        return alias;
    }

    match binding {
        DirectBinding::Key(code) => format!("Button 0x{code:03x}"),
        DirectBinding::Axis { code, sign } => {
            format!("Axis {code} {}", if sign > 0 { "+" } else { "-" })
        }
    }
}

fn sdl_button_index(template: &DeviceTemplate, code: u16) -> Option<usize> {
    template.sdl_buttons.iter().position(|item| *item == code)
}

fn sdl_axis_index(template: &DeviceTemplate, code: u16) -> Option<usize> {
    template.sdl_axes.iter().position(|item| *item == code)
}

fn hat_token(template: &DeviceTemplate, code: u16, sign: i8) -> Option<String> {
    let offset = code.checked_sub(ABS_HAT0X)?;
    if offset > 7 {
        return None;
    }
    let hat = (offset / 2) as usize;
    let sdl_hat = (*template.sdl_hats.get(hat)?)?;
    let vertical = offset % 2 == 1;
    let mask = match (vertical, sign < 0) {
        (true, true) => 1,
        (true, false) => 4,
        (false, true) => 8,
        (false, false) => 2,
    };

    Some(format!("h{sdl_hat}.{mask}"))
}

/// Токен SDL для выхода-кнопки: `bN`, `hN.X` или направление оси `+aN`/`-aN`.
fn sdl_button_token(template: &DeviceTemplate, binding: DirectBinding) -> Option<String> {
    match binding {
        DirectBinding::Key(code) => {
            sdl_button_index(template, code).map(|index| format!("b{index}"))
        }
        DirectBinding::Axis { code, sign } => {
            if let Some(token) = hat_token(template, code, sign) {
                return Some(token);
            }
            let index = sdl_axis_index(template, code)?;
            Some(format!(
                "{}a{}",
                if sign < 0 { "-" } else { "+" },
                index
            ))
        }
    }
}

/// Токен SDL для оси: `aN` с инверсией `aN~`, если направление оси обратное.
fn sdl_axis_token(template: &DeviceTemplate, binding: DirectBinding) -> Option<String> {
    let DirectBinding::Axis { code, sign } = binding else {
        return sdl_button_token(template, binding);
    };
    if let Some(token) = hat_token(template, code, sign) {
        return Some(token);
    }
    let index = sdl_axis_index(template, code)?;
    // Синтаксис SDL2: инверсия входа — `~` в конце токена (`a1~`), а не
    // перед `a` (`~a1` парсер SDL2 отвергает).
    Some(format!(
        "a{}{}",
        index,
        if sign < 0 { "~" } else { "" }
    ))
}

fn push_sdl_field(fields: &mut Vec<String>, name: &str, token: Option<String>) {
    if let Some(token) = token {
        fields.push(format!("{name}:{token}"));
    }
}

fn profile_binding_by_label(
    fields: &HashMap<String, String>,
    template: &DeviceTemplate,
    expected: &str,
) -> Option<DirectBinding> {
    for key in [
        "input_a_btn",
        "input_a_axis",
        "input_b_btn",
        "input_b_axis",
        "input_x_btn",
        "input_x_axis",
        "input_y_btn",
        "input_y_axis",
    ] {
        let Some(raw) = fields.get(key).and_then(|value| parse_raw_binding(value)) else {
            continue;
        };
        let Some(direct) = resolve_binding(raw, template) else {
            continue;
        };
        let label = fields.get(&format!("{key}_label"));
        if label.is_some_and(|label| label.trim().eq_ignore_ascii_case(expected)) {
            return Some(direct);
        }
    }

    None
}

/// Полная ось стика из пары RetroArch `plus`/`minus`-осей. Для логической оси
/// `sign` означает ориентацию: `-1` инвертирует вход (`aN~` в SDL2).
fn stick_axis_binding(
    fields: &HashMap<String, String>,
    template: &DeviceTemplate,
    plus_key: &str,
    minus_key: &str,
) -> Option<DirectBinding> {
    let raw_axis = |key: &str| -> Option<(u16, i8)> {
        let raw = parse_raw_binding(fields.get(key)?)?;
        match raw {
            RawBinding::Axis { index, sign } => {
                let code = template.axes.get(index as usize).copied()?;
                Some((code, sign))
            }
            _ => None,
        }
    };

    if let Some((code, sign)) = raw_axis(plus_key) {
        return Some(DirectBinding::Axis { code, sign });
    }

    if let Some((code, sign)) = raw_axis(minus_key) {
        return Some(DirectBinding::Axis {
            code,
            sign: -sign,
        });
    }

    None
}
fn sdl_guid(template: &DeviceTemplate, bus: u16) -> String {
    let mut bytes = [0u8; 16];
    bytes[0..2].copy_from_slice(&bus.to_le_bytes());

    if template.vendor_id != 0 && template.product_id != 0 {
        bytes[4..6].copy_from_slice(&template.vendor_id.to_le_bytes());
        bytes[8..10].copy_from_slice(&template.product_id.to_le_bytes());
        // Версия в GUID должна совпадать с EVIOCGID: иначе встроенная
        // раскладка SDL для той же VID/PID перебивает пользовательскую.
        bytes[12..14].copy_from_slice(&template.version_id.to_le_bytes());
    } else {
        // SDL для устройств без VID/PID кладёт имя устройства в байты 4..16
        // (с нулевым терминатором, как SDL_strlcpy).
        let name = template.name.as_bytes();
        let take = name.len().min(11);
        bytes[4..4 + take].copy_from_slice(&name[..take]);
    }

    let hex = b"0123456789abcdef";
    let mut result = String::with_capacity(32);
    for byte in bytes {
        result.push(hex[(byte >> 4) as usize] as char);
        result.push(hex[(byte & 0x0f) as usize] as char);
    }
    result
}

fn sdl_mapping_name(template: &DeviceTemplate, profiles: &[Profile]) -> String {
    let display = build_mapping(template, profiles, None).display_name;
    let mut sanitized = String::new();

    for ch in display.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '-' | '_' | '(' | ')' | '.' | '+') {
            sanitized.push(ch);
        } else if ch.is_ascii_whitespace() {
            sanitized.push(' ');
        }
    }

    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        "ProteWine Gamepad".to_string()
    } else {
        trimmed.to_string()
    }
}

fn action_button_token(
    mapping: &DeviceMapping,
    template: &DeviceTemplate,
    action: Action,
) -> Option<String> {
    mapping.bindings[action.index()]
        .iter()
        .find_map(|binding| sdl_button_token(template, *binding))
}

fn action_axis_token(
    mapping: &DeviceMapping,
    template: &DeviceTemplate,
    action: Action,
) -> Option<String> {
    mapping.bindings[action.index()]
        .iter()
        .find_map(|binding| sdl_axis_token(template, *binding))
}

fn build_sdl_mappings(
    template: &DeviceTemplate,
    profiles: &[Profile],
    overrides: Option<&ActionOverrides>,
) -> Vec<String> {
    let current = build_mapping(template, profiles, overrides);
    let mut result_fields = Vec::new();

    for (name, action) in [
        ("a", Action::Accept),
        ("b", Action::Back),
        ("x", Action::X),
        ("y", Action::Y),
        ("back", Action::Select),
        ("guide", Action::Guide),
        ("start", Action::Start),
        ("leftstick", Action::LeftStick),
        ("rightstick", Action::RightStick),
        ("leftshoulder", Action::LeftShoulder),
        ("rightshoulder", Action::RightShoulder),
    ] {
        push_sdl_field(
            &mut result_fields,
            name,
            action_button_token(&current, template, action),
        );
    }

    for (name, action) in [
        ("dpup", Action::Up),
        ("dpdown", Action::Down),
        ("dpleft", Action::Left),
        ("dpright", Action::Right),
    ] {
        push_sdl_field(
            &mut result_fields,
            name,
            action_button_token(&current, template, action),
        );
    }

    for (name, action) in [
        ("leftx", Action::LeftStickX),
        ("lefty", Action::LeftStickY),
        ("rightx", Action::RightStickX),
        ("righty", Action::RightStickY),
        ("lefttrigger", Action::LeftTrigger),
        ("righttrigger", Action::RightTrigger),
    ] {
        push_sdl_field(
            &mut result_fields,
            name,
            action_axis_token(&current, template, action),
        );
    }

    result_fields.push("platform:Linux".to_string());
    let body = format!("{},", result_fields.join(","));
    let name = sdl_mapping_name(template, profiles);

    let mut buses = vec![template.bus_type];
    match template.bus_type {
        3 => buses.push(5),
        5 => buses.push(3),
        _ => {}
    }
    buses.sort_unstable();
    buses.dedup();

    buses
        .into_iter()
        .map(|bus| format!("{},{name},{body}", sdl_guid(template, bus)))
        .collect()
}

/// Нужна ли устройству своя строка в SDL-файле: переназначенному — да,
/// незаремапленному — только если у него есть RetroArch-профиль (не fallback).
fn sdl_mappings_available(remapped: bool, fallback: bool) -> bool {
    remapped || !fallback
}

/// Снимок подключённых устройств для попапа перенастройки кнопок:
/// текущие привязки, подписи кнопок и готовые SDL-раскладки для Wine.
pub fn describe() -> DescribeReport {
    let manager = manager();
    let mut report = DescribeReport::default();

    for device in &manager.devices {
        let key = device_key(&device.template);
        let overrides = manager.overrides.get(&key);
        let current = build_mapping(&device.template, &manager.profiles, overrides);
        let default = build_mapping(&device.template, &manager.profiles, None);
        let labels = build_label_map(&device.template, &manager.profiles);
        let mut actions = Vec::new();

        for action in Action::ALL {
            let index = action.index();
            let binding = current.bindings[index].first().copied();
            let default_binding = default.bindings[index].first().copied();
            let overridden = overrides.is_some_and(|list| {
                list[index].is_some_and(|binding| binding_supported(&device.template, binding))
            });

            actions.push(ActionBindingReport {
                action,
                label: binding_label(binding, &labels),
                default_label: binding_label(default_binding, &labels),
                overridden,
                binding: binding.map(BindingSpec::from),
                default_binding: default_binding.map(BindingSpec::from),
            });
        }

        // Переназначенному геймпаду — пользовательские привязки; остальным —
        // дефолтная SDL-раскладка из совпавшего RetroArch-профиля. Устройству
        // без профиля (fallback) без overrides оставляем встроенную раскладку
        // SDL, чтобы не перекрывать её урезанным fallback-набором.
        let remapped = actions.iter().any(|item| item.overridden);
        let sdl_mappings = if sdl_mappings_available(remapped, current.fallback) {
            build_sdl_mappings(&device.template, &manager.profiles, overrides)
        } else {
            Vec::new()
        };

        report.devices.push(DescribeDevice {
            id: device.info.id.clone(),
            key,
            name: current.display_name,
            device_name: device.template.name.clone(),
            profile: current.profile,
            fallback: current.fallback,
            vendor_id: device.template.vendor_id,
            product_id: device.template.product_id,
            bus_type: device.template.bus_type,
            version_id: device.template.version_id,
            actions,
            sdl_mappings,
        });
    }

    report
}

struct DeviceRuntime {
    file: File,
    template: DeviceTemplate,
    info: GamepadDevice,
    bindings: [Vec<DirectBinding>; Action::COUNT],
    action_state: [bool; Action::COUNT],
    pressed_keys: HashSet<u16>,
    axis_values: HashMap<u16, i32>,
}

impl DeviceRuntime {
    fn new(file: File, template: DeviceTemplate, mapping: DeviceMapping) -> Self {
        let info = GamepadDevice {
            id: template.path.clone(),
            key: device_key(&template),
            name: mapping.display_name,
            device_name: template.name.clone(),
            profile: mapping.profile,
            path: template.path.clone(),
            vendor_id: template.vendor_id,
            product_id: template.product_id,
            bus_type: template.bus_type,
            version_id: template.version_id,
            fallback: mapping.fallback,
        };

        Self {
            file,
            axis_values: template.initial_axes.clone(),
            template,
            info,
            bindings: mapping.bindings,
            action_state: [false; Action::COUNT],
            pressed_keys: HashSet::new(),
        }
    }

    fn rebuild(&mut self, profiles: &[Profile], overrides: Option<&ActionOverrides>) {
        let mapping = build_mapping(&self.template, profiles, overrides);
        self.info.name = mapping.display_name;
        self.info.profile = mapping.profile;
        self.info.fallback = mapping.fallback;
        self.bindings = mapping.bindings;
        // После смены раскладки состояние действий выравнивается без событий:
        // иначе удержанная кнопка дала бы фантомное нажатие на следующем событии.
        self.reset_action_state_silently();
    }

    fn read_raw(&mut self) -> std::io::Result<Vec<InputEvent>> {
        let mut events = Vec::new();
        let mut buffer = [0u8; EVENT_SIZE * 32];

        loop {
            match self.file.read(&mut buffer) {
                Ok(0) => {
                    return Err(std::io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "evdev device closed",
                    ));
                }
                Ok(bytes_read) => {
                    let count = bytes_read / EVENT_SIZE;
                    for chunk in buffer[..count * EVENT_SIZE].chunks_exact(EVENT_SIZE) {
                        let event = unsafe {
                            std::ptr::read_unaligned(chunk.as_ptr().cast::<InputEvent>())
                        };
                        events.push(event);
                    }
                    if count < 32 {
                        break;
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }

        Ok(events)
    }

    fn binding_active(&self, binding: DirectBinding) -> bool {
        match binding {
            DirectBinding::Key(code) => self.pressed_keys.contains(&code),
            DirectBinding::Axis { code, sign } => {
                let Some(info) = self.template.abs_info.get(&code) else {
                    return false;
                };
                if info.maximum <= info.minimum {
                    return false;
                }
                let current = self.axis_values.get(&code).copied().unwrap_or(info.minimum);
                let range = (info.maximum - info.minimum) as f32;
                let normalized = (current - info.minimum) as f32 / range * 2.0 - 1.0;
                if sign > 0 {
                    normalized >= AXIS_THRESHOLD
                } else {
                    normalized <= -AXIS_THRESHOLD
                }
            }
        }
    }

    fn update_actions(&mut self, events: &mut Vec<ActionEvent>) {
        for action in Action::ALL {
            let index = action.index();
            let pressed = self.bindings[index]
                .iter()
                .any(|binding| self.binding_active(*binding));
            if self.action_state[index] == pressed {
                continue;
            }
            self.action_state[index] = pressed;
            events.push(ActionEvent {
                device_id: self.info.id.clone(),
                action,
                pressed,
            });
        }
    }

    fn reset_action_state_silently(&mut self) {
        for action in Action::ALL {
            let index = action.index();
            self.action_state[index] = self.bindings[index]
                .iter()
                .any(|binding| self.binding_active(*binding));
        }
    }

    fn apply_raw_state(&mut self, event: InputEvent) {
        match event.type_ {
            EV_KEY => {
                if event.value == 0 {
                    self.pressed_keys.remove(&event.code);
                } else {
                    self.pressed_keys.insert(event.code);
                }
            }
            EV_ABS => {
                self.axis_values.insert(event.code, event.value);
            }
            _ => {}
        }
    }

    fn apply_event(&mut self, event: InputEvent, events: &mut Vec<ActionEvent>) {
        self.apply_raw_state(event);
        self.update_actions(events);
    }

    fn apply_event_silent(&mut self, event: InputEvent) {
        self.apply_raw_state(event);
    }

    /// Нормализованное значение оси действия; для стиков −1..1, для
    /// триггеров 0..1. Кнопочные привязки дают 0/1 для триггеров.
    fn action_analog(&self, action: Action, unipolar: bool) -> f32 {
        let index = action.index();
        for binding in &self.bindings[index] {
            match *binding {
                DirectBinding::Axis { code, sign } => {
                    let Some(info) = self.template.abs_info.get(&code) else {
                        continue;
                    };
                    if info.maximum <= info.minimum {
                        continue;
                    }
                    let current = self.axis_values.get(&code).copied().unwrap_or(info.value);
                    let span = (info.maximum - info.minimum) as f32;
                    let raw = (current - info.minimum) as f32 / span;
                    if unipolar {
                        let value = if sign >= 0 { raw } else { 1.0 - raw };
                        return value.clamp(0.0, 1.0);
                    }
                    let value = raw * 2.0 - 1.0;
                    let signed = if sign >= 0 { value } else { -value };
                    return signed.clamp(-1.0, 1.0);
                }
                DirectBinding::Key(code) => {
                    let pressed = self.pressed_keys.contains(&code);
                    if pressed {
                        return if unipolar { 1.0 } else { 1.0 };
                    }
                    // Для стика кнопка без направления не даёт оси; продолжаем
                    // искать другую привязку (например, ось).
                    if unipolar {
                        return 0.0;
                    }
                }
            }
        }
        0.0
    }

    fn streaming_state(&self) -> StreamingGamepadState {
        let pressed = |action: Action| self.action_state[action.index()];
        let mut buttons = 0u32;
        for (action, bit) in [
            (Action::Accept, STREAM_BUTTON_ACCEPT),
            (Action::Back, STREAM_BUTTON_BACK),
            (Action::X, STREAM_BUTTON_X),
            (Action::Y, STREAM_BUTTON_Y),
            (Action::LeftShoulder, STREAM_BUTTON_LEFT_SHOULDER),
            (Action::RightShoulder, STREAM_BUTTON_RIGHT_SHOULDER),
            (Action::LeftStick, STREAM_BUTTON_LEFT_STICK),
            (Action::RightStick, STREAM_BUTTON_RIGHT_STICK),
            (Action::Start, STREAM_BUTTON_START),
            (Action::Select, STREAM_BUTTON_SELECT),
            (Action::Guide, STREAM_BUTTON_GUIDE),
            (Action::Up, STREAM_BUTTON_UP),
            (Action::Down, STREAM_BUTTON_DOWN),
            (Action::Left, STREAM_BUTTON_LEFT),
            (Action::Right, STREAM_BUTTON_RIGHT),
        ] {
            if pressed(action) {
                buttons |= bit;
            }
        }
        StreamingGamepadState {
            device_id: self.info.id.clone(),
            name: self.info.name.clone(),
            buttons,
            left_x: self.action_analog(Action::LeftStickX, false),
            left_y: self.action_analog(Action::LeftStickY, false),
            right_x: self.action_analog(Action::RightStickX, false),
            right_y: self.action_analog(Action::RightStickY, false),
            left_trigger: self.action_analog(Action::LeftTrigger, true),
            right_trigger: self.action_analog(Action::RightTrigger, true),
        }
    }

    fn capture_candidate(
        &self,
        event: InputEvent,
        target: Option<Action>,
    ) -> Option<BindingSpec> {
        match event.type_ {
            EV_KEY if event.value == 1 => {
                let code = event.code;
                self.template
                    .sdl_buttons
                    .contains(&code)
                    .then_some(BindingSpec::Button { code })
            }
            EV_ABS if (ABS_HAT0X..=ABS_HAT3Y).contains(&event.code) && event.value != 0 => {
                let previous = self.axis_values.get(&event.code).copied().unwrap_or(0);
                if previous != 0 {
                    return None;
                }
                let sign = if event.value < 0 { -1 } else { 1 };
                Some(BindingSpec::Axis {
                    code: event.code,
                    sign,
                })
            }
            EV_ABS if self.template.axes.contains(&event.code) => {
                // Стики/триггеры: ловим заметное отклонение от значения,
                // которое ось имела при открытии устройства (обычно центр
                // или край resting-положения триггера).
                let info = self.template.abs_info.get(&event.code)?;
                if info.maximum <= info.minimum {
                    return None;
                }
                let span = if info.minimum < 0 && info.maximum > 0 {
                    i64::from(info.maximum.abs()).max(i64::from(info.minimum.abs())) as f32
                } else {
                    (info.maximum - info.minimum) as f32
                };
                if span <= 0.0 {
                    return None;
                }
                let baseline = self
                    .template
                    .initial_axes
                    .get(&event.code)
                    .copied()
                    .unwrap_or(info.value);
                let delta = event.value - baseline;
                if (delta as f32 / span).abs() < CAPTURE_AXIS_RATIO {
                    return None;
                }
                // Центрированный стик: при перенастройке оси сохраняем
                // физическую ориентацию (aN, не aN~), независимо от того,
                // влево/вверх или вправо/вниз пользователь двинул стик.
                // У триггера покой на краю, поэтому знак берём из движения
                // от baseline (иначе инверсия оси триггера).
                let mid = (i64::from(info.minimum) + i64::from(info.maximum)) / 2;
                let half_range = i64::from(info.maximum - info.minimum) / 2;
                let centered = half_range > 0
                    && (i64::from(baseline) - mid).abs() <= half_range / 2;
                let axis_target = target.is_some_and(Action::is_axis_control);
                let sign = if axis_target && centered {
                    1
                } else if delta < 0 {
                    -1
                } else {
                    1
                };
                Some(BindingSpec::Axis {
                    code: event.code,
                    sign,
                })
            }
            _ => None,
        }
    }

    fn connected_change(&self) -> GamepadChange {
        GamepadChange {
            kind: ChangeKind::Connected,
            device: self.info.clone(),
        }
    }

    fn disconnected_change(&self) -> GamepadChange {
        GamepadChange {
            kind: ChangeKind::Disconnected,
            device: self.info.clone(),
        }
    }
}

struct Manager {
    active: bool,
    profiles_dir: String,
    profiles_loaded: bool,
    profiles: Vec<Profile>,
    devices: Vec<DeviceRuntime>,
    last_scan: Option<Instant>,
    overrides: HashMap<String, ActionOverrides>,
    capturing: bool,
    capture_action: Option<Action>,
    /// Ключ устройства, с которого ожидается захват (пусто — с любого).
    capture_key: Option<String>,
}

impl Default for Manager {
    fn default() -> Self {
        Self {
            active: false,
            profiles_dir: String::new(),
            profiles_loaded: false,
            profiles: Vec::new(),
            devices: Vec::new(),
            last_scan: None,
            overrides: HashMap::new(),
            capturing: false,
            capture_action: None,
            capture_key: None,
        }
    }
}

static MANAGER: OnceLock<Mutex<Manager>> = OnceLock::new();

fn manager() -> MutexGuard<'static, Manager> {
    MANAGER
        .get_or_init(|| Mutex::new(Manager::default()))
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

fn event_paths() -> Vec<PathBuf> {
    let mut paths: Vec<(u32, PathBuf)> = Vec::new();
    let Ok(entries) = fs::read_dir("/dev/input") else {
        return Vec::new();
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(index) = name.strip_prefix("event") else {
            continue;
        };
        if index.is_empty() || !index.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if let Ok(number) = index.parse::<u32>() {
            paths.push((number, entry.path()));
        }
    }

    paths.sort_by_key(|(number, _)| *number);
    paths.into_iter().map(|(_, path)| path).collect()
}

fn ensure_profiles(manager: &mut Manager, profiles_dir: &str) {
    if manager.profiles_loaded && manager.profiles_dir == profiles_dir {
        return;
    }

    manager.profiles = load_profiles(profiles_dir);
    manager.profiles_dir = profiles_dir.to_string();
    manager.profiles_loaded = true;
}

fn open_devices_for_manager(manager: &mut Manager) -> Vec<GamepadDevice> {
    let mut devices = Vec::new();
    for path in event_paths() {
        if let Some((file, template)) = open_device(&path) {
            let overrides = manager.overrides.get(&device_key(&template));
            let mapping = build_mapping(&template, &manager.profiles, overrides);
            devices.push(DeviceRuntime::new(file, template, mapping));
        }
    }
    manager.devices = devices;
    manager
        .devices
        .iter()
        .map(|device| device.info.clone())
        .collect()
}

/// Открыть геймпады и загрузить раскладки из `profiles_dir` (каталог с
/// подкаталогами `retroarch-joypad-autoconfig`). Повторный вызов идемпотентен.
pub fn connect(profiles_dir: &str) -> anyhow::Result<ConnectReport> {
    let mut manager = manager();
    if manager.active {
        return Ok(ConnectReport {
            devices: manager
                .devices
                .iter()
                .map(|device| device.info.clone())
                .collect(),
        });
    }

    ensure_profiles(&mut manager, profiles_dir);
    manager.active = true;
    manager.last_scan = Some(Instant::now());
    let devices = open_devices_for_manager(&mut manager);

    Ok(ConnectReport { devices })
}

/// Освободить все evdev-дескрипторы. Возвращает устройства, которые были
/// открыты на момент отключения: по ним UI показывает tooltip.
pub fn disconnect() -> Vec<GamepadDevice> {
    let mut manager = manager();
    manager.active = false;
    manager.last_scan = None;
    manager.capturing = false;
    manager.capture_action = None;
    manager.capture_key = None;
    manager
        .devices
        .drain(..)
        .map(|device| device.info)
        .collect()
}

/// Разбор пользовательской раскладки: ключ устройства → переопределения действий.
fn parse_mapping(json: &str) -> anyhow::Result<HashMap<String, ActionOverrides>> {
    let file: MappingConfigFile = serde_json::from_str(json)
        .map_err(|error| anyhow::anyhow!("gamepad mapping JSON: {error}"))?;
    let mut result = HashMap::new();

    for device in file.devices {
        let mut actions: ActionOverrides = [None; Action::COUNT];

        for (name, spec) in device.actions {
            let Some(action) = Action::from_name(&name) else {
                continue;
            };
            actions[action.index()] = Some(DirectBinding::from(spec));
        }

        result.insert(device.key, actions);
    }

    Ok(result)
}

/// Заменить пользовательские переназначения и пересобрать привязки.
/// Устройства без соединения получат новую раскладку при следующем connect.
pub fn set_mapping(json: &str) -> anyhow::Result<()> {
    let overrides = parse_mapping(json)?;
    let mut manager = manager();
    manager.overrides = overrides;

    let Manager {
        profiles,
        devices,
        overrides,
        ..
    } = &mut *manager;

    for device in devices {
        let overrides = overrides.get(&device_key(&device.template));
        device.rebuild(profiles, overrides);
    }

    Ok(())
}

/// Начать захват следующего ввода геймпада для переназначения.
/// `action` нужен, чтобы отличить захват оси стика от кнопки: для оси
/// центрированный стик сохраняет обычную ориентацию независимо от того,
/// в какую сторону его сначала наклонили.
pub fn capture_start(action: Option<&str>, device_key: Option<&str>) {
    let mut manager = manager();
    manager.capturing = true;
    manager.capture_action = action.and_then(Action::from_name);
    manager.capture_key = device_key
        .filter(|key| !key.is_empty())
        .map(str::to_string);
    for device in &mut manager.devices {
        device.reset_action_state_silently();
    }
}

/// Отменить захват кнопки (например, при закрытии попапа).
pub fn capture_cancel() {
    let mut manager = manager();
    manager.capturing = false;
    manager.capture_action = None;
    manager.capture_key = None;
    for device in &mut manager.devices {
        device.reset_action_state_silently();
    }
}

/// Перечитать раскладки и пересобрать привязки уже подключённых устройств.
/// Возвращает число загруженных профилей.
pub fn reload_profiles(profiles_dir: &str) -> anyhow::Result<u32> {
    let mut manager = manager();
    let profiles = load_profiles(profiles_dir);
    let count = profiles.len() as u32;
    let manager = &mut *manager;
    manager.profiles = profiles;
    manager.profiles_dir = profiles_dir.to_string();
    manager.profiles_loaded = true;

    let Manager {
        profiles: loaded_profiles,
        devices,
        overrides,
        ..
    } = manager;
    for device in devices {
        let overrides = overrides.get(&device_key(&device.template));
        device.rebuild(loaded_profiles.as_slice(), overrides);
    }

    Ok(count)
}

/// Открыт ли менеджер evdev-устройств (нужен фоновому стриминговому вводу).
pub fn is_active() -> bool {
    manager().active
}

/// Снимки всех подключённых контроллеров для клиентского стриминга.
pub fn streaming_states() -> Vec<StreamingGamepadState> {
    let manager = manager();
    if !manager.active {
        return Vec::new();
    }
    manager
        .devices
        .iter()
        .map(DeviceRuntime::streaming_state)
        .collect()
}

/// Снимок выбранного контроллера (или первого подключённого).
pub fn streaming_state(device_id: Option<&str>) -> Option<StreamingGamepadState> {
    let manager = manager();
    if !manager.active {
        return None;
    }
    if let Some(id) = device_id {
        if let Some(device) = manager.devices.iter().find(|device| device.info.id == id) {
            return Some(device.streaming_state());
        }
    }
    manager.devices.first().map(DeviceRuntime::streaming_state)
}

/// Прочитать накопленные события и изменить состояние действий.
pub fn poll() -> PollReport {
    let mut report = PollReport::default();
    let mut manager = manager();
    if !manager.active {
        return report;
    }

    let initial_capturing = manager.capturing;
    let capture_action = manager.capture_action;
    let capture_key = manager.capture_key.clone();
    let mut capturing = initial_capturing;
    let mut capture_done = false;
    let mut index = 0;
    while index < manager.devices.len() {
        let raw_events = match manager.devices[index].read_raw() {
            Ok(events) => events,
            Err(_) => {
                let device = manager.devices.remove(index);
                report.changes.push(device.disconnected_change());
                continue;
            }
        };

        for event in raw_events {
            let device = &mut manager.devices[index];
            // Захват слушает только выбранный геймпад: нажатие на другом
            // подключённом устройстве не должно переназначить чужую раскладку.
            let capture_target = capture_key
                .as_deref()
                .is_none_or(|key| key == device.info.key);
            if capturing && capture_target {
                if let Some(binding) = device.capture_candidate(event, capture_action) {
                    report.captured = Some(CapturedBinding {
                        device_id: device.info.id.clone(),
                        binding,
                    });
                    capturing = false;
                    capture_done = true;
                }
                device.apply_event_silent(event);
            } else if capture_done || capturing {
                device.apply_event_silent(event);
            } else {
                device.apply_event(event, &mut report.events);
            }
        }
        index += 1;
    }

    manager.capturing = capturing;
    if capture_done {
        manager.capture_action = None;
        manager.capture_key = None;
    }
    if capture_done || (initial_capturing && !capturing) {
        for device in &mut manager.devices {
            device.reset_action_state_silently();
        }
    }
    report.capturing = manager.capturing;

    let rescan = manager
        .last_scan
        .is_none_or(|last_scan| last_scan.elapsed() >= RESCAN_INTERVAL);
    if !rescan {
        return report;
    }
    manager.last_scan = Some(Instant::now());

    let paths = event_paths();
    let path_strings: HashSet<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();

    let mut index = 0;
    while index < manager.devices.len() {
        if !path_strings.contains(&manager.devices[index].template.path) {
            let device = manager.devices.remove(index);
            report.changes.push(device.disconnected_change());
        } else {
            index += 1;
        }
    }

    let known: HashSet<String> = manager
        .devices
        .iter()
        .map(|device| device.template.path.clone())
        .collect();
    for path in paths {
        let path_string = path.to_string_lossy().into_owned();
        if known.contains(&path_string) {
            continue;
        }
        let Some((file, template)) = open_device(&path) else {
            continue;
        };
        let overrides = manager.overrides.get(&device_key(&template));
        let mapping = build_mapping(&template, &manager.profiles, overrides);
        let device = DeviceRuntime::new(file, template, mapping);
        report.changes.push(device.connected_change());
        manager.devices.push(device);
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(name: &str, vendor: u16, product: u16) -> DeviceTemplate {
        DeviceTemplate {
            path: "/dev/input/event0".to_string(),
            name: name.to_string(),
            vendor_id: vendor,
            product_id: product,
            bus_type: 3,
            version_id: 0x0111,
            buttons: vec![BTN_SOUTH, BTN_EAST, 0x133, 0x134, BTN_TL, BTN_TR, BTN_SELECT, BTN_START, BTN_THUMBR],
            axes: vec![ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ],
            sdl_buttons: vec![BTN_SOUTH, BTN_EAST, 0x133, 0x134, BTN_TL, BTN_TR, BTN_SELECT, BTN_START, BTN_THUMBR],
            sdl_axes: vec![ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ],
            sdl_hats: [Some(0), None, None, None],
            abs_info: HashMap::from([
                (
                    ABS_X,
                    InputAbsInfo {
                        value: 0,
                        minimum: -32767,
                        maximum: 32767,
                        ..InputAbsInfo::default()
                    },
                ),
                (
                    ABS_Y,
                    InputAbsInfo {
                        value: 0,
                        minimum: -32767,
                        maximum: 32767,
                        ..InputAbsInfo::default()
                    },
                ),
                (
                    ABS_Z,
                    InputAbsInfo {
                        value: 0,
                        minimum: -32767,
                        maximum: 32767,
                        ..InputAbsInfo::default()
                    },
                ),
                (
                    ABS_RX,
                    InputAbsInfo {
                        value: 0,
                        minimum: -32767,
                        maximum: 32767,
                        ..InputAbsInfo::default()
                    },
                ),
                (
                    ABS_RY,
                    InputAbsInfo {
                        value: 0,
                        minimum: -32767,
                        maximum: 32767,
                        ..InputAbsInfo::default()
                    },
                ),
                (
                    ABS_RZ,
                    InputAbsInfo {
                        value: 0,
                        minimum: -32767,
                        maximum: 32767,
                        ..InputAbsInfo::default()
                    },
                ),
                (
                    ABS_HAT0X,
                    InputAbsInfo {
                        value: 0,
                        minimum: -1,
                        maximum: 1,
                        ..InputAbsInfo::default()
                    },
                ),
                (
                    ABS_HAT0Y,
                    InputAbsInfo {
                        value: 0,
                        minimum: -1,
                        maximum: 1,
                        ..InputAbsInfo::default()
                    },
                ),
            ]),
            initial_axes: HashMap::from([
                (ABS_X, 0),
                (ABS_Y, 0),
                (ABS_Z, 0),
                (ABS_RX, 0),
                (ABS_RY, 0),
                (ABS_RZ, 0),
                (ABS_HAT0X, 0),
                (ABS_HAT0Y, 0),
            ]),
        }
    }

    #[test]
    fn parses_retroarch_bindings() {
        assert_eq!(parse_raw_binding("0"), Some(RawBinding::Button(0)));
        assert_eq!(
            parse_raw_binding("\"+3\""),
            Some(RawBinding::Axis { index: 3, sign: 1 })
        );
        assert_eq!(
            parse_raw_binding("-1"),
            Some(RawBinding::Axis { index: 1, sign: -1 })
        );
        assert_eq!(
            parse_raw_binding("h0up"),
            Some(RawBinding::Hat {
                hat: 0,
                direction: HatDirection::Up
            })
        );
        assert_eq!(
            parse_raw_binding("h2right"),
            Some(RawBinding::Hat {
                hat: 2,
                direction: HatDirection::Right
            })
        );
        assert_eq!(parse_raw_binding(""), None);
        assert_eq!(parse_raw_binding("---"), None);
    }

    #[test]
    fn matches_profile_by_name_and_alt_name() {
        let fields = parse_cfg(
            r#"
            input_driver = "udev"
            input_device = "Xbox One S Wireless Controller"
            input_device_display_name = "Xbox One S"
            input_vendor_id = "1118"
            input_product_id = "2835"
            input_device_alt1 = "Wireless Controller"
            input_vendor_id_alt1 = "1356"
            input_product_id_alt1 = "2508"
            "#,
        );
        let profile = build_profile("xbox cfg", fields).expect("profile");
        let profiles = vec![profile];

        let matched = match_profile(&profiles, &template("Xbox One S Wireless Controller", 1118, 2835));
        assert!(matched.is_some());
        let (_, variant) = matched.unwrap();
        assert_eq!(variant.display_name.as_deref(), Some("Xbox One S"));

        let alt = match_profile(&profiles, &template("Wireless Controller", 1356, 2508));
        assert!(alt.is_some());

        let wrong_ids = match_profile(&profiles, &template("Xbox One S Wireless Controller", 1, 2));
        assert!(wrong_ids.is_none());
    }

    #[test]
    fn builds_profile_mapping_from_buttons_and_hats() {
        let fields = parse_cfg(
            r#"
            input_driver = "udev"
            input_device = "Xbox One S Wireless Controller"
            input_vendor_id = "1118"
            input_product_id = "2835"
            input_b_btn = "0"
            input_a_btn = "1"
            input_start_btn = "7"
            input_select_btn = "6"
            input_up_btn = "h0up"
            input_down_btn = "h0down"
            input_left_btn = "h0left"
            input_right_btn = "h0right"
            input_l_btn = "4"
            input_r_btn = "5"
            input_b_btn_label = "A"
            input_a_btn_label = "B"
            "#,
        );
        let profiles = vec![build_profile("xbox.cfg", fields).expect("profile")];
        let device = template("Xbox One S Wireless Controller", 1118, 2835);
        let mapping = build_mapping(&device, &profiles, None);

        assert!(!mapping.fallback);
        assert_eq!(mapping.display_name, "Xbox One S Wireless Controller");
        assert!(mapping.bindings[Action::Accept.index()].contains(&DirectBinding::Key(BTN_SOUTH)));
        assert!(mapping.bindings[Action::Back.index()].contains(&DirectBinding::Key(BTN_EAST)));
        assert!(mapping.bindings[Action::Up.index()].contains(&DirectBinding::Axis {
            code: ABS_HAT0Y,
            sign: -1
        }));
        assert!(mapping.bindings[Action::Down.index()].contains(&DirectBinding::Axis {
            code: ABS_HAT0Y,
            sign: 1
        }));
        assert!(mapping.bindings[Action::Left.index()].contains(&DirectBinding::Axis {
            code: ABS_HAT0X,
            sign: -1
        }));
        assert!(mapping.bindings[Action::Right.index()].contains(&DirectBinding::Axis {
            code: ABS_HAT0X,
            sign: 1
        }));
        assert!(mapping.bindings[Action::Start.index()].contains(&DirectBinding::Key(BTN_START)));
        assert!(mapping.bindings[Action::Select.index()].contains(&DirectBinding::Key(BTN_SELECT)));
        assert!(mapping.bindings[Action::LeftShoulder.index()].contains(&DirectBinding::Key(BTN_TL)));
        assert!(mapping.bindings[Action::RightShoulder.index()].contains(&DirectBinding::Key(BTN_TR)));
    }

    #[test]
    fn maps_all_standard_gamepad_controls() {
        let fields = parse_cfg(
            r#"
            input_driver = "udev"
            input_device = "Xbox 360 Wireless Receiver"
            input_b_btn = "0"
            input_a_btn = "1"
            input_y_btn = "2"
            input_x_btn = "3"
            input_select_btn = "6"
            input_start_btn = "7"
            input_l_btn = "4"
            input_r_btn = "5"
            input_r3_btn = "8"
            input_l2_axis = "+2"
            input_r2_axis = "+5"
            input_l_x_plus_axis = "+0"
            input_l_x_minus_axis = "-0"
            input_l_y_plus_axis = "+1"
            input_l_y_minus_axis = "-1"
            input_r_x_plus_axis = "+3"
            input_r_x_minus_axis = "-3"
            input_r_y_plus_axis = "+4"
            input_r_y_minus_axis = "-4"
            input_b_btn_label = "A"
            input_a_btn_label = "B"
            input_y_btn_label = "X"
            input_x_btn_label = "Y"
            input_menu_toggle_btn = "8"
            "#,
        );
        let profiles = vec![build_profile("xbox.cfg", fields).expect("profile")];
        let device = template("Xbox 360 Wireless Receiver", 1118, 1817);
        let mapping = build_mapping(&device, &profiles, None);

        assert!(mapping.bindings[Action::X.index()].contains(&DirectBinding::Key(0x133)));
        assert!(mapping.bindings[Action::Y.index()].contains(&DirectBinding::Key(0x134)));
        assert!(mapping.bindings[Action::LeftTrigger.index()].contains(&DirectBinding::Axis {
            code: ABS_Z,
            sign: 1
        }));
        assert!(mapping.bindings[Action::RightTrigger.index()].contains(&DirectBinding::Axis {
            code: ABS_RZ,
            sign: 1
        }));
        assert!(mapping.bindings[Action::RightStick.index()].contains(&DirectBinding::Key(BTN_THUMBR)));
        assert_eq!(mapping.bindings[Action::LeftStickX.index()], vec![DirectBinding::Axis {
            code: ABS_X,
            sign: 1
        }]);
        assert_eq!(mapping.bindings[Action::RightStickY.index()], vec![DirectBinding::Axis {
            code: ABS_RY,
            sign: 1
        }]);
    }

    #[test]
    fn overrides_standard_buttons_and_stick_axes_in_sdl_mapping() {
        let fields = parse_cfg(
            r#"
            input_driver = "udev"
            input_device = "Xbox 360 Wireless Receiver"
            input_b_btn = "0"
            input_a_btn = "1"
            input_y_btn = "2"
            input_x_btn = "3"
            input_select_btn = "6"
            input_start_btn = "7"
            input_l_btn = "4"
            input_r_btn = "5"
            input_r3_btn = "8"
            input_l2_axis = "+2"
            input_r2_axis = "+5"
            input_l_x_plus_axis = "+0"
            input_l_x_minus_axis = "-0"
            input_l_y_plus_axis = "+1"
            input_l_y_minus_axis = "-1"
            input_r_x_plus_axis = "+3"
            input_r_x_minus_axis = "-3"
            input_r_y_plus_axis = "+4"
            input_r_y_minus_axis = "-4"
            input_b_btn_label = "A"
            input_a_btn_label = "B"
            input_y_btn_label = "X"
            input_x_btn_label = "Y"
            "#,
        );
        let profiles = vec![build_profile("xbox.cfg", fields).expect("profile")];
        let device = template("Xbox 360 Wireless Receiver", 1118, 1817);
        let mut overrides: ActionOverrides = [None; Action::COUNT];

        overrides[Action::Accept.index()] = Some(DirectBinding::Key(BTN_THUMBR));
        overrides[Action::X.index()] = Some(DirectBinding::Key(BTN_SOUTH));
        overrides[Action::Y.index()] = Some(DirectBinding::Key(BTN_EAST));
        overrides[Action::LeftTrigger.index()] = Some(DirectBinding::Key(BTN_TL));
        overrides[Action::RightTrigger.index()] = Some(DirectBinding::Axis {
            code: ABS_RZ,
            sign: -1,
        });
        overrides[Action::LeftStickX.index()] = Some(DirectBinding::Axis {
            code: ABS_RX,
            sign: -1,
        });
        overrides[Action::LeftStickY.index()] = Some(DirectBinding::Axis {
            code: ABS_HAT0Y,
            sign: -1,
        });
        overrides[Action::RightStickY.index()] = Some(DirectBinding::Axis {
            code: ABS_RY,
            sign: -1,
        });
        overrides[Action::LeftStick.index()] = Some(DirectBinding::Key(BTN_TL));
        overrides[Action::Start.index()] = Some(DirectBinding::Key(BTN_SELECT));
        overrides[Action::Select.index()] = Some(DirectBinding::Key(BTN_START));

        let sdl = build_sdl_mappings(&device, &profiles, Some(&overrides));
        let line = &sdl[0];
        for expected in [
            "a:b8",
            "x:b0",
            "y:b1",
            "lefttrigger:b4",
            "righttrigger:a5~",
            "leftx:a3~",
            "lefty:h0.1",
            "rightx:a3",
            "righty:a4~",
            "leftstick:b4",
            "start:b6",
            "back:b7",
        ] {
            assert!(line.contains(expected), "missing {expected} in {line}");
        }
    }

    #[test]
    fn unremapped_device_keeps_retroarch_default_sdl_mapping() {
        let fields = parse_cfg(
            r#"
            input_driver = "udev"
            input_device = "Xbox 360 Wireless Receiver"
            input_vendor_id = "1118"
            input_product_id = "1817"
            input_b_btn = "0"
            input_a_btn = "1"
            input_y_btn = "2"
            input_x_btn = "3"
            input_select_btn = "6"
            input_start_btn = "7"
            input_l_btn = "4"
            input_r_btn = "5"
            input_up_btn = "h0up"
            input_down_btn = "h0down"
            input_left_btn = "h0left"
            input_right_btn = "h0right"
            input_l_x_plus_axis = "+0"
            input_l_x_minus_axis = "-0"
            input_l_y_plus_axis = "+1"
            input_l_y_minus_axis = "-1"
            input_r_x_plus_axis = "+3"
            input_r_x_minus_axis = "-3"
            input_r_y_plus_axis = "+4"
            input_r_y_minus_axis = "-4"
            input_l2_axis = "+2"
            input_r2_axis = "+5"
            "#,
        );
        let profiles = vec![build_profile("xbox.cfg", fields).expect("profile")];
        let device = template("Xbox 360 Wireless Receiver", 1118, 1817);

        // Без пользовательских привязок (не заремапленный геймпад) в файл
        // SDL попадает дефолтная раскладка из RetroArch-профиля.
        let default = build_sdl_mappings(&device, &profiles, None);
        assert_eq!(default.len(), 2, "USB and Bluetooth GUID");
        for expected in ["a:b0", "b:b1", "dpup:h0.1", "leftx:a0", "lefttrigger:a2"] {
            assert!(default[0].contains(expected), "missing {expected} in {}", default[0]);
        }

        // Пользовательское переназначение меняет только выбранное действие,
        // остальные поля остаются из дефолтной раскладки.
        let mut overrides: ActionOverrides = [None; Action::COUNT];
        overrides[Action::Accept.index()] = Some(DirectBinding::Key(BTN_THUMBR));
        let remapped = build_sdl_mappings(&device, &profiles, Some(&overrides));
        assert!(remapped[0].contains("a:b8"), "{}", remapped[0]);
        assert!(!remapped[0].contains("a:b0"), "{}", remapped[0]);
        assert!(remapped[0].contains("b:b1"), "{}", remapped[0]);
        assert!(remapped[0].contains("dpup:h0.1"), "{}", remapped[0]);
    }

    #[test]
    fn nintendo_label_swaps_accept_and_back() {
        let fields = parse_cfg(
            r#"
            input_driver = "udev"
            input_device = "Nintendo Switch Pro Controller"
            input_a_btn = "1"
            input_b_btn = "0"
            input_a_btn_label = "A"
            input_b_btn_label = "B"
            "#,
        );
        let profiles = vec![build_profile("switch.cfg", fields).expect("profile")];
        let device = template("Nintendo Switch Pro Controller", 0, 0);
        let mapping = build_mapping(&device, &profiles, None);

        assert!(mapping.bindings[Action::Accept.index()].contains(&DirectBinding::Key(BTN_EAST)));
        assert!(mapping.bindings[Action::Back.index()].contains(&DirectBinding::Key(BTN_SOUTH)));
    }

    #[test]
    fn falls_back_to_standard_gamepad_codes() {
        let profiles = Vec::new();
        let device = template("Unknown pad", 0, 0);
        let mapping = build_mapping(&device, &profiles, None);
        assert!(mapping.fallback);
        assert!(mapping.profile.is_none());
        assert!(!sdl_mappings_available(false, mapping.fallback));
        assert!(mapping.bindings[Action::Accept.index()].contains(&DirectBinding::Key(BTN_SOUTH)));
        assert!(mapping.bindings[Action::Back.index()].contains(&DirectBinding::Key(BTN_EAST)));
        assert!(mapping.bindings[Action::Up.index()].contains(&DirectBinding::Key(BTN_DPAD_UP)));
        assert!(mapping.bindings[Action::LeftShoulder.index()].contains(&DirectBinding::Key(BTN_TL)));
        assert!(mapping.bindings[Action::X.index()].contains(&DirectBinding::Key(BTN_NORTH)));
        assert!(mapping.bindings[Action::Y.index()].contains(&DirectBinding::Key(BTN_WEST)));
        assert!(mapping.bindings[Action::LeftTrigger.index()].contains(&DirectBinding::Axis {
            code: ABS_Z,
            sign: 1
        }));
        assert_eq!(mapping.bindings[Action::RightStickX.index()], vec![DirectBinding::Axis {
            code: ABS_RX,
            sign: 1
        }]);
    }

    #[test]
    fn detects_blacklisted_devices() {
        assert!(is_not_joystick("Some device System Control", 0, 0));
        assert!(is_not_joystick("Microsoft wireless device", 0x045e, 0x009d));
        assert!(!is_not_joystick("Xbox One S Wireless Controller", 1118, 2835));
    }

    #[test]
    fn emits_actions_on_evdev_events() {
        let device = template("Unknown pad", 0, 0);
        let mapping = build_mapping(&device, &Vec::new(), None);
        let file = File::open("/dev/null").expect("null device");
        let mut runtime = DeviceRuntime::new(file, device, mapping);
        let mut events = Vec::new();

        let mut event: InputEvent = unsafe { std::mem::zeroed() };
        event.type_ = EV_KEY;
        event.code = BTN_SOUTH;
        event.value = 1;
        runtime.apply_event(event, &mut events);
        assert!(events.iter().any(|item| item.action == Action::Accept && item.pressed));
        assert_eq!(runtime.action_state[Action::Accept.index()], true);

        events.clear();
        event.value = 0;
        runtime.apply_event(event, &mut events);
        assert!(events.iter().any(|item| item.action == Action::Accept && !item.pressed));
        assert_eq!(runtime.action_state[Action::Accept.index()], false);
    }

    #[test]
    fn axis_values_cross_threshold() {
        let device = template("Unknown pad", 0, 0);
        let mapping = build_mapping(&device, &Vec::new(), None);
        let file = File::open("/dev/null").expect("null device");
        let mut runtime = DeviceRuntime::new(file, device, mapping);
        let mut events = Vec::new();

        let mut event: InputEvent = unsafe { std::mem::zeroed() };
        event.type_ = EV_ABS;
        event.code = ABS_HAT0Y;
        event.value = -1;
        runtime.apply_event(event, &mut events);
        assert!(events.iter().any(|item| item.action == Action::Up && item.pressed));
        assert!(runtime.binding_active(DirectBinding::Axis {
            code: ABS_HAT0Y,
            sign: -1
        }));
    }

    #[test]
    fn config_parser_handles_inline_comments_and_case() {
        let fields = parse_cfg(
            r#"
            # comment
            INPUT_DRIVER = "udev"
            input_device = "JJ" # firmware v1.09
            input_b_btn_label = "A"
            "#,
        );
        assert_eq!(fields.get("input_driver").map(String::as_str), Some("udev"));
        assert_eq!(fields.get("input_device").map(String::as_str), Some("JJ"));
        assert_eq!(fields.get("input_b_btn_label").map(String::as_str), Some("A"));
    }

    #[test]
    fn connect_and_disconnect_are_idempotent_without_devices() {
        let root = std::env::temp_dir().join(format!(
            "protewine-gamepad-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("udev")).unwrap();
        fs::write(
            root.join("udev/test.cfg"),
            "input_driver = \"udev\"\ninput_device = \"No such pad\"\ninput_b_btn = \"0\"\n",
        )
        .unwrap();

        let profiles_dir = root.to_string_lossy().into_owned();
        let report = connect(&profiles_dir).expect("connect");
        assert!(report.devices.iter().all(|device| device.profile.is_none()));
        assert_eq!(reload_profiles(&profiles_dir).expect("reload"), 1);

        let _ = disconnect();
        assert!(disconnect().is_empty());
        let report = poll();
        assert!(report.events.is_empty() && report.changes.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn override_accept_to_r3_builds_wine_sdl_mapping() {
        let fields = parse_cfg(
            r#"
            input_driver = "udev"
            input_device = "Xbox 360 Wireless Receiver"
            input_vendor_id = "1118"
            input_product_id = "1817"
            input_b_btn = "0"
            input_a_btn = "1"
            input_y_btn = "2"
            input_x_btn = "3"
            input_select_btn = "6"
            input_start_btn = "7"
            input_l_btn = "4"
            input_r_btn = "5"
            input_r3_btn = "8"
            input_up_btn = "h0up"
            input_down_btn = "h0down"
            input_left_btn = "h0left"
            input_right_btn = "h0right"
            input_l_x_plus_axis = "+0"
            input_l_x_minus_axis = "-0"
            input_l_y_plus_axis = "+1"
            input_l_y_minus_axis = "-1"
            input_r_x_plus_axis = "+3"
            input_r_x_minus_axis = "-3"
            input_r_y_plus_axis = "+4"
            input_r_y_minus_axis = "-4"
            input_l2_axis = "+2"
            input_r2_axis = "+5"
            input_b_btn_label = "A"
            input_a_btn_label = "B"
            input_y_btn_label = "X"
            input_x_btn_label = "Y"
            input_r3_btn_label = "R3"
            "#,
        );
        let profiles = vec![build_profile("xbox.cfg", fields).expect("profile")];
        let device = template("Xbox 360 Wireless Receiver", 1118, 1817);
        let mut overrides: ActionOverrides = [None; Action::COUNT];
        overrides[Action::Accept.index()] = Some(DirectBinding::Key(BTN_THUMBR));

        let mapping = build_mapping(&device, &profiles, Some(&overrides));
        assert_eq!(
            mapping.bindings[Action::Accept.index()],
            vec![DirectBinding::Key(BTN_THUMBR)]
        );

        let labels = build_label_map(&device, &profiles);
        assert_eq!(
            binding_label(Some(DirectBinding::Key(BTN_THUMBR)), &labels),
            "R3"
        );

        let sdl = build_sdl_mappings(&device, &profiles, Some(&overrides));
        assert_eq!(sdl.len(), 2, "USB and Bluetooth GUID");
        assert!(sdl[0].starts_with("030000005e0400001907000011010000,"));
        assert!(sdl[1].starts_with("050000005e0400001907000011010000,"));
        assert!(sdl[0].contains("a:b8"), "{}", sdl[0]);
        assert!(!sdl[0].contains("a:b0"), "{}", sdl[0]);
        assert!(sdl[0].contains("b:b1"), "{}", sdl[0]);
        assert!(sdl[0].contains("x:b2"), "{}", sdl[0]);
        assert!(sdl[0].contains("y:b3"), "{}", sdl[0]);
        assert!(sdl[0].contains("leftshoulder:b4"), "{}", sdl[0]);
        assert!(sdl[0].contains("rightshoulder:b5"), "{}", sdl[0]);
        assert!(sdl[0].contains("back:b6"), "{}", sdl[0]);
        assert!(sdl[0].contains("start:b7"), "{}", sdl[0]);
        assert!(sdl[0].contains("rightstick:b8"), "{}", sdl[0]);
        assert!(sdl[0].contains("dpup:h0.1"), "{}", sdl[0]);
        assert!(sdl[0].contains("dpdown:h0.4"), "{}", sdl[0]);
        assert!(sdl[0].contains("dpleft:h0.8"), "{}", sdl[0]);
        assert!(sdl[0].contains("dpright:h0.2"), "{}", sdl[0]);
        assert!(sdl[0].contains("leftx:a0"), "{}", sdl[0]);
        assert!(sdl[0].contains("rightx:a3"), "{}", sdl[0]);
        assert!(sdl[0].contains("lefttrigger:a2"), "{}", sdl[0]);
        assert!(sdl[0].contains("righttrigger:a5"), "{}", sdl[0]);
        assert!(sdl[0].contains("platform:Linux"), "{}", sdl[0]);
    }

    #[test]
    fn inverted_axes_use_trailing_tilde() {
        let template = template("Test", 0x1234, 0x5678);
        // ABS_Y — левый стик по вертикали; минус-половина с положительным
        // знаком означает инверсию оси.
        let mut fields = HashMap::new();
        fields.insert("input_l_x_plus_axis".to_string(), "+0".to_string());
        fields.insert("input_l_y_minus_axis".to_string(), "+1".to_string());
        fields.insert("input_l2_axis".to_string(), "-2".to_string());

        let left_x = stick_axis_binding(
            &fields,
            &template,
            "input_l_x_plus_axis",
            "input_l_x_minus_axis",
        )
        .expect("left x");
        let left_y = stick_axis_binding(
            &fields,
            &template,
            "input_l_y_plus_axis",
            "input_l_y_minus_axis",
        )
        .expect("left y");
        assert_eq!(
            sdl_axis_token(&template, left_x).as_deref(),
            Some("a0"),
        );
        assert_eq!(
            sdl_axis_token(&template, left_y).as_deref(),
            Some("a1~"),
        );
        assert_eq!(
            sdl_axis_token(&template, DirectBinding::Axis { code: ABS_RY, sign: -1 }).as_deref(),
            Some("a4~"),
        );
    }

    #[test]
    fn centered_stick_axis_keeps_orientation_when_remapping_axis() {
        let device = template("Unknown pad", 0, 0);
        let mapping = build_mapping(&device, &Vec::new(), None);
        let file = File::open("/dev/null").expect("null device");
        let runtime = DeviceRuntime::new(file, device, mapping);
        let mut event: InputEvent = unsafe { std::mem::zeroed() };
        event.type_ = EV_ABS;
        event.code = ABS_RX;

        // Для кнопки направление наклона важно: левый наклон = -aN.
        event.value = -32767;
        assert_eq!(
            runtime.capture_candidate(event, Some(Action::Accept)),
            Some(BindingSpec::Axis {
                code: ABS_RX,
                sign: -1
            })
        );
        // Для оси стика центрированный физический стик не инвертируется.
        assert_eq!(
            runtime.capture_candidate(event, Some(Action::LeftStickX)),
            Some(BindingSpec::Axis {
                code: ABS_RX,
                sign: 1
            })
        );
        event.value = 32767;
        assert_eq!(
            runtime.capture_candidate(event, Some(Action::LeftStickX)),
            Some(BindingSpec::Axis {
                code: ABS_RX,
                sign: 1
            })
        );
    }

    #[test]
    fn mapping_json_uses_camel_case_and_round_trips() {
        let button = BindingSpec::Button { code: BTN_THUMBR };
        assert_eq!(
            serde_json::to_string(&button).unwrap(),
            r#"{"type":"button","code":318}"#
        );
        let axis = BindingSpec::Axis {
            code: ABS_HAT0Y,
            sign: -1,
        };
        assert_eq!(
            serde_json::to_string(&axis).unwrap(),
            r#"{"type":"axis","code":17,"sign":-1}"#
        );

        let json = r#"{
            "version": 1,
            "devices": [{
                "key": "045e:0719",
                "actions": {
                    "accept": {"type": "button", "code": 318},
                    "leftShoulder": {"type": "axis", "code": 17, "sign": -1},
                    "leftStickX": {"type": "axis", "code": 3, "sign": -1},
                    "unknown": {"type": "button", "code": 1}
                }
            }]
        }"#;
        let parsed = parse_mapping(json).expect("mapping");
        let actions = parsed.get("045e:0719").expect("device");
        assert_eq!(
            actions[Action::Accept.index()],
            Some(DirectBinding::Key(BTN_THUMBR))
        );
        assert_eq!(
            actions[Action::LeftShoulder.index()],
            Some(DirectBinding::Axis {
                code: ABS_HAT0Y,
                sign: -1
            })
        );
        assert_eq!(
            actions[Action::LeftStickX.index()],
            Some(DirectBinding::Axis {
                code: ABS_RX,
                sign: -1
            })
        );
        assert_eq!(Action::from_name("L2"), Some(Action::LeftTrigger));
        assert_eq!(Action::from_name("R3"), Some(Action::RightStick));
        assert_eq!(Action::from_name("leftStickX"), Some(Action::LeftStickX));
    }

    #[test]
    fn captures_button_and_hat_for_remapping() {
        let device = template("Unknown pad", 0, 0);
        let mapping = build_mapping(&device, &Vec::new(), None);
        let file = File::open("/dev/null").expect("null device");
        let mut runtime = DeviceRuntime::new(file, device, mapping);

        let mut event: InputEvent = unsafe { std::mem::zeroed() };
        event.type_ = EV_KEY;
        event.code = BTN_THUMBR;
        event.value = 1;
        assert_eq!(
            runtime.capture_candidate(event, None),
            Some(BindingSpec::Button { code: BTN_THUMBR })
        );
        runtime.apply_event_silent(event);
        assert!(runtime.pressed_keys.contains(&BTN_THUMBR));

        event.value = 0;
        assert_eq!(runtime.capture_candidate(event, None), None);
        runtime.apply_event_silent(event);
        assert!(!runtime.pressed_keys.contains(&BTN_THUMBR));

        event.type_ = EV_ABS;
        event.code = ABS_HAT0Y;
        event.value = -1;
        assert_eq!(
            runtime.capture_candidate(event, None),
            Some(BindingSpec::Axis {
                code: ABS_HAT0Y,
                sign: -1
            })
        );
        runtime.apply_event_silent(event);
        event.value = -1;
        assert_eq!(runtime.capture_candidate(event, None), None, "repeated hat is not captured");
        event.value = 0;
        runtime.apply_event_silent(event);
        event.value = 1;
        assert_eq!(
            runtime.capture_candidate(event, None),
            Some(BindingSpec::Axis {
                code: ABS_HAT0Y,
                sign: 1
            })
        );
    }

    #[test]
    fn captures_analog_axis_for_remapping() {
        let device = template("Unknown pad", 0, 0);
        let mapping = build_mapping(&device, &Vec::new(), None);
        let file = File::open("/dev/null").expect("null device");
        let runtime = DeviceRuntime::new(file, device, mapping);
        let mut event: InputEvent = unsafe { std::mem::zeroed() };
        event.type_ = EV_ABS;

        event.code = ABS_RX;
        event.value = 32767;
        assert_eq!(
            runtime.capture_candidate(event, None),
            Some(BindingSpec::Axis {
                code: ABS_RX,
                sign: 1
            })
        );

        event.value = -32767;
        assert_eq!(
            runtime.capture_candidate(event, None),
            Some(BindingSpec::Axis {
                code: ABS_RX,
                sign: -1
            })
        );

        // Мелкое дрожание стика не должно перехватывать захват.
        event.code = ABS_X;
        event.value = 1000;
        assert_eq!(runtime.capture_candidate(event, None), None);
    }
}
