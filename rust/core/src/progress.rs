//! Прогресс длительных операций: копирование, распаковка, скачивание.

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub success: bool,
    /// 0..100.
    pub progress: f64,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub total_bytes_formatted: String,
    pub transferred_bytes_formatted: String,
    pub path: Option<String>,
    pub name: Option<String>,
    pub items_count: Option<u64>,
    pub items_complete: Option<u64>,
    /// `"copy"` | `"extract"` | `"packing"` | `"download"` | `"prefix"`.
    pub event: Option<String>,
}

impl Progress {
    pub fn new(event: &str) -> Self {
        Self {
            event: Some(event.to_string()),
            ..Default::default()
        }
    }

    /// Пересчитать проценты и форматированные размеры по байтам.
    pub fn with_bytes(mut self, total: u64, transferred: u64) -> Self {
        self.total_bytes = total;
        self.transferred_bytes = transferred;
        self.total_bytes_formatted = format_bytes(total);
        self.transferred_bytes_formatted = format_bytes(transferred);
        self.progress = if total == 0 {
            0.0
        } else {
            (transferred as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
        };
        self
    }
}

/// Человекочитаемый размер: 1.5 MB, 24 KB.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
