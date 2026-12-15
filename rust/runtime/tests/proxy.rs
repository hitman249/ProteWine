//! Сквозная проверка прокси-подсистемы через QuickJS: старт локального
//! SOCKS5, инъекция `ALL_PROXY` в spawn/exec и остановка.

use gpui_host::Engine;
use runtime::{RuntimeOptions, Script, run};

fn temporary_directory(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "protewine-runtime-proxy-{name}-{}",
        std::process::id()
    ));
    if path.exists() {
        std::fs::remove_dir_all(&path).unwrap();
    }
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn proxy_start_env_and_stop_through_js() {
    let root = temporary_directory("flow");
    let dir = root.join("proxy");

    let source = format!(
        r#"
        (async () => {{
          const dir = '{dir}';

          const started = await core.proxy.start({{dir, port: 0}});
          if (!started.running) throw new Error('not running');
          if (!started.address) throw new Error('no address');
          if (!started.address.startsWith('127.0.0.1:')) throw new Error('address=' + started.address);

          const env = await core.proxy.env();
          if (!env.local || !env.local.startsWith('socks5://127.0.0.1:')) throw new Error('env=' + JSON.stringify(env));
          if (!env.variables.ALL_PROXY || !env.variables.ALL_PROXY.startsWith('socks5h://')) throw new Error('ALL_PROXY=' + JSON.stringify(env.variables));

          // core.process.exec обязан получить ALL_PROXY от прокси-подсистемы.
          const child = await core.process.exec('printf %s "$ALL_PROXY"');
          if (!child.startsWith('socks5h://127.0.0.1:')) throw new Error('child=' + child);
          if (child !== env.variables.ALL_PROXY) throw new Error('child differs: ' + child + ' vs ' + env.variables.ALL_PROXY);

          // Неблокированный домен не запускает сканер.
          const ensure = await core.proxy.ensure('https://www.steamgriddb.com/api/v2', 0);
          if (ensure.state !== 'direct' && ensure.state !== 'ready') throw new Error('ensure=' + JSON.stringify(ensure));
          if (ensure.state === 'direct' && ensure.working !== 0) throw new Error('unexpected direct working=' + ensure.working);
          if (ensure.state === 'ready' && ensure.working < 1) throw new Error('unexpected ready working=' + ensure.working);

          const route = await core.proxy.route('https://www.steamgriddb.com/api/v2');
          if (route !== 'direct' && route !== 'proxy') throw new Error('route=' + route);

          const stopped = await core.proxy.stop();
          if (stopped.running) throw new Error('still running');

          const after = await core.proxy.status();
          if (after.running) throw new Error('status still running');

          core.quit(0);
        }})().catch((error) => {{ console.error('[proxy test]', String(error)); core.quit(1); }});
        "#,
        dir = dir.to_string_lossy(),
    );

    let code: i32 = run(
        Engine::new(),
        RuntimeOptions {
            script: Script::Source(&source),
        },
    )
    .expect("proxy runtime flow must not fail at host level");

    assert_eq!(code, 0);
    // Остановка пишет пул и политику доменов на диск.
    assert!(dir.join("proxies.json").is_file());
    assert!(dir.join("domains.json").is_file());
    std::fs::remove_dir_all(&root).unwrap();
}
