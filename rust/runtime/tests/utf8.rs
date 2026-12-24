//! Сквозная проверка UTF-8 в рантайме: разбор `.lnk` встроенным парсером
//! (включая surrogate pairs в UTF-16LE), строгая проверка UTF-8 и кодирование
//! UTF-16.

use gpui_host::Engine;
use runtime::{RuntimeOptions, Script, run};

fn wrap_lnk(flags: u32, body: &[u8]) -> Vec<u8> {
    let clsid = [
        0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x46,
    ];
    let mut data = Vec::new();
    data.extend_from_slice(&0x4Cu32.to_le_bytes());
    data.extend_from_slice(&clsid);
    data.extend_from_slice(&flags.to_le_bytes());
    data.extend_from_slice(&0x20u32.to_le_bytes());
    data.extend_from_slice(&[0u8; 24]);
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&1u32.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(body);
    data
}

fn write_shortcut(path: &std::path::Path, local: &str, arguments: &str) {
    let mut body = Vec::new();

    let label = b"C:\\\0";
    let mut volume = Vec::new();
    volume.extend_from_slice(&((16 + label.len()) as u32).to_le_bytes());
    volume.extend_from_slice(&3u32.to_le_bytes());
    volume.extend_from_slice(&0x12345678u32.to_le_bytes());
    volume.extend_from_slice(&0x10u32.to_le_bytes());
    volume.extend_from_slice(label);

    let ansi = b"C:\\Games\\????\\game.exe\0".to_vec();
    let mut local_w = Vec::new();
    for unit in local.encode_utf16() {
        local_w.extend_from_slice(&unit.to_le_bytes());
    }
    local_w.extend_from_slice(&[0, 0]);
    let suffix_ansi = [0u8];
    let suffix_w = [0u8, 0];

    let header = 0x24u32;
    let vol_off = header;
    let local_off = vol_off + volume.len() as u32;
    let suffix_off = local_off + ansi.len() as u32;
    let local_w_off = suffix_off + suffix_ansi.len() as u32;
    let suffix_w_off = local_w_off + local_w.len() as u32;
    let total = suffix_w_off + suffix_w.len() as u32;

    for value in [
        total,
        header,
        1u32,
        vol_off,
        local_off,
        0,
        suffix_off,
        local_w_off,
        suffix_w_off,
    ] {
        body.extend_from_slice(&value.to_le_bytes());
    }
    body.extend_from_slice(&volume);
    body.extend_from_slice(&ansi);
    body.extend_from_slice(&suffix_ansi);
    body.extend_from_slice(&local_w);
    body.extend_from_slice(&suffix_w);

    let units: Vec<u16> = arguments.encode_utf16().collect();
    body.extend_from_slice(&(units.len() as u16).to_le_bytes());
    for unit in units {
        body.extend_from_slice(&unit.to_le_bytes());
    }

    let data = wrap_lnk(0x02 | 0x20 | 0x80, &body);
    std::fs::write(path, data).unwrap();
}

#[test]
fn link_and_text_utf8_through_js() {
    let root = std::env::temp_dir().join(format!("protewine-runtime-utf8-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let shortcut = root.join("🎮 Игры 🕹️.lnk");
    write_shortcut(&shortcut, "C:\\Games\\游戏 🎮 Игры 🕹️\\Готика.exe", "  --ru");
    let shortcut_json = serde_json::to_string(&shortcut.to_string_lossy().to_string()).unwrap();

    let source = format!(
        r#"
        (async () => {{
          const shortcut = {shortcut_json};
          const info = await core.link.parse(shortcut);
          if (info.path !== 'C:\\Games\\游戏 🎮 Игры 🕹️\\Готика.exe') throw new Error('path=' + info.path);
          if (info.arguments !== '  --ru') throw new Error('args=' + info.arguments);
          if (info.ansi) throw new Error('unicode marked ansi');

          const encoder = new TextEncoder();
          const decoder = new TextDecoder();
          if (decoder.decode(encoder.encode('Привет 🎮')) !== 'Привет 🎮') throw new Error('text codec roundtrip');
          if (decoder.decode(new Uint8Array([0xd0])) !== '\ufffd') throw new Error('text decoder invalid utf8');
          const lone = encoder.encode('\ud83c');
          if (lone.length !== 3 || lone[0] !== 0xef || lone[1] !== 0xbf || lone[2] !== 0xbd) throw new Error('lone surrogate: ' + Array.from(lone));
          const bytes = encoder.encode('и');
          if (!(await core.text.isUtf8(bytes))) throw new Error('utf8 not detected');
          if (await core.text.isUtf8(new Uint8Array([0xd0, 0x41]))) throw new Error('bad utf8 detected');

          const utf16 = await core.text.encode('Привет 🎮', 'utf-16');
          if (utf16[0] !== 0xff || utf16[1] !== 0xfe) throw new Error('no utf16 bom');
          if ((await core.text.decode(utf16, 'utf-16')) !== 'Привет 🎮') throw new Error('utf16 roundtrip');

          core.quit(0);
        }})();
        "#,
        shortcut_json = shortcut_json,
    );

    let code = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(&source),
        },
    )
    .expect("runtime must not fail");
    assert_eq!(code, 0);
    let _ = std::fs::remove_dir_all(&root);
}
