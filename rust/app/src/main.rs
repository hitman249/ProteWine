//! ProteWine: один Linux-бинарь.
//!
//! Внутри: JS-приложение (Svelte → esbuild → ui.js), QuickJS, GPUI-хост,
//! Rust-core, шрифты и иконка. Снаружи только wine/proton, prefix, игры.

use std::time::Instant;

use gpui_host::Engine;
use runtime::{RuntimeOptions, Script, run};

/// Версия приложения из `package.json`; зашивается `build.rs`. Версия крейта
/// в `Cargo.toml` — только метаданные сборки и источником не является.
const APP_VERSION: &str = env!("PROTEWINE_VERSION");

/// Логгер приложения: env_logger + проброс ошибок UI-хоста в журнал стриминга.
struct UiLogBridge {
    inner: env_logger::Logger,
}

impl log::Log for UiLogBridge {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &log::Record<'_>) {
        if record.level() <= log::Level::Warn && runtime::is_ui_log_target(record.target()) {
            runtime::report_ui_log(record.level(), record.target(), &record.args().to_string());
        }
        self.inner.log(record);
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

fn init_logging() {
    let inner = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .build();
    if log::set_boxed_logger(Box::new(UiLogBridge { inner })).is_ok() {
        // Уровень фильтрует env_logger по RUST_LOG; глобальный максимум не режем.
        log::set_max_level(log::LevelFilter::Trace);
    }
}

fn main() {
    if std::env::args()
        .skip(1)
        .any(|arg: String| arg == "--version" || arg == "-V")
    {
        println!("ProteWine {APP_VERSION}");
        return;
    }

    init_logging();

    let started = Instant::now();
    let engine = Engine::new();
    // Первый рендерер создаёт JS через core.gpui.create; его id всегда 1.
    let renderer_id: u64 = 1;

    let code = match run(
        engine.clone(),
        RuntimeOptions {
            script: Script::Bytecode(include_bytes!("../../../dist/ui.qjs")),
        },
    ) {
        Ok(code) => code,
        Err(error) => {
            log::error!("[protewine] runtime failed: {error}");
            1
        }
    };

    let first_frame = engine.init_micros(renderer_id).unwrap_or(0);
    log::info!(
        "[protewine] version {APP_VERSION}, code={code}, window ready at {:.0} ms, uptime {:.0} ms",
        first_frame as f64 / 1000.0,
        started.elapsed().as_secs_f64() * 1000.0
    );

    std::process::exit(code);
}
