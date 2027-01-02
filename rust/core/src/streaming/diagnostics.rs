//! Диагностика стриминговой подсистемы: метрики задержки по этапам,
//! скользящие перцентили и отдельный журнал `data/logs/streaming.log`.
//!
//! Основное приложение не должно падать из-за ошибок кодировщика,
//! декодировщика или сетевого транспорта: все ошибки этапов попадают сюда и
//! в статус сессии, а поток-исполнитель аккуратно завершается.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::streaming::ffi::monotonic_us;

/// Замеры одного этапа в микросекундах.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StageMetrics {
    pub capture_us: u64,
    pub encode_us: u64,
    pub transport_us: u64,
    pub decode_us: u64,
    pub fsr_us: u64,
    pub render_us: u64,
    pub input_us: u64,
}

/// Метрики соединения и качества (для Quality Controller и панели статистики).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NetworkMetrics {
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_percent: f32,
    pub available_kbps: u32,
    pub frames_per_second: f32,
    pub bitrate_kbps: u32,
    pub queue_frames: u32,
}

/// Полный снимок диагностики сессии (расширенный режим добавляет метки этапов).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsSnapshot {
    pub stages: StageMetrics,
    pub p50: StageMetrics,
    pub p95: StageMetrics,
    pub network: NetworkMetrics,
    pub samples: u64,
    pub dropped_frames: u64,
    pub extended: Vec<StageTimestamp>,
}

/// Отдельная временная метка этапа для расширенного режима диагностики.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageTimestamp {
    pub stage: String,
    pub at_us: u64,
    pub duration_us: u64,
    pub frame_id: u64,
}

/// Скользящее окно значений с перцентилями.
#[derive(Debug, Clone)]
pub struct MetricWindow {
    values: Vec<u32>,
    capacity: usize,
    cursor: usize,
    filled: bool,
}

impl MetricWindow {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(16);
        Self {
            values: Vec::with_capacity(capacity),
            capacity,
            cursor: 0,
            filled: false,
        }
    }

    pub fn push(&mut self, value_us: u32) {
        if self.values.len() < self.capacity {
            self.values.push(value_us);
        } else {
            self.values[self.cursor] = value_us;
            self.cursor = (self.cursor + 1) % self.capacity;
            self.filled = true;
        }
    }

    fn percentile(&self, fraction: f32) -> u32 {
        if self.values.is_empty() {
            return 0;
        }
        // Копия нужна только на вызове снапшота, а не на каждом кадре.
        let mut sorted = self.values.clone();
        sorted.sort_unstable();
        let index = ((sorted.len() - 1) as f32 * fraction).round() as usize;
        sorted[index.min(sorted.len() - 1)]
    }

    pub fn p50(&self) -> u32 {
        self.percentile(0.50)
    }

    pub fn p95(&self) -> u32 {
        self.percentile(0.95)
    }

    pub fn last(&self) -> u32 {
        if self.values.is_empty() {
            return 0;
        }
        if self.filled {
            let index = (self.cursor + self.capacity - 1) % self.capacity;
            self.values.get(index).copied().unwrap_or(0)
        } else {
            self.values.last().copied().unwrap_or(0)
        }
    }

    pub fn is_full(&self) -> bool {
        self.filled
    }
}

/// Сборщик статистики для одной сессии (Host или Client).
pub struct DiagnosticsCollector {
    capture: MetricWindow,
    encode: MetricWindow,
    transport: MetricWindow,
    decode: MetricWindow,
    fsr: MetricWindow,
    render: MetricWindow,
    input: MetricWindow,
    network: NetworkMetrics,
    samples: u64,
    dropped_frames: u64,
    extended: bool,
    timestamps: Vec<StageTimestamp>,
    frame_id: u64,
}

impl DiagnosticsCollector {
    pub fn new(extended: bool) -> Self {
        Self {
            capture: MetricWindow::new(256),
            encode: MetricWindow::new(256),
            transport: MetricWindow::new(256),
            decode: MetricWindow::new(256),
            fsr: MetricWindow::new(256),
            render: MetricWindow::new(256),
            input: MetricWindow::new(256),
            network: NetworkMetrics::default(),
            samples: 0,
            dropped_frames: 0,
            extended,
            timestamps: Vec::new(),
            frame_id: 0,
        }
    }

    pub fn set_extended(&mut self, enabled: bool) {
        self.extended = enabled;
        if !enabled {
            self.timestamps.clear();
        }
    }

    pub fn mark_frame(&mut self) -> u64 {
        self.frame_id = self.frame_id.wrapping_add(1);
        self.frame_id
    }

    pub fn record(&mut self, stage: Stage, value_us: u64) {
        let value = value_us.min(u32::MAX as u64) as u32;
        match stage {
            Stage::Capture => self.capture.push(value),
            Stage::Encode => self.encode.push(value),
            Stage::Transport => self.transport.push(value),
            Stage::Decode => self.decode.push(value),
            Stage::Fsr => self.fsr.push(value),
            Stage::Render => self.render.push(value),
            Stage::Input => self.input.push(value),
        }
        self.samples = self.samples.wrapping_add(1);
        if self.extended {
            self.timestamps.push(StageTimestamp {
                stage: stage.label().to_string(),
                at_us: monotonic_us(),
                duration_us: value_us,
                frame_id: self.frame_id,
            });
            // Расширенный журнал ограничен последними 512 метками, чтобы
            // длинная сессия не росла в памяти без предела.
            if self.timestamps.len() > 512 {
                let excess = self.timestamps.len() - 512;
                self.timestamps.drain(0..excess);
            }
        }
    }

    pub fn record_drop(&mut self) {
        self.dropped_frames = self.dropped_frames.wrapping_add(1);
    }

    pub fn update_network(&mut self, network: NetworkMetrics) {
        self.network = network;
    }

    pub fn network_mut(&mut self) -> &mut NetworkMetrics {
        &mut self.network
    }

    pub fn snapshot(&self) -> DiagnosticsSnapshot {
        let make = |window: &MetricWindow| -> StageMetrics {
            StageMetrics {
                capture_us: window.last() as u64,
                ..StageMetrics::default()
            }
        };
        // Поля `StageMetrics` адресные: заполняем их явно по окнам.
        let stages = StageMetrics {
            capture_us: self.capture.last() as u64,
            encode_us: self.encode.last() as u64,
            transport_us: self.transport.last() as u64,
            decode_us: self.decode.last() as u64,
            fsr_us: self.fsr.last() as u64,
            render_us: self.render.last() as u64,
            input_us: self.input.last() as u64,
        };
        let p50 = StageMetrics {
            capture_us: self.capture.p50() as u64,
            encode_us: self.encode.p50() as u64,
            transport_us: self.transport.p50() as u64,
            decode_us: self.decode.p50() as u64,
            fsr_us: self.fsr.p50() as u64,
            render_us: self.render.p50() as u64,
            input_us: self.input.p50() as u64,
        };
        let p95 = StageMetrics {
            capture_us: self.capture.p95() as u64,
            encode_us: self.encode.p95() as u64,
            transport_us: self.transport.p95() as u64,
            decode_us: self.decode.p95() as u64,
            fsr_us: self.fsr.p95() as u64,
            render_us: self.render.p95() as u64,
            input_us: self.input.p95() as u64,
        };
        let _ = make;
        DiagnosticsSnapshot {
            stages,
            p50,
            p95,
            network: self.network.clone(),
            samples: self.samples,
            dropped_frames: self.dropped_frames,
            extended: self.timestamps.clone(),
        }
    }
}

/// Этап видеотракта.
#[derive(Debug, Clone, Copy)]
pub enum Stage {
    Capture,
    Encode,
    Transport,
    Decode,
    Fsr,
    Render,
    Input,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Capture => "capture",
            Stage::Encode => "encode",
            Stage::Transport => "transport",
            Stage::Decode => "decode",
            Stage::Fsr => "fsr",
            Stage::Render => "render",
            Stage::Input => "input",
        }
    }
}

/// Зависимая от времени метка для измерения задержки от захвата до отработки.
pub fn timestamp_us() -> u64 {
    monotonic_us()
}

/// Отдельный журнал стриминговой подсистемы: ошибки и этапы жизни сессий.
struct StreamLog {
    file: Option<File>,
    last_error: String,
}

static STREAM_LOG: OnceLock<Mutex<StreamLog>> = OnceLock::new();

fn stream_log_cell() -> &'static Mutex<StreamLog> {
    STREAM_LOG.get_or_init(|| {
        let mut file = None;
        if let Ok(path) = log_path() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            file = OpenOptions::new().create(true).append(true).open(path).ok();
        }
        Mutex::new(StreamLog {
            file,
            last_error: String::new(),
        })
    })
}

fn log_path() -> anyhow::Result<std::path::PathBuf> {
    let folders = crate::os::folders();
    let root = std::path::PathBuf::from(folders.root);
    Ok(root.join("data/logs/streaming.log"))
}

fn unix_now_text() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs();
    let millis = now.subsec_millis();
    format!("{}.{:03}", secs, millis)
}

/// Записать строку в журнал стриминга и в системный лог.
pub fn stream_log(component: &str, message: &str) {
    log::info!("[streaming/{component}] {message}");
    let cell = stream_log_cell();
    let mut guard = cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(file) = guard.file.as_mut() {
        let _ = writeln!(file, "[{}] [{}] {}", unix_now_text(), component, message);
        let _ = file.flush();
    }
}

/// Ошибка этапа: попадает в журнал и сохраняется для UI/статуса.
pub fn stream_error(component: &str, message: &str) {
    log::error!("[streaming/{component}] {message}");
    let cell = stream_log_cell();
    let mut guard = cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.last_error = format!("{component}: {message}");
    if let Some(file) = guard.file.as_mut() {
        let _ = writeln!(file, "[{}] [{}] [ERROR] {}", unix_now_text(), component, message);
        let _ = file.flush();
    }
}

/// Последняя сохранённая ошибка стриминговой подсистемы.
pub fn last_error() -> String {
    let cell = stream_log_cell();
    let guard = cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.last_error.clone()
}

/// Сохранить бинарный дамп рядом с журналом стриминга (например, первый
/// закодированный/принятый H.264-кадр для разбора проблем кодека).
pub fn dump_binary(file_name: &str, bytes: &[u8]) -> Result<std::path::PathBuf, String> {
    let path = log_path()
        .map_err(|error| format!("log path: {error}"))?
        .with_file_name(file_name);
    std::fs::write(&path, bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

/// Путь журнала для UI/диагностики.
pub fn log_file_path() -> String {
    log_path()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Установить путь журнала до первого обращения (например, из тестов).
pub fn reset_log_for_tests(path: &std::path::Path) {
    let cell = stream_log_cell();
    let mut guard = cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    guard.file = OpenOptions::new().create(true).append(true).open(path).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_sorted_windows() {
        let mut window = MetricWindow::new(128);
        for value in 1..=100u32 {
            window.push(value);
        }
        assert!(window.p50() >= 48 && window.p50() <= 52);
        assert!(window.p95() >= 94 && window.p95() <= 96);
        assert_eq!(window.last(), 100);
        // Кольцевое окно хранит только последние capacity значений.
        let mut rolling = MetricWindow::new(16);
        for value in 1..=100u32 {
            rolling.push(value);
        }
        assert!(rolling.p50() >= 90 && rolling.p50() <= 98);
        assert_eq!(rolling.last(), 100);
    }

    #[test]
    fn collector_snapshot_has_stages() {
        let mut collector = DiagnosticsCollector::new(true);
        collector.record(Stage::Capture, 1200);
        collector.record(Stage::Encode, 4500);
        let snapshot = collector.snapshot();
        assert_eq!(snapshot.stages.capture_us, 1200);
        assert_eq!(snapshot.stages.encode_us, 4500);
        assert_eq!(snapshot.extended.len(), 2);
    }
}
