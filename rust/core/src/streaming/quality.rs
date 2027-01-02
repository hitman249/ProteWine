//! Адаптация качества для каждого клиента.
//!
//! Контроллер анализирует RTT, jitter, потери, доступную полосу, FPS,
//! задержки декодирования/отрисовки, размер очереди и текущий битрейт. При
//! ухудшении сначала снижается битрейт, затем профиль разрешения, затем FPS;
//! восстановление идёт постепенно с гистерезисом и cooldown, чтобы качество не
//! дёргалось на нестабильном соединении. Суммарная исходящая нагрузка Host
//! ограничивается с резервом под управляющий трафик и звук.

use serde::{Deserialize, Serialize};

use crate::streaming::diagnostics::NetworkMetrics;

pub const AUDIO_BITRATE_KBPS: u32 = 128;
pub const CONTROL_RESERVE_KBPS_PER_CLIENT: u32 = 64;
pub const PROFILE_COUNT: usize = 4;

/// Профиль качества: целевое разрешение, FPS и потолок битрейта.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QualityProfile {
    pub id: u8,
    pub label: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub max_bitrate_kbps: u32,
    pub default_bitrate_kbps: u32,
}

/// Профили качества: 720p и 1080p в вариантах 30 и 60 FPS. Разрешение
/// может быть уменьшено до нативного размера захвата с сохранением
/// соотношения сторон. Порядок id монотонно убывает по качеству: при
/// деградации контроллер сначала снижает FPS, затем разрешение.
pub const PROFILES: [QualityProfile; PROFILE_COUNT] = [
    QualityProfile {
        id: 0,
        label: "720p30",
        width: 1280,
        height: 720,
        fps: 30,
        max_bitrate_kbps: 4_000,
        default_bitrate_kbps: 3_000,
    },
    QualityProfile {
        id: 1,
        label: "720p60",
        width: 1280,
        height: 720,
        fps: 60,
        max_bitrate_kbps: 5_500,
        default_bitrate_kbps: 4_000,
    },
    QualityProfile {
        id: 2,
        label: "1080p30",
        width: 1920,
        height: 1080,
        fps: 30,
        max_bitrate_kbps: 8_000,
        default_bitrate_kbps: 6_000,
    },
    QualityProfile {
        id: 3,
        label: "1080p60",
        width: 1920,
        height: 1080,
        fps: 60,
        max_bitrate_kbps: 11_000,
        default_bitrate_kbps: 8_000,
    },
];

/// Профиль по умолчанию для новых клиентов и клиентов без явного выбора.
pub const DEFAULT_PROFILE_ID: u8 = 3;

pub fn profile_by_id(id: u8) -> QualityProfile {
    PROFILES[usize::from(id).min(PROFILE_COUNT - 1)]
}

/// Разбор строкового имени профиля из UI и signaling. Старые имена
/// (`low`, `medium`, `high`, `ultra`) поддерживаются как алиасы, чтобы не
/// ломать совместимость с уже запущенными клиентами.
pub fn parse_profile_id(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "720p30" | "low30" | "low 30" => Some(0),
        "720p60" | "low" => Some(1),
        "1080p30" | "medium30" | "medium 30" => Some(2),
        "1080p60" | "medium" | "high" | "ultra" => Some(3),
        _ => None,
    }
}

/// Входные данные одного шага адаптации (обычно раз в 500 ms).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualitySample {
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_percent: f32,
    pub available_kbps: u32,
    pub fps: f32,
    pub decode_ms: f32,
    pub render_ms: f32,
    pub queue_frames: u32,
    pub current_bitrate_kbps: u32,
    pub now_ms: u64,
}

impl QualitySample {
    pub fn from_network(metrics: &NetworkMetrics, now_ms: u64) -> Self {
        Self {
            rtt_ms: metrics.rtt_ms,
            jitter_ms: metrics.jitter_ms,
            loss_percent: metrics.loss_percent,
            available_kbps: metrics.available_kbps,
            fps: metrics.frames_per_second,
            decode_ms: 0.0,
            render_ms: 0.0,
            queue_frames: metrics.queue_frames,
            current_bitrate_kbps: metrics.bitrate_kbps,
            now_ms,
        }
    }
}

/// Действие контроллера (для журнала/диагностики).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityAction {
    None,
    LowerBitrate,
    RaiseBitrate,
    LowerProfile,
    RaiseProfile,
    LowerFps,
    RaiseFps,
}

/// Решение контроллера: новые параметры кодирования для клиента.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityDecision {
    pub profile_id: u8,
    pub bitrate_kbps: u32,
    pub fps: u32,
    pub action: QualityAction,
}

/// Контроллер качества одного клиента с гистерезисом и cooldown.
pub struct QualityController {
    profile_id: u8,
    min_profile_id: u8,
    max_profile_id: u8,
    bitrate_kbps: u32,
    fps: u32,
    min_fps: u32,
    bad_streak: u32,
    good_streak: u32,
    last_switch_ms: u64,
    native_width: u32,
    native_height: u32,
    last_action: QualityAction,
    /// Верхняя граница битрейта, выбранная вручную в UI клиента.
    manual_limit: Option<u32>,
    /// Верхняя граница, выделенная общим бюджетом Host.
    budget_limit: u32,
    /// FPS снижен из-за нехватки производительности клиента (декод/FSR), а не
    /// из-за сети: автоматически поднимать его обратно нельзя, иначе качество
    /// будет дёргаться каждые 10 секунд.
    client_fps_capped: bool,
}

const DEGRADE_STREAK: u32 = 3;
const RECOVER_BITRATE_STREAK: u32 = 20;
const RECOVER_PROFILE_STREAK: u32 = 60;
const PROFILE_COOLDOWN_MS: u64 = 3_000;
const BITRATE_COOLDOWN_MS: u64 = 1_000;
const FPS_COOLDOWN_MS: u64 = 2_500;
const LOSS_BAD: f32 = 5.0;
const LOSS_SEVERE: f32 = 12.0;
const RTT_BAD_MS: f32 = 120.0;
const RTT_SEVERE_MS: f32 = 250.0;
const JITTER_BAD_MS: f32 = 30.0;
const LOSS_GOOD: f32 = 1.0;
const RTT_GOOD_MS: f32 = 50.0;
const JITTER_GOOD_MS: f32 = 10.0;
const BITRATE_STEP_DOWN: f32 = 0.80;
const BITRATE_STEP_UP: f32 = 1.10;

impl QualityController {
    pub fn new(
        initial_profile: u8,
        min_profile: u8,
        max_profile: u8,
        native_width: u32,
        native_height: u32,
        initial_bitrate_kbps: Option<u32>,
        now_ms: u64,
    ) -> Self {
        let max_profile = max_profile.min(PROFILE_COUNT as u8 - 1);
        let min_profile = min_profile.min(max_profile);
        let profile_id = initial_profile.clamp(min_profile, max_profile);
        let native_width = native_width.max(2);
        let native_height = native_height.max(2);
        let profile = profile_by_id(profile_id);
        let bitrate = initial_bitrate_kbps
            .unwrap_or(profile.default_bitrate_kbps)
            .clamp(300, profile.max_bitrate_kbps);
        Self {
            profile_id,
            min_profile_id: min_profile,
            max_profile_id: max_profile,
            bitrate_kbps: bitrate,
            fps: profile.fps,
            min_fps: 30,
            bad_streak: 0,
            good_streak: 0,
            last_switch_ms: now_ms,
            native_width,
            native_height,
            last_action: QualityAction::None,
            manual_limit: initial_bitrate_kbps,
            budget_limit: u32::MAX,
            client_fps_capped: false,
        }
    }

    fn effective_ceiling(&self) -> u32 {
        let profile = profile_by_id(self.profile_id);
        // Потолок адаптации — max_bitrate профиля (а не default), иначе
        // восстановление никогда не достигает заявленного максимума.
        let manual = self.manual_limit.unwrap_or(profile.max_bitrate_kbps);
        profile
            .max_bitrate_kbps
            .min(manual)
            .min(self.budget_limit)
            .max(300)
    }

    /// Ограничить битрейт общим бюджетом исходящего канала Host.
    pub fn set_budget_limit(&mut self, limit_kbps: u32) {
        self.budget_limit = limit_kbps.max(300);
        let ceiling = self.effective_ceiling();
        if self.bitrate_kbps > ceiling {
            self.bitrate_kbps = ceiling;
            self.last_action = QualityAction::LowerBitrate;
        }
    }

    pub fn profile_id(&self) -> u8 {
        self.profile_id
    }

    pub fn bitrate_kbps(&self) -> u32 {
        self.bitrate_kbps
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn last_action(&self) -> QualityAction {
        self.last_action
    }

    /// Обновить исходный (нативный) размер кадров захвата. Меняется, если
    /// игра/окно сменили разрешение или PipeWire отдал другой размер.
    pub fn set_native_size(&mut self, width: u32, height: u32) {
        self.native_width = width.max(2);
        self.native_height = height.max(2);
    }

    /// Итоговый размер потока профиля с сохранением соотношения сторон
    /// нативного захвата. Никогда не апскейлит выше нативного размера и
    /// округляет размеры вниз до чётных (NV12/макроблоки), чтобы округление
    /// само не превысило исходный кадр.
    pub fn target_size(&self) -> (u32, u32) {
        let profile = profile_by_id(self.profile_id);
        let native_width = self.native_width.max(2);
        let native_height = self.native_height.max(2);
        let target_width = profile.width.min(native_width);
        let target_height = profile.height.min(native_height);
        let aspect_target = f64::from(target_width) / f64::from(target_height);
        let aspect_native = f64::from(native_width) / f64::from(native_height);
        let (width, height) = if aspect_native > aspect_target {
            (
                target_width,
                (f64::from(target_width) / aspect_native).round().max(2.0) as u32,
            )
        } else {
            (
                (f64::from(target_height) * aspect_native).round().max(2.0) as u32,
                target_height,
            )
        };
        let even = |value: u32| -> u32 { (value & !1).max(2) };
        (
            even(width).min(even(native_width)),
            even(height).min(even(native_height)),
        )
    }

    pub fn current(&self) -> QualityDecision {
        QualityDecision {
            profile_id: self.profile_id,
            bitrate_kbps: self.bitrate_kbps,
            fps: self.fps,
            action: self.last_action,
        }
    }

    /// Плохие сетевые условия: только они повод снижать битрейт/профиль.
    /// Медленный декодер/FSR клиента снижением битрейта не лечится — для
    /// этого отдельно уменьшается FPS потока.
    fn is_bad(sample: &QualitySample) -> bool {
        sample.loss_percent >= LOSS_BAD
            || sample.rtt_ms >= RTT_BAD_MS
            || sample.jitter_ms >= JITTER_BAD_MS
    }

    fn is_severe(sample: &QualitySample) -> bool {
        sample.loss_percent >= LOSS_SEVERE || sample.rtt_ms >= RTT_SEVERE_MS
    }

    /// Клиент не успевает декодировать/отрисовать поток (очередь растёт или
    /// фактический FPS сильно ниже целевого).
    fn client_is_slow(&self, sample: &QualitySample) -> bool {
        (sample.fps > 0.0 && sample.fps < self.fps as f32 * 0.65)
            // Очередь 4+ кадра — уже заметный backlog: при 48 FPS и клиенте
            // на 45 FPS он растёт медленно, и порог 6 давал лишние 15–20 с
            // растущей задержки до снижения FPS.
            || sample.queue_frames >= 4
    }

    fn is_good(&self, sample: &QualitySample) -> bool {
        sample.loss_percent <= LOSS_GOOD
            && sample.rtt_ms <= RTT_GOOD_MS
            && sample.jitter_ms <= JITTER_GOOD_MS
            && sample.queue_frames <= 2
            // 0 означает «полоса неизвестна» — не блокируем восстановление.
            && (sample.available_kbps == 0 || sample.available_kbps >= self.bitrate_kbps)
            && sample.fps >= f32::from(self.fps as u16) * 0.80
    }

    /// Применить очередной замер и вернуть актуальные параметры кодирования.
    pub fn apply(&mut self, sample: &QualitySample) -> QualityDecision {
        let now = sample.now_ms;
        let available_cap = if sample.available_kbps == 0 {
            u32::MAX
        } else {
            // Оставляем 20% запаса под управляющий трафик и всплески.
            (sample.available_kbps as f32 * 0.8) as u32
        }
        .max(300);

        let mut action = QualityAction::None;
        let severe = Self::is_severe(sample);
        let bad = severe || Self::is_bad(sample);
        if !bad && self.client_is_slow(sample) {
            // Клиент не успевает за потоком: снижаем FPS, оставляя битрейт
            // профиля нетронутым, чтобы картинка оставалась чёткой.
            self.good_streak = 0;
            self.bad_streak = self.bad_streak.saturating_add(1);
            if self.bad_streak >= DEGRADE_STREAK
                && now.saturating_sub(self.last_switch_ms) >= FPS_COOLDOWN_MS
                && self.fps > self.min_fps
            {
                let next_fps = match self.fps {
                    60 => 48,
                    48 => 30,
                    _ => self.min_fps,
                };
                if next_fps < self.fps {
                    self.fps = next_fps.max(self.min_fps);
                    self.client_fps_capped = true;
                    self.last_switch_ms = now;
                    self.bad_streak = 0;
                    action = QualityAction::LowerFps;
                }
            }
            // Доступная полоса (если реально измерена по потерям) всё равно
            // ограничивает битрейт.
            if sample.available_kbps > 0 && self.bitrate_kbps > available_cap {
                self.bitrate_kbps = available_cap.max(300);
                self.last_switch_ms = now;
                if action == QualityAction::None {
                    action = QualityAction::LowerBitrate;
                }
            }
            self.last_action = action;
            return self.current();
        }
        if bad {
            self.bad_streak = self.bad_streak.saturating_add(1);
            self.good_streak = 0;
        } else if self.is_good(sample) {
            self.good_streak = self.good_streak.saturating_add(1);
            self.bad_streak = 0;
        } else {
            // Нейтральная зона сбрасывает только встречные серии, не накапливая
            // повод для переключения.
            self.good_streak = 0;
            self.bad_streak = self.bad_streak.saturating_sub(1);
        }

        if bad && self.bad_streak >= DEGRADE_STREAK {
            let profile = profile_by_id(self.profile_id);
            let bitrate_floor = (profile.default_bitrate_kbps / 3).max(300);
            let since_switch = now.saturating_sub(self.last_switch_ms);

            let profile_cooldown_ok =
                since_switch >= PROFILE_COOLDOWN_MS || self.bitrate_kbps <= bitrate_floor;
            if severe && profile_cooldown_ok && self.profile_id > self.min_profile_id {
                // Сначала снижаем битрейт до пола профиля, затем при
                // продолжении тяжёлых потерь переходим на профиль ниже.
                if available_cap < self.bitrate_kbps || self.bitrate_kbps <= bitrate_floor {
                    self.profile_id = self.profile_id.saturating_sub(1);
                    self.manual_limit = None;
                    let next_profile = profile_by_id(self.profile_id);
                    self.bitrate_kbps = next_profile.default_bitrate_kbps.min(available_cap);
                    // При деградации нельзя случайно поднять FPS: например,
                    // 1080p30 → 720p60 должен остаться 30 FPS.
                    self.fps = self.fps.min(next_profile.fps);
                    self.last_switch_ms = now;
                    action = QualityAction::LowerProfile;
                } else {
                    let next_bitrate = ((self.bitrate_kbps as f32) * BITRATE_STEP_DOWN) as u32;
                    self.bitrate_kbps = next_bitrate.max(bitrate_floor).min(available_cap).max(300);
                    self.last_switch_ms = now;
                    action = QualityAction::LowerBitrate;
                }
            } else if severe && self.profile_id > self.min_profile_id {
                let next_bitrate = ((self.bitrate_kbps as f32) * BITRATE_STEP_DOWN) as u32;
                self.bitrate_kbps = next_bitrate.max(bitrate_floor).min(available_cap).max(300);
                self.last_switch_ms = now;
                action = QualityAction::LowerBitrate;
            } else if since_switch >= BITRATE_COOLDOWN_MS {
                let mut next = ((self.bitrate_kbps as f32) * BITRATE_STEP_DOWN) as u32;
                next = next.max(bitrate_floor).min(available_cap);
                if next < self.bitrate_kbps {
                    self.bitrate_kbps = next;
                    self.last_switch_ms = now;
                    action = QualityAction::LowerBitrate;
                }
            }

            if action == QualityAction::None
                && (severe || sample.fps < self.fps as f32 * 0.65)
                && since_switch >= FPS_COOLDOWN_MS
                && self.fps > self.min_fps
            {
                let next_fps = match self.fps {
                    60 => 48,
                    48 => 30,
                    _ => self.min_fps,
                };
                if next_fps < self.fps {
                    self.fps = next_fps.max(self.min_fps);
                    self.last_switch_ms = now;
                    action = QualityAction::LowerFps;
                }
            }

            if action != QualityAction::None {
                self.bad_streak = 0;
            }
        } else if self.bad_streak == 0 && self.good_streak >= RECOVER_BITRATE_STREAK {
            let since_switch = now.saturating_sub(self.last_switch_ms);
            let profile = profile_by_id(self.profile_id);
            if since_switch >= BITRATE_COOLDOWN_MS {
                let ceiling = self.effective_ceiling().min(available_cap);
                if self.bitrate_kbps < ceiling {
                    let mut next = ((self.bitrate_kbps as f32) * BITRATE_STEP_UP) as u32;
                    next = next.min(ceiling).max(self.bitrate_kbps + 1);
                    self.bitrate_kbps = next;
                    self.last_switch_ms = now;
                    self.good_streak = 0;
                    action = QualityAction::RaiseBitrate;
                } else if self.fps < profile.fps
                    && !self.client_fps_capped
                    && since_switch >= FPS_COOLDOWN_MS
                {
                    self.fps = profile.fps;
                    self.last_switch_ms = now;
                    self.good_streak = 0;
                    action = QualityAction::RaiseFps;
                } else if self.good_streak >= RECOVER_PROFILE_STREAK
                    && self.profile_id < self.max_profile_id
                    && since_switch >= PROFILE_COOLDOWN_MS
                {
                    self.profile_id += 1;
                    self.manual_limit = None;
                    let next_profile = profile_by_id(self.profile_id);
                    self.fps = next_profile.fps;
                    self.bitrate_kbps = next_profile.default_bitrate_kbps.min(available_cap);
                    self.last_switch_ms = now;
                    self.good_streak = 0;
                    action = QualityAction::RaiseProfile;
                }
            }
        } else if available_cap < self.bitrate_kbps && since_switch_ok(now, self.last_switch_ms) {
            // Доступная полоса ниже текущего битрейта — снижаем сразу, не
            // дожидаясь серии потерь: иначе перегрузка буфера гарантирована.
            self.bitrate_kbps = available_cap.max(300);
            self.last_switch_ms = now;
            action = QualityAction::LowerBitrate;
        }

        // Всегда держим битрейт ниже доступной полосы, если она известна.
        if sample.available_kbps > 0 && self.bitrate_kbps > available_cap {
            self.bitrate_kbps = available_cap.max(300);
            self.last_switch_ms = now;
            if action == QualityAction::None {
                action = QualityAction::LowerBitrate;
            }
        }

        self.last_action = action;
        self.current()
    }

    /// Явный выбор потолка профиля из UI (позволяет как поднять, так и снизить
    /// верхнюю границу адаптации в пределах доступных профилей).
    pub fn set_max_profile(&mut self, profile_id: u8) {
        let ceiling = profile_id.min(PROFILE_COUNT as u8 - 1);
        self.max_profile_id = ceiling.max(self.min_profile_id);
        self.profile_id = self.profile_id.clamp(self.min_profile_id, self.max_profile_id);
    }

    /// Применить ручной выбор профиля из UI (не блокируется cooldown).
    pub fn set_profile(&mut self, profile_id: u8, bitrate_kbps: Option<u32>, fps: Option<u32>, now_ms: u64) {
        // Ручной выбор из UI поднимает верхнюю границу адаптации до выбранного
        // профиля, чтобы клиент мог вернуться к нему после просадки сети.
        self.max_profile_id = self.max_profile_id.max(profile_id.min(PROFILE_COUNT as u8 - 1));
        self.profile_id = profile_id.clamp(self.min_profile_id, self.max_profile_id);
        let profile = profile_by_id(self.profile_id);
        self.manual_limit = bitrate_kbps.map(|value| value.max(300));
        // Явная смена профиля не должна урезаться устаревшим budget_limit:
        // Host сразу пересчитает бюджет и при необходимости понизит битрейт.
        // Иначе после 720p30 (1800) переключение на 1080p30 оставалось 1800.
        let manual_ceiling = self
            .manual_limit
            .unwrap_or(profile.max_bitrate_kbps)
            .clamp(300, profile.max_bitrate_kbps);
        self.bitrate_kbps = bitrate_kbps
            .unwrap_or(profile.default_bitrate_kbps)
            .clamp(300, profile.max_bitrate_kbps)
            .min(manual_ceiling);
        self.fps = fps.unwrap_or(profile.fps).clamp(self.min_fps, 60);
        self.client_fps_capped = false;
        self.bad_streak = 0;
        self.good_streak = 0;
        self.last_switch_ms = now_ms;
        self.last_action = QualityAction::None;
    }
}

fn since_switch_ok(now: u64, last: u64) -> bool {
    now.saturating_sub(last) >= BITRATE_COOLDOWN_MS
}

/// Распределить суммарную исходящую полосу Host между клиентами, сохранив
/// резерв на звук и управляющий трафик. Возвращает лимиты битрейта для
/// каждого клиента (не больше запрошенных ими значений).
pub fn allocate_host_budget(requested_kbps: &[u32], egress_kbps: u32) -> Vec<u32> {
    let count = requested_kbps.len() as u32;
    let reserve = AUDIO_BITRATE_KBPS + CONTROL_RESERVE_KBPS_PER_CLIENT * count;
    let usable = egress_kbps.saturating_sub(reserve).max(300 * count.max(1));
    let requested_sum: u32 = requested_kbps.iter().sum();
    if requested_sum == 0 {
        return vec![0; requested_kbps.len()];
    }
    if requested_sum <= usable {
        return requested_kbps.to_vec();
    }
    // Пропорциональное урезание с минимумом 300 kbps каждому клиенту.
    let minimum_each = 300u32;
    let flexible = usable.saturating_sub(minimum_each * count);
    let excess_sum = requested_sum.saturating_sub(minimum_each * count);
    requested_kbps
        .iter()
        .map(|&requested| {
            let share = requested.saturating_sub(minimum_each);
            let scaled = if excess_sum == 0 {
                0
            } else {
                ((u64::from(share) * u64::from(flexible)) / u64::from(excess_sum)) as u32
            };
            requested.min(minimum_each + scaled)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(now: u64) -> QualitySample {
        QualitySample {
            rtt_ms: 10.0,
            jitter_ms: 1.0,
            loss_percent: 0.0,
            available_kbps: 20_000,
            fps: 60.0,
            decode_ms: 2.0,
            render_ms: 2.0,
            queue_frames: 0,
            current_bitrate_kbps: 6_000,
            now_ms: now,
        }
    }

    #[test]
    fn degrades_bitrate_then_profile_with_hysteresis() {
        let mut controller = QualityController::new(3, 0, 3, 2560, 1440, Some(6_000), 0);
        let mut bad = sample(0);
        bad.now_ms = 100;
        bad.loss_percent = 15.0;
        bad.rtt_ms = 300.0;
        let mut decision = controller.current();
        for step in 0..60u64 {
            bad.now_ms = 100 + step * 500;
            bad.current_bitrate_kbps = controller.bitrate_kbps();
            decision = controller.apply(&bad);
            if decision.profile_id < 3 {
                break;
            }
        }
        assert!(decision.profile_id < 3, "profile must drop under heavy loss");
        let mut steady = sample(bad.now_ms + 10_000);
        steady.available_kbps = 20_000;
        steady.fps = decision.fps as f32;
        let before = controller.profile_id();
        for step in 0..10u64 {
            steady.now_ms = bad.now_ms + 10_000 + step * 500;
            controller.apply(&steady);
        }
        assert_eq!(controller.profile_id(), before, "a short good period does not raise the profile");
    }

    #[test]
    fn bad_short_blip_does_not_switch() {
        let mut controller = QualityController::new(3, 0, 3, 1920, 1080, Some(6_000), 0);
        let mut sample = sample(0);
        sample.loss_percent = 20.0;
        sample.now_ms = 100;
        let decision = controller.apply(&sample);
        assert_eq!(decision.profile_id, 3);
        assert_eq!(decision.action, QualityAction::None);
        assert_eq!(controller.bitrate_kbps(), 6_000);
    }

    #[test]
    fn available_bandwidth_caps_bitrate() {
        let mut controller = QualityController::new(3, 0, 3, 1920, 1080, Some(6_000), 0);
        let mut sample = sample(0);
        sample.available_kbps = 2_000;
        sample.now_ms = 100;
        let decision = controller.apply(&sample);
        assert!(decision.bitrate_kbps <= 1_600);
        assert!(decision.bitrate_kbps >= 300);
    }

    #[test]
    fn unknown_bandwidth_does_not_cap_bitrate() {
        let mut controller = QualityController::new(3, 0, 3, 1920, 1080, Some(6_000), 0);
        let mut steady = sample(0);
        steady.available_kbps = 0;
        for step in 0..10u64 {
            steady.now_ms = 100 + step * 500;
            controller.apply(&steady);
        }
        assert_eq!(controller.bitrate_kbps(), 6_000);
    }

    #[test]
    fn manual_profile_switch_ignores_stale_budget_limit() {
        let mut controller = QualityController::new(0, 0, 3, 1920, 1080, None, 0);
        controller.set_budget_limit(1_800);
        assert_eq!(controller.bitrate_kbps(), 1_800);
        controller.set_profile(2, None, None, 1_000);
        assert_eq!(controller.profile_id(), 2);
        assert_eq!(controller.bitrate_kbps(), 6_000);
    }

    #[test]
    fn queued_backlog_triggers_fps_lowering() {
        let mut controller = QualityController::new(1, 0, 1, 1280, 720, Some(4_000), 0);
        controller.set_profile(1, None, Some(48), 0);
        let mut backlog = sample(0);
        backlog.available_kbps = 0;
        backlog.fps = 45.0;
        backlog.queue_frames = 4;
        let mut lowered = false;
        for step in 0..20u64 {
            backlog.now_ms = 100 + step * 500;
            let decision = controller.apply(&backlog);
            if decision.action == QualityAction::LowerFps {
                lowered = true;
                break;
            }
        }
        assert!(lowered, "queue backlog must lower FPS before overflow");
        assert!(controller.fps() < 48);
    }

    #[test]
    fn client_overload_lowers_fps_not_bitrate() {
        let mut controller = QualityController::new(3, 0, 3, 1920, 1080, Some(6_000), 0);
        let mut slow = sample(0);
        slow.available_kbps = 0;
        slow.fps = 25.0;
        slow.queue_frames = 4;
        let mut saw_lower_fps = false;
        for step in 0..12u64 {
            slow.now_ms = 100 + step * 500;
            let decision = controller.apply(&slow);
            assert_eq!(decision.bitrate_kbps, 6_000, "overload must not crush bitrate");
            if decision.action == QualityAction::LowerFps {
                saw_lower_fps = true;
            }
        }
        assert!(saw_lower_fps, "overload must lower fps");
        assert_eq!(controller.bitrate_kbps(), 6_000);
        assert!(controller.fps() < 60);
        // После снижения FPS автоматически не поднимаем его обратно на том же
        // медленном клиенте (иначе рестарты каждые 10 секунд).
        let mut recovered = sample(slow.now_ms + 20_000);
        recovered.available_kbps = 0;
        recovered.fps = controller.fps() as f32;
        for step in 0..30u64 {
            recovered.now_ms = slow.now_ms + 20_000 + step * 500;
            controller.apply(&recovered);
        }
        assert!(controller.fps() < 60, "capped fps must not auto-raise");
        assert_eq!(controller.bitrate_kbps(), 6_000);
    }

    #[test]
    fn target_size_keeps_aspect_even() {
        let controller = QualityController::new(3, 0, 3, 1920, 1080, None, 0);
        assert_eq!(controller.target_size(), (1920, 1080));
        let controller = QualityController::new(0, 0, 3, 2560, 1080, None, 0);
        let (width, height) = controller.target_size();
        assert_eq!(height, 540);
        assert_eq!(width & 1, 0);
        assert!(width <= 1280);
    }

    #[test]
    fn host_budget_keeps_reserve() {
        let limits = allocate_host_budget(&[8_000, 8_000, 8_000, 8_000], 20_000);
        let sum: u32 = limits.iter().sum();
        assert!(sum <= 20_000 - AUDIO_BITRATE_KBPS - CONTROL_RESERVE_KBPS_PER_CLIENT * 4);
        assert!(limits.iter().all(|&value| value >= 300));
        let unchanged = allocate_host_budget(&[3_000, 3_000], 20_000);
        assert_eq!(unchanged, vec![3_000, 3_000]);
    }

    #[test]
    fn target_size_never_upscales_low_native_resolution() {
        for profile in 0..PROFILE_COUNT as u8 {
            let controller = QualityController::new(profile, 0, 3, 640, 480, None, 0);
            let (width, height) = controller.target_size();
            assert!(width <= 640 && height <= 480, "profile {profile}: {width}x{height}");
            assert_eq!((width, height), (640, 480));
        }
        let mut controller = QualityController::new(3, 0, 3, 1920, 1080, None, 0);
        assert_eq!(controller.target_size(), (1920, 1080));
        controller.set_native_size(800, 600);
        let (width, height) = controller.target_size();
        assert!(width <= 800 && height <= 600, "{width}x{height}");
        assert_eq!((width, height), (800, 600));
    }

    #[test]
    fn target_size_even_rounding_stays_within_native() {
        let controller = QualityController::new(3, 0, 3, 1295, 727, None, 0);
        let (width, height) = controller.target_size();
        assert!(width <= 1295 && height <= 727, "{width}x{height}");
        assert_eq!(width & 1, 0);
        assert_eq!(height & 1, 0);
    }

    #[test]
    fn parse_profiles() {
        assert_eq!(parse_profile_id("720p30"), Some(0));
        assert_eq!(parse_profile_id("720p60"), Some(1));
        assert_eq!(parse_profile_id("1080p30"), Some(2));
        assert_eq!(parse_profile_id("1080p60"), Some(3));
        // Алиасы старых профилей сохраняют совместимость signaling.
        assert_eq!(parse_profile_id("Low"), Some(1));
        assert_eq!(parse_profile_id("medium"), Some(3));
        assert_eq!(parse_profile_id("ultra"), Some(3));
        assert_eq!(parse_profile_id("?"), None);
        assert_eq!(profile_by_id(1).width, 1280);
        assert_eq!(profile_by_id(3).width, 1920);
        assert_eq!(profile_by_id(3).fps, 60);
        assert_eq!(profile_by_id(2).fps, 30);
        assert_eq!(PROFILES.iter().map(|profile| profile.fps).collect::<Vec<_>>(), vec![30, 60, 30, 60]);
        assert!(PROFILES.iter().all(|profile| profile.width <= 1920 && profile.height <= 1080));
        assert_eq!(DEFAULT_PROFILE_ID, 3);
    }
}
