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

use serde::Serialize;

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
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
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

/// Удержание крестовины/стика: повтор как у клавиатуры.
const AXIS_THRESHOLD: f32 = 0.5;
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
const BACK_KEYS: &[&str] = &[
    "input_select_btn",
    "input_select_axis",
    "input_menu_toggle_btn",
    "input_menu_toggle",
];
const SHOULDER_LEFT_KEYS: &[&str] = &["input_l_btn", "input_l_axis"];
const SHOULDER_RIGHT_KEYS: &[&str] = &["input_r_btn", "input_r_axis"];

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
    Accept,
    Back,
    LeftShoulder,
    RightShoulder,
}

impl Action {
    const ALL: [Action; 8] = [
        Action::Up,
        Action::Down,
        Action::Left,
        Action::Right,
        Action::Accept,
        Action::Back,
        Action::LeftShoulder,
        Action::RightShoulder,
    ];

    fn index(self) -> usize {
        match self {
            Action::Up => 0,
            Action::Down => 1,
            Action::Left => 2,
            Action::Right => 3,
            Action::Accept => 4,
            Action::Back => 5,
            Action::LeftShoulder => 6,
            Action::RightShoulder => 7,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GamepadDevice {
    pub id: String,
    pub name: String,
    pub device_name: String,
    pub profile: Option<String>,
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub bus_type: u16,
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

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PollReport {
    pub events: Vec<ActionEvent>,
    pub changes: Vec<GamepadChange>,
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
    buttons: Vec<u16>,
    axes: Vec<u16>,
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

    Some((
        file,
        DeviceTemplate {
            path: path.to_string_lossy().into_owned(),
            name,
            vendor_id: id.vendor,
            product_id: id.product,
            bus_type: id.bustype,
            buttons,
            axes,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

fn extend_unique(target: &mut Vec<DirectBinding>, source: Vec<DirectBinding>) {
    for binding in source {
        if !target.contains(&binding) {
            target.push(binding);
        }
    }
}

fn fallback_bindings() -> [Vec<DirectBinding>; 8] {
    let axis = |code: u16, sign: i8| DirectBinding::Axis { code, sign };
    let key = DirectBinding::Key;
    let mut bindings: [Vec<DirectBinding>; 8] = std::array::from_fn(|_| Vec::new());

    bindings[Action::Up.index()] = vec![
        axis(ABS_HAT0Y, -1),
        axis(ABS_Y, -1),
        key(BTN_DPAD_UP),
    ];
    bindings[Action::Down.index()] = vec![
        axis(ABS_HAT0Y, 1),
        axis(ABS_Y, 1),
        key(BTN_DPAD_DOWN),
    ];
    bindings[Action::Left.index()] = vec![
        axis(ABS_HAT0X, -1),
        axis(ABS_X, -1),
        key(BTN_DPAD_LEFT),
    ];
    bindings[Action::Right.index()] = vec![
        axis(ABS_HAT0X, 1),
        axis(ABS_X, 1),
        key(BTN_DPAD_RIGHT),
    ];
    bindings[Action::Accept.index()] = vec![key(BTN_SOUTH), key(BTN_START)];
    bindings[Action::Back.index()] = vec![key(BTN_EAST), key(BTN_SELECT), key(BTN_MODE)];
    bindings[Action::LeftShoulder.index()] = vec![key(BTN_TL)];
    bindings[Action::RightShoulder.index()] = vec![key(BTN_TR)];

    bindings
}

struct DeviceMapping {
    display_name: String,
    profile: Option<String>,
    fallback: bool,
    bindings: [Vec<DirectBinding>; 8],
}

fn build_mapping(template: &DeviceTemplate, profiles: &[Profile]) -> DeviceMapping {
    let fallback = fallback_bindings();
    let Some((profile, variant)) = match_profile(profiles, template) else {
        return DeviceMapping {
            display_name: template.name.clone(),
            profile: None,
            fallback: true,
            bindings: fallback,
        };
    };

    let fields = &profile.fields;
    let mut bindings: [Vec<DirectBinding>; 8] = std::array::from_fn(|_| Vec::new());
    {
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

        bindings[Action::Up.index()] = collect_bindings(fields, DIR_UP_KEYS, template);
        bindings[Action::Down.index()] = collect_bindings(fields, DIR_DOWN_KEYS, template);
        bindings[Action::Left.index()] = collect_bindings(fields, DIR_LEFT_KEYS, template);
        bindings[Action::Right.index()] = collect_bindings(fields, DIR_RIGHT_KEYS, template);

        bindings[Action::Accept.index()] = collect_bindings(fields, accept_keys, template);
        extend_unique(
            &mut bindings[Action::Accept.index()],
            collect_bindings(fields, START_KEYS, template),
        );

        bindings[Action::Back.index()] = collect_bindings(fields, back_keys, template);
        extend_unique(
            &mut bindings[Action::Back.index()],
            collect_bindings(fields, BACK_KEYS, template),
        );

        bindings[Action::LeftShoulder.index()] =
            collect_bindings(fields, SHOULDER_LEFT_KEYS, template);
        bindings[Action::RightShoulder.index()] =
            collect_bindings(fields, SHOULDER_RIGHT_KEYS, template);
    }

    for index in 0..bindings.len() {
        if bindings[index].is_empty() {
            bindings[index] = fallback[index].clone();
        }
    }

    let display_name = variant
        .display_name
        .or_else(|| variant.device.clone())
        .unwrap_or_else(|| template.name.clone());

    DeviceMapping {
        display_name,
        profile: Some(profile.file.clone()),
        fallback: false,
        bindings,
    }
}

struct DeviceRuntime {
    file: File,
    template: DeviceTemplate,
    info: GamepadDevice,
    bindings: [Vec<DirectBinding>; 8],
    action_state: [bool; 8],
    pressed_keys: HashSet<u16>,
    axis_values: HashMap<u16, i32>,
}

impl DeviceRuntime {
    fn new(file: File, template: DeviceTemplate, mapping: DeviceMapping) -> Self {
        let info = GamepadDevice {
            id: template.path.clone(),
            name: mapping.display_name,
            device_name: template.name.clone(),
            profile: mapping.profile,
            path: template.path.clone(),
            vendor_id: template.vendor_id,
            product_id: template.product_id,
            bus_type: template.bus_type,
            fallback: mapping.fallback,
        };

        Self {
            file,
            axis_values: template.initial_axes.clone(),
            template,
            info,
            bindings: mapping.bindings,
            action_state: [false; 8],
            pressed_keys: HashSet::new(),
        }
    }

    fn rebuild(&mut self, profiles: &[Profile]) {
        let mapping = build_mapping(&self.template, profiles);
        self.info.name = mapping.display_name;
        self.info.profile = mapping.profile;
        self.info.fallback = mapping.fallback;
        self.bindings = mapping.bindings;
        self.action_state = [false; 8];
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

    fn apply_event(&mut self, event: InputEvent, events: &mut Vec<ActionEvent>) {
        match event.type_ {
            EV_KEY => {
                if event.value == 0 {
                    self.pressed_keys.remove(&event.code);
                } else {
                    self.pressed_keys.insert(event.code);
                }
                self.update_actions(events);
            }
            EV_ABS => {
                self.axis_values.insert(event.code, event.value);
                self.update_actions(events);
            }
            _ => {}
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
            let mapping = build_mapping(&template, &manager.profiles);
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
    manager
        .devices
        .drain(..)
        .map(|device| device.info)
        .collect()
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
        ..
    } = manager;
    for device in devices {
        device.rebuild(loaded_profiles.as_slice());
    }

    Ok(count)
}

/// Прочитать накопленные события и изменить состояние действий.
pub fn poll() -> PollReport {
    let mut report = PollReport::default();
    let mut manager = manager();
    if !manager.active {
        return report;
    }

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
            device.apply_event(event, &mut report.events);
        }
        index += 1;
    }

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
        let mapping = build_mapping(&template, &manager.profiles);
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
            buttons: vec![BTN_SOUTH, BTN_EAST, 0x133, 0x134, BTN_TL, BTN_TR, BTN_SELECT, BTN_START],
            axes: vec![ABS_X, ABS_Y, 0x03, 0x04],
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
        let mapping = build_mapping(&device, &profiles);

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
        let mapping = build_mapping(&device, &profiles);

        assert!(mapping.bindings[Action::Accept.index()].contains(&DirectBinding::Key(BTN_EAST)));
        assert!(mapping.bindings[Action::Back.index()].contains(&DirectBinding::Key(BTN_SOUTH)));
    }

    #[test]
    fn falls_back_to_standard_gamepad_codes() {
        let profiles = Vec::new();
        let device = template("Unknown pad", 0, 0);
        let mapping = build_mapping(&device, &profiles);
        assert!(mapping.fallback);
        assert!(mapping.profile.is_none());
        assert!(mapping.bindings[Action::Accept.index()].contains(&DirectBinding::Key(BTN_SOUTH)));
        assert!(mapping.bindings[Action::Back.index()].contains(&DirectBinding::Key(BTN_EAST)));
        assert!(mapping.bindings[Action::Up.index()].contains(&DirectBinding::Key(BTN_DPAD_UP)));
        assert!(mapping.bindings[Action::LeftShoulder.index()].contains(&DirectBinding::Key(BTN_TL)));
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
        let mapping = build_mapping(&device, &Vec::new());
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
        let mapping = build_mapping(&device, &Vec::new());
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
}
