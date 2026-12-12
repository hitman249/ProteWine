//! Сквозная проверка `core.snapshot`: прелюдия, диспетчер runtime и
//! Rust-модуль снапшота работают вместе без Node API.
//!
//! Тест исполняет реальный QuickJS-рантайм без окна: `collect` создаёт
//! filelist, затем JS меняет файлы prefix, `collect` пишет второй список,
//! а `buildLayer` собирает слой. `core.quit(0)` завершает цикл после проверок.

use gpui_host::Engine;
use runtime::{RuntimeOptions, Script, run};

fn temporary_directory(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("protewine-runtime-snapshot-{name}-{}", std::process::id()));
    if path.exists() {
        std::fs::remove_dir_all(&path).unwrap();
    }
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn write(path: &std::path::Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// UTF-16LE без BOM — формат экспорта `regedit /E`; encoding_rs умеет
/// UTF-16 только декодировать.
fn utf16le(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect()
}

#[test]
fn snapshot_collect_and_build_layer_through_js() {
    let root = temporary_directory("flow");
    let drive_c = root.join("drive_c");
    let snapshot = root.join("snapshot");

    write(&drive_c.join("windows/system32/old.dll"), "old");
    write(&drive_c.join("users/neiron/save.dat"), "save");
    write(&drive_c.join("Games/game.exe"), "excluded");

    let before_registry = snapshot.join("before/regedit.reg");
    let after_registry = snapshot.join("after/regedit.reg");
    std::fs::create_dir_all(before_registry.parent().unwrap()).unwrap();
    std::fs::create_dir_all(after_registry.parent().unwrap()).unwrap();
    std::fs::write(
        &before_registry,
        utf16le("Windows Registry Editor Version 5.00\n\n[HKEY_CURRENT_USER\\Software\\Game]\n\"value\"=\"1\"\n"),
    )
    .unwrap();
    std::fs::write(
        &after_registry,
        utf16le(
            "Windows Registry Editor Version 5.00\n\n[HKEY_CURRENT_USER\\Software\\Game]\n\"value\"=\"1\"\n\"save\"=\"neiron\"\n",
        ),
    )
    .unwrap();

    let source = format!(
        r#"
        (async () => {{
          const driveC = '{drive_c}';
          const beforeDir = '{snapshot}/before';
          const afterDir = '{snapshot}/after';
          const layerDir = '{snapshot}/layer';

          await core.snapshot.collect({{
            driveC,
            folders: ['windows', 'users', 'Games'],
            exclude: 'Games',
            outFile: beforeDir + '/filelist',
          }});

          await core.fs.saveFile(driveC + '/windows/system32/new.dll', 'new');
          await core.fs.saveFile(driveC + '/users/neiron/save.dat', 'save-2');

          await core.snapshot.collect({{
            driveC,
            folders: ['windows', 'users', 'Games'],
            exclude: 'Games',
            outFile: afterDir + '/filelist',
          }});

          await core.fs.mkdir(layerDir);

          const report = await core.snapshot.buildLayer({{
            driveC,
            layerDir,
            beforeDir,
            afterDir,
            userFolder: 'users/neiron',
            userFolderReplace: 'users/default',
            // Пары (значение, маска) едут в Rust как JSON-массивы.
            replacements: [['neiron', '{{USER}}']],
          }});

          if (report.files !== 2) throw new Error('files=' + report.files);
          if (report.registry !== true) throw new Error('registry must be true');
          if (report.overrides !== 1) throw new Error('overrides=' + report.overrides);

          const registry = await core.fs.readFile(layerDir + '/changes.reg');
          if (!registry.includes('[HKEY_CURRENT_USER\\Software\\Game]')) throw new Error('registry section: ' + registry);
          if (!registry.includes('\"save\"=\"{{USER}}\"')) throw new Error('registry replace: ' + registry);
          if (registry.includes('\"value\"=\"1\"')) throw new Error('unchanged value emitted: ' + registry);

          const overrides = await core.fs.readFile(layerDir + '/override-dll.reg');
          if (!overrides.includes('"*new.dll"="native"')) throw new Error('override: ' + overrides);

          const copied = await core.fs.readFile(layerDir + '/files/users/default/save.dat');
          if (copied !== 'save-2') throw new Error('user mapping: ' + copied);

          const library = await core.fs.readFile(layerDir + '/files/windows/system32/new.dll');
          if (library !== 'new') throw new Error('copy: ' + library);

          core.quit(0);
        }})().catch((error) => {{ console.error('[snapshot test]', String(error)); core.quit(1); }});
        "#,
        drive_c = drive_c.to_string_lossy(),
        snapshot = snapshot.to_string_lossy(),
    );

    let code: i32 = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(&source),
        },
    )
    .expect("snapshot runtime flow must not fail at host level");

    assert_eq!(code, 0);

    std::fs::remove_dir_all(&root).unwrap();
}
