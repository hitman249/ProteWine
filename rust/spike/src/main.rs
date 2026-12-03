//! Спайк: GPUI-окно на worker-потоке + QuickJS на главном потоке.
//! Замеряет время до первого кадра; внешние размеры меряются strip-ом бинаря.

use std::time::Instant;

use gpui_host::Engine;
use runtime::{RuntimeOptions, Script, run};

fn env_millis(name: &str) -> Option<std::time::Duration> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(std::time::Duration::from_millis)
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let started = Instant::now();
    let engine = Engine::new();
    // JS создаёт рендерер через core.gpui.create; первый id = 1.
    let renderer_id: u64 = 1;
    let quit_at = env_millis("SPIKE_QUIT_AT_MS");

    // Тестовый харнесс спайка: закрытие окна по таймеру.
    let harness = {
        let engine = engine.clone();
        std::thread::spawn(move || {
            if let Some(quit_at) = quit_at {
                std::thread::sleep(quit_at);
                match engine.close_window(renderer_id) {
                    Ok(()) => log::info!("[spike] window close requested"),
                    Err(error) => log::error!("[spike] window close failed: {error}"),
                }
            }
        })
    };

    let code = match run(
        engine.clone(),
        RuntimeOptions {
            script: Script::Source(include_str!("spike.js")),
        },
    ) {
        Ok(code) => code,
        Err(error) => {
            log::error!("[spike] runtime failed: {error}");
            1
        }
    };

    let first_frame = engine.init_micros(renderer_id).unwrap_or(0);
    log::info!(
        "[spike] code={code}, window ready at {:.0} ms, process uptime {:.0} ms",
        first_frame as f64 / 1000.0,
        started.elapsed().as_secs_f64() * 1000.0
    );

    let _ = harness.join();
    std::process::exit(code);
}
