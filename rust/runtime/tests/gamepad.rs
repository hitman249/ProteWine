//! Сквозная проверка `core.gamepad` через QuickJS: загрузка RetroArch
//! `.cfg`, подключение evdev-менеджера, опрос и освобождение дескрипторов.

use gpui_host::Engine;
use runtime::{RuntimeOptions, Script, run};

fn temporary_directory(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "protewine-runtime-gamepad-{name}-{}",
        std::process::id()
    ));
    if path.exists() {
        std::fs::remove_dir_all(&path).unwrap();
    }
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn gamepad_profile_reload_and_connect_through_js() {
    let root = temporary_directory("flow");
    let profiles = root.join("repo");
    std::fs::create_dir_all(profiles.join("udev")).unwrap();
    std::fs::write(
        profiles.join("udev/Xbox One S Wireless Controller.cfg"),
        "input_driver = \"udev\"\n\
         input_device = \"Xbox One S Wireless Controller\"\n\
         input_vendor_id = \"1118\"\n\
         input_product_id = \"2835\"\n\
         input_b_btn = \"0\"\n\
         input_a_btn = \"1\"\n\
         input_up_btn = \"h0up\"\n\
         input_b_btn_label = \"A\"\n\
         input_a_btn_label = \"B\"\n",
    )
    .unwrap();

    let profiles_dir = profiles.to_string_lossy().into_owned();
    let source = format!(
        r#"
        const dir = '{profiles_dir}';
        const count = core.gamepad.reloadProfiles(dir);
        if (count !== 1) throw new Error('profiles=' + count);

        const report = core.gamepad.connect(dir);
        if (!Array.isArray(report.devices)) throw new Error('devices=' + JSON.stringify(report));

        const poll = core.gamepad.poll();
        if (!Array.isArray(poll.events) || !Array.isArray(poll.changes)) {{
          throw new Error('poll=' + JSON.stringify(poll));
        }}

        core.gamepad.setMapping(JSON.stringify({{
          version: 1,
          devices: [{{key: '045e:028e', actions: {{accept: {{type: 'button', code: 318}}}}}}]
        }}));
        const described = core.gamepad.describe();
        if (!Array.isArray(described.devices)) throw new Error('describe=' + JSON.stringify(described));

        core.gamepad.captureStart('leftStickX', '045e:028e');
        const capture = core.gamepad.poll();
        if (capture.capturing !== true) throw new Error('capturing=' + JSON.stringify(capture));
        core.gamepad.captureCancel();
        const canceled = core.gamepad.poll();
        if (canceled.capturing !== false) throw new Error('canceled=' + JSON.stringify(canceled));
        // Захват по ключу устройства без целевого действия тоже принимается.
        core.gamepad.captureStart(undefined, '045e:028e');
        core.gamepad.captureCancel();
        const keyed = core.gamepad.poll();
        if (keyed.capturing !== false) throw new Error('keyed=' + JSON.stringify(keyed));

        const released = core.gamepad.disconnect();
        if (!Array.isArray(released)) throw new Error('released=' + JSON.stringify(released));

        // Повторное отключение безопасно: дескрипторов уже нет.
        const empty = core.gamepad.disconnect();
        if (empty.length !== 0) throw new Error('empty=' + JSON.stringify(empty));
        const idle = core.gamepad.poll();
        if (idle.events.length !== 0 || idle.changes.length !== 0) {{
          throw new Error('idle=' + JSON.stringify(idle));
        }}

        core.quit(0);
        "#,
        profiles_dir = profiles_dir,
    );

    let code: i32 = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(&source),
        },
    )
    .expect("gamepad runtime flow must not fail at host level");

    assert_eq!(code, 0);
    let _ = std::fs::remove_dir_all(&root);
}
