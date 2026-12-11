//! Регрессия: `setFrameWakeCallback(null)` вызывается из JS при остановке
//! кадрового цикла (`start_frame_loop.stop`). Привязка принимала только
//! `Function`, поэтому нормальное закрытие окна падало с
//! `Error converting from js 'null' into type 'function'`.
//!
//! Тест исполняет реальный QuickJS-рантайм без окна: GPUI-метод не требует
//! рендерера, а `core.quit(0)` завершает цикл сразу после проверки.

use gpui_host::Engine;
use runtime::{RuntimeOptions, Script, run};

#[test]
fn frame_wake_callback_accepts_null_and_undefined() {
    let engine: std::sync::Arc<Engine> = Engine::new();
    let code: i32 = run(
        engine,
        RuntimeOptions {
            script: Script::Source(
                r#"
                if (core.gpui.setFrameWakeCallback(1, () => {}) !== true) throw new Error('function');
                if (core.gpui.setFrameWakeCallback(1, null) !== true) throw new Error('null');
                if (core.gpui.setFrameWakeCallback(1, undefined) !== true) throw new Error('undefined');
                if (core.gpui.setFrameWakeCallback(1) !== true) throw new Error('missing');
                core.quit(0);
                "#,
            ),
        },
    )
    .expect("runtime must accept null/undefined frame-wake callbacks");

    assert_eq!(code, 0);
}
