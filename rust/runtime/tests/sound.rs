//! Сквозная проверка `core.sound`: синхронная постановка звука в фоновый
//! поток и разбор имён эффектов без блокировки JS.

use gpui_host::Engine;
use runtime::{RuntimeOptions, Script, run};

#[test]
fn sound_play_through_js() {
    let code: i32 = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(
                r#"
                (() => {
                  if (typeof core.sound.play !== 'function') throw new Error('missing core.sound.play');
                  if (core.sound.play('unknown', 50) !== false) throw new Error('unknown effect accepted');

                  // Нулевая громкость не открывает аудиоустройство: проверяем
                  // сам контракт постановки команды в поток звуковых эффектов.
                  if (core.sound.play('enter', 0) !== true) throw new Error('enter rejected');
                  if (core.sound.play('select', 0) !== true) throw new Error('select rejected');

                  core.quit(0);
                })().catch((error) => { console.error('[sound test]', String(error)); core.quit(1); });
                "#,
            ),
        },
    )
    .expect("sound runtime flow must not fail at host level");

    assert_eq!(code, 0);
}
