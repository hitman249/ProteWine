//! Сквозная проверка `core.registry.apply`: прелюдия, диспетчер runtime и
//! Rust-модуль применяют `.reg` прямо к файлам prefix без Wine.
//!
//! Тест исполняет реальный QuickJS-рантайм без окна: импорт пишет
//! `system.reg`/`user.reg`, симлинк `CurrentControlSet` разрешается в
//! `ControlSet001`, удаление значения и `dryRun` проверяются по отчёту.

use gpui_host::Engine;
use runtime::{run, RuntimeOptions, Script};

fn temporary_directory(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "protewine-runtime-registry-{name}-{}",
        std::process::id()
    ));
    if path.exists() {
        std::fs::remove_dir_all(&path).unwrap();
    }
    std::fs::create_dir_all(&path).unwrap();
    path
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

fn write_prefix(prefix: &std::path::Path) {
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

#[test]
fn registry_apply_through_js() {
    let root = temporary_directory("flow");
    let prefix = root.join("prefix");
    std::fs::create_dir_all(&prefix).unwrap();
    write_prefix(&prefix);

    let import = root.join("registry.reg");
    std::fs::write(
        &import,
        "Windows Registry Editor Version 5.00\n\
\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\Windows]\n\
\"CSDVersion\"=\"Service Pack 1\"\n\
\n\
[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]\n\
\"d3d12\"=\"native\"\n\
\"dxvk\"=-\n",
    )
    .unwrap();

    let source = format!(
        r#"
        (async () => {{
          const prefix = '{prefix}';
          const file = '{import}';

          const report = await core.registry.apply({{prefixDir: prefix, files: [file]}});
          if (!report.applied) throw new Error('not applied');
          if (report.wineserverPid) throw new Error('wineserver=' + report.wineserverPid);
          if (report.createdKeys !== 1) throw new Error('createdKeys=' + report.createdKeys);
          if (report.setValues !== 2) throw new Error('setValues=' + report.setValues);
          if (report.deletedValues !== 1) throw new Error('deletedValues=' + report.deletedValues);
          if (report.writes.length !== 2) throw new Error('writes=' + JSON.stringify(report.writes));
          if (report.files.length !== 1) throw new Error('files=' + report.files.length);
          if (report.files[0].format !== 'Windows Registry Editor Version 5.00') throw new Error('format=' + report.files[0].format);
          if (report.problems.length !== 0) throw new Error('problems=' + report.problems.join(';'));

          const system = await core.fs.readFile(prefix + '/system.reg');
          if (!system.includes('[System\\\\ControlSet001\\\\Control\\\\Windows]')) throw new Error('symlink: ' + system.slice(-400));

          const user = await core.fs.readFile(prefix + '/user.reg');
          if (!user.includes('"d3d12"="native"')) throw new Error('d3d12: ' + user);
          if (user.includes('"dxvk"')) throw new Error('dxvk not deleted: ' + user);

          const dry = await core.registry.apply({{prefixDir: prefix, files: [file], dryRun: true}});
          if (!dry.applied) throw new Error('dry run not applied');
          if (dry.writes.length !== 0) throw new Error('dry run writes: ' + JSON.stringify(dry.writes));
          if (dry.createdKeys !== 0) throw new Error('dry createdKeys=' + dry.createdKeys);

          core.quit(0);
        }})().catch((error) => {{ console.error('[registry test]', String(error)); core.quit(1); }});
        "#,
        prefix = prefix.to_string_lossy(),
        import = import.to_string_lossy(),
    );

    let code: i32 = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(&source),
        },
    )
    .expect("registry runtime flow must not fail at host level");

    assert_eq!(code, 0);

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn registry_export_through_js() {
    let root = temporary_directory("export");
    let prefix = root.join("prefix");
    std::fs::create_dir_all(&prefix).unwrap();
    write_prefix(&prefix);

    let source = format!(
        r#"
        (async () => {{
          const prefix = '{prefix}';

          const all = await core.registry.export({{prefixDir: prefix, file: prefix + '/regedit.reg'}});
          if (!all.exported) throw new Error('not exported: ' + all.problems.join(';'));
          if (all.format !== 'Windows Registry Editor Version 5.00') throw new Error('format=' + all.format);
          if (all.encoding !== 'utf-16le') throw new Error('encoding=' + all.encoding);
          if (all.roots.join(',') !== 'HKEY_LOCAL_MACHINE,HKEY_USERS') throw new Error('roots=' + all.roots);
          if (all.keys !== 15) throw new Error('keys=' + all.keys);
          if (all.values !== 4) throw new Error('values=' + all.values);
          if (all.problems.length !== 0) throw new Error('problems=' + all.problems.join(';'));

          const text = await core.fs.readFile(prefix + '/regedit.reg');
          if (!text.startsWith('Windows Registry Editor Version 5.00')) throw new Error('header: ' + text.slice(0, 40));
          if (!text.includes('[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\ProductOptions]')) {{
            throw new Error('symlink export: ' + text);
          }}
          if (!text.includes('[HKEY_USERS\\S-1-5-21-0-0-0-1000\\Software\\Wine\\DllOverrides]\r\n"dxvk"="native,builtin"')) {{
            throw new Error('user export: ' + text);
          }}
          if (!text.includes('[HKEY_USERS\\.Default\\Environment]\r\n"TEMP"="C:\\\\windows\\\\Temp"')) {{
            throw new Error('userdef export: ' + text);
          }}

          const one = await core.registry.export({{
            prefixDir: prefix,
            file: prefix + '/one.reg',
            key: 'HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides',
            format: 'REGEDIT4',
          }});
          if (!one.exported) throw new Error('selected not exported');
          if (one.encoding !== 'ansi') throw new Error('selected encoding=' + one.encoding);
          const oneText = await core.fs.readFile(prefix + '/one.reg');
          if (!oneText.startsWith('REGEDIT4\r\n')) throw new Error('regedit4 header: ' + oneText);
          if (!oneText.includes('[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]\r\n"dxvk"="native,builtin"')) {{
            throw new Error('selected header: ' + oneText);
          }}

          core.quit(0);
        }})().catch((error) => {{ console.error('[registry export test]', String(error)); core.quit(1); }});
        "#,
        prefix = prefix.to_string_lossy(),
    );

    let code: i32 = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(&source),
        },
    )
    .expect("registry export runtime flow must not fail at host level");

    assert_eq!(code, 0);

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn registry_query_through_js() {
    let root = temporary_directory("query");
    let prefix = root.join("prefix");
    std::fs::create_dir_all(&prefix).unwrap();
    write_prefix(&prefix);

    let source = format!(
        r#"
        (async () => {{
          const prefix = '{prefix}';

          const roots = await core.registry.query({{prefixDir: prefix}});
          if (!roots.found) throw new Error('roots not found: ' + roots.problems.join(';'));
          const expected = 'HKEY_LOCAL_MACHINE,HKEY_CURRENT_USER,HKEY_CLASSES_ROOT,HKEY_CURRENT_CONFIG,HKEY_USERS';
          if (roots.roots.join(',') !== expected) throw new Error('roots=' + roots.roots);
          if (roots.wineserverPid !== null) throw new Error('wineserver=' + roots.wineserverPid);

          const user = await core.registry.query({{
            prefixDir: prefix,
            key: 'HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides',
          }});
          if (!user.found) throw new Error('user not found: ' + user.problems.join(';'));
          if (user.values.length !== 1) throw new Error('values=' + JSON.stringify(user.values));
          if (user.values[0].name !== 'dxvk') throw new Error('name=' + user.values[0].name);
          if (user.values[0].typeName !== 'REG_SZ') throw new Error('type=' + user.values[0].typeName);
          if (user.values[0].display !== 'native,builtin') throw new Error('display=' + user.values[0].display);
          if (user.values[0].editValue !== 'native,builtin') throw new Error('editValue=' + user.values[0].editValue);
          if (user.values[0].editable !== true) throw new Error('editable=' + user.values[0].editable);

          const users = await core.registry.query({{prefixDir: prefix, key: 'HKEY_USERS'}});
          if (!users.found) throw new Error('users not found');
          if (!users.subkeys.includes('.Default')) throw new Error('users subkeys=' + users.subkeys);
          if (!users.subkeys.includes('S-1-5-21-0-0-0-1000')) throw new Error('users subkeys=' + users.subkeys);

          const link = await core.registry.query({{
            prefixDir: prefix,
            key: 'HKEY_LOCAL_MACHINE\\System\\CurrentControlSet',
          }});
          if (!link.found || !link.symlink) throw new Error('link=' + JSON.stringify(link));

          const system = await core.registry.query({{
            prefixDir: prefix,
            key: 'HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\ProductOptions',
          }});
          if (!system.found || system.symlink) throw new Error('symlink query failed: ' + system.problems.join(';'));
          if (system.values[0].name !== 'ProductType') throw new Error('symlink value=' + JSON.stringify(system.values));

          const missing = await core.registry.query({{prefixDir: prefix, key: 'HKEY_LOCAL_MACHINE\\NoSuchKey'}});
          if (missing.found) throw new Error('missing key reported found');
          if (!missing.problems.some((problem) => problem.includes('cannot open key'))) {{
            throw new Error('missing problems=' + missing.problems);
          }}

          core.quit(0);
        }})().catch((error) => {{ console.error('[registry query test]', String(error)); core.quit(1); }});
        "#,
        prefix = prefix.to_string_lossy(),
    );

    let code: i32 = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(&source),
        },
    )
    .expect("registry query runtime flow must not fail at host level");

    assert_eq!(code, 0);

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn registry_editor_operations_through_js() {
    let root = temporary_directory("editor");
    let prefix = root.join("prefix");
    std::fs::create_dir_all(&prefix).unwrap();
    write_prefix(&prefix);

    let create = root.join("create.reg");
    std::fs::write(
        &create,
        "Windows Registry Editor Version 5.00\n\
\n\
[HKEY_CURRENT_USER\\Software\\Editor]\n\
@=\"root\"\n\
\"Text\"=\"first\"\n\
\"Cyrillic\"=\"Привет\"\n\
\"Dword\"=dword:0000002a\n\
\n\
[HKEY_CURRENT_USER\\Software\\Editor\\Child]\n\
\"Value\"=\"x\"\n\
\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\Editor]\n\
\"CSDVersion\"=\"Service Pack 1\"\n",
    )
    .unwrap();

    let change = root.join("change.reg");
    std::fs::write(
        &change,
        "Windows Registry Editor Version 5.00\n\
\n\
[HKEY_CURRENT_USER\\Software\\Editor]\n\
@=-\n\
\"Text\"=\"changed\"\n\
\n\
[-HKEY_CURRENT_USER\\Software\\Editor\\Child]\n\
\n\
[HKEY_CURRENT_USER\\Software\\Editor\\New]\n\
\"Added\"=\"1\"\n",
    )
    .unwrap();

    let source = format!(
        r#"
        (async () => {{
          const prefix = '{prefix}';

          const created = await core.registry.apply({{prefixDir: prefix, files: ['{create}']}});
          if (!created.applied || created.problems.length) throw new Error('create: ' + created.problems.join(';'));

          const initial = await core.registry.query({{
            prefixDir: prefix,
            key: 'HKEY_CURRENT_USER\\Software\\Editor',
          }});
          if (!initial.found) throw new Error('initial not found');
          if (initial.subkeys.join(',') !== 'Child') throw new Error('subkeys=' + initial.subkeys);
          if (initial.values.length !== 4) throw new Error('values=' + JSON.stringify(initial.values));
          const default_value = initial.values.find((value) => value.name === '');
          if (!default_value || default_value.display !== 'root') throw new Error('default=' + JSON.stringify(initial.values));
          const cyrillic = initial.values.find((value) => value.name === 'Cyrillic');
          if (!cyrillic || cyrillic.display !== 'Привет' || cyrillic.editValue !== 'Привет') {{
            throw new Error('cyrillic=' + JSON.stringify(cyrillic));
          }}
          const dword = initial.values.find((value) => value.name === 'Dword');
          if (!dword || dword.display !== '42 (0x0000002a)' || dword.editValue !== '42') {{
            throw new Error('dword=' + JSON.stringify(dword));
          }}

          const machine = await core.registry.query({{
            prefixDir: prefix,
            key: 'HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\Editor',
          }});
          if (!machine.found || machine.values[0].display !== 'Service Pack 1') {{
            throw new Error('machine=' + JSON.stringify(machine));
          }}

          const changed = await core.registry.apply({{prefixDir: prefix, files: ['{change}']}});
          if (!changed.applied || changed.problems.length) throw new Error('change: ' + changed.problems.join(';'));
          if (changed.deletedKeys !== 1) throw new Error('deletedKeys=' + changed.deletedKeys);
          if (changed.deletedValues !== 1) throw new Error('deletedValues=' + changed.deletedValues);
          if (changed.createdKeys !== 1) throw new Error('createdKeys=' + changed.createdKeys);

          const after = await core.registry.query({{
            prefixDir: prefix,
            key: 'HKEY_CURRENT_USER\\Software\\Editor',
          }});
          if (!after.found) throw new Error('after not found');
          if (after.subkeys.join(',') !== 'New') throw new Error('after subkeys=' + after.subkeys);
          if (after.values.some((value) => value.name === '')) throw new Error('default not deleted');
          const text = after.values.find((value) => value.name === 'Text');
          if (!text || text.display !== 'changed') throw new Error('text=' + JSON.stringify(after.values));

          const child = await core.registry.query({{
            prefixDir: prefix,
            key: 'HKEY_CURRENT_USER\\Software\\Editor\\New',
          }});
          if (!child.found || child.values[0].display !== '1') throw new Error('new key=' + JSON.stringify(child));

          core.quit(0);
        }})().catch((error) => {{ console.error('[registry editor test]', String(error)); core.quit(1); }});
        "#,
        prefix = prefix.to_string_lossy(),
        create = create.to_string_lossy(),
        change = change.to_string_lossy(),
    );

    let code: i32 = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(&source),
        },
    )
    .expect("registry editor runtime flow must not fail at host level");

    assert_eq!(code, 0);

    std::fs::remove_dir_all(&root).unwrap();
}
