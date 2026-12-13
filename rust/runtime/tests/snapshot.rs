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

fn hex_utf16(value: &str) -> String {
    let mut units: Vec<u16> = value.encode_utf16().collect();
    units.push(0);
    units
        .iter()
        .flat_map(|unit| unit.to_le_bytes())
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<String>>()
        .join(",")
}

fn write_registry(prefix: &std::path::Path) {
    let system = format!(
        "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\Machine\n\
\n\
#arch=win64\n\
\n\
[System\\\\CurrentControlSet] 1796490098\n\
#time=1dd84da4ac9c81c\n\
#link\n\
\"SymbolicLinkValue\"=hex(6):{}\n\
\n\
[System\\\\ControlSet001\\\\Control\\\\ProductOptions] 1796490098\n\
#time=1dd84da4ac9c81c\n\
\"ProductType\"=\"WinNT\"\n",
        hex_utf16("\\Registry\\Machine\\System\\ControlSet001")
    );
    let user = "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\User\\\\S-1-5-21-0-0-0-1000\n\
\n\
#arch=win64\n\
\n\
[Software\\\\Wine\\\\DllOverrides] 1796490098\n\
#time=1dd84da4ac9c81c\n\
\"dxvk\"=\"native,builtin\"\n";
    let userdef = "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\User\\\\.Default\n\
\n\
#arch=win64\n\
\n\
[Environment] 1796490098\n\
#time=1dd84da4ac9c81c\n\
\"TEMP\"=\"C:\\\\windows\\\\Temp\"\n";

    std::fs::write(prefix.join("system.reg"), system).unwrap();
    std::fs::write(prefix.join("user.reg"), user).unwrap();
    std::fs::write(prefix.join("userdef.reg"), userdef).unwrap();
}

/// Снапшот целиком на Rust: `collect` + `registry.export` вместо
/// `wine regedit /E`, затем изменение файла и реестра через нативный импорт.
#[test]
fn snapshot_native_registry_export_and_apply_through_js() {
    let root = temporary_directory("native");
    let prefix = root.join("prefix");
    let drive_c = prefix.join("drive_c");
    let snapshot = root.join("snapshot");

    write(&drive_c.join("windows/system32/old.dll"), "old");
    write(&drive_c.join("users/neiron/save.dat"), "save");
    write_registry(&prefix);

    let import = root.join("change.reg");
    std::fs::write(
        &import,
        "Windows Registry Editor Version 5.00\n\n\
[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]\n\
\"d3d12\"=\"native\"\n\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\NewSetting]\n\
\"Value\"=\"yes\"\n",
    )
    .unwrap();

    let source = format!(
        r#"
        (async () => {{
          const prefix = '{prefix}';
          const driveC = '{drive_c}';
          const beforeDir = '{snapshot}/before';
          const afterDir = '{snapshot}/after';
          const layerDir = '{snapshot}/layer';
          const folders = ['windows', 'users'];

          await core.fs.mkdir(beforeDir);
          await Promise.all([
            core.snapshot.collect({{
              driveC,
              folders,
              outFile: beforeDir + '/filelist',
            }}),
            core.registry.export({{
              prefixDir: prefix,
              file: beforeDir + '/regedit.reg',
            }}),
          ]);

          const applied = await core.registry.apply({{
            prefixDir: prefix,
            files: ['{import}'],
          }});
          if (!applied.applied) throw new Error('apply: ' + applied.problems.join(';'));

          await core.fs.saveFile(driveC + '/windows/system32/new.dll', 'new');
          await core.fs.saveFile(driveC + '/users/neiron/save.dat', 'save-2');

          await core.fs.mkdir(afterDir);
          await Promise.all([
            core.snapshot.collect({{
              driveC,
              folders,
              outFile: afterDir + '/filelist',
            }}),
            core.registry.export({{
              prefixDir: prefix,
              file: afterDir + '/regedit.reg',
            }}),
          ]);

          await core.fs.mkdir(layerDir);
          const report = await core.snapshot.buildLayer({{
            driveC,
            layerDir,
            beforeDir,
            afterDir,
            userFolder: 'users/neiron',
            userFolderReplace: 'users/default',
            replacements: [],
          }});

          if (report.files !== 2) throw new Error('files=' + report.files);
          if (report.registry !== true) throw new Error('registry=' + report.registry);
          if (report.overrides !== 1) throw new Error('overrides=' + report.overrides);

          const changes = await core.fs.readFile(layerDir + '/changes.reg');
          if (!changes.includes('[HKEY_USERS\\S-1-5-21-0-0-0-1000\\Software\\Wine\\DllOverrides]')) {{
            throw new Error('user section: ' + changes);
          }}
          if (!changes.includes('\"d3d12\"=\"native\"')) throw new Error('new value: ' + changes);
          if (!changes.includes('[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\NewSetting]')) {{
            throw new Error('symlink section: ' + changes);
          }}
          if (!changes.includes('\"Value\"=\"yes\"')) throw new Error('new machine value: ' + changes);
          if (changes.includes('\"dxvk\"=\"native,builtin\"')) throw new Error('unchanged value emitted: ' + changes);
          if (changes.includes('ProductOptions')) throw new Error('unchanged section emitted: ' + changes);

          const copied = await core.fs.readFile(layerDir + '/files/users/default/save.dat');
          if (copied !== 'save-2') throw new Error('user mapping: ' + copied);

          core.quit(0);
        }})().catch((error) => {{ console.error('[native snapshot test]', String(error)); core.quit(1); }});
        "#,
        prefix = prefix.to_string_lossy(),
        drive_c = drive_c.to_string_lossy(),
        snapshot = snapshot.to_string_lossy(),
        import = import.to_string_lossy(),
    );

    let code: i32 = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(&source),
        },
    )
    .expect("native snapshot runtime flow must not fail at host level");

    assert_eq!(code, 0);

    std::fs::remove_dir_all(&root).unwrap();
}
