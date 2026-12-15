//! Живой прогон автопоиска: реальные списки GitHub, проверка прокси через
//! TLS к SteamGridDB. Тест помечен `ignore`: он зависит от интернета и
//! бесплатных прокси, поэтому не входит в обычный прогон.
//!
//! Запуск вручную:
//! `cargo test -p protewine-core --test proxy_live -- --ignored --nocapture`

use protewine_core::proxy::{self, StartOptions};

fn temporary_directory(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "protewine-proxy-live-{name}-{}",
        std::process::id()
    ));
    if path.exists() {
        std::fs::remove_dir_all(&path).unwrap();
    }
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
#[ignore = "uses real network and free proxy lists"]
fn discovers_proxies_for_steamgriddb() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();
    let root = temporary_directory("scan");
    let dir = root.join("proxy");
    let target_url = "https://www.steamgriddb.com/api/v2/search/autocomplete/test";

    let started = proxy::start(StartOptions {
        dir: Some(dir.to_string_lossy().into_owned()),
        port: Some(0),
        ..StartOptions::default()
    })
    .expect("start proxy subsystem");
    assert!(started.running, "local SOCKS5 must be running");

    // Без проблемного домена сканер не должен запускаться. Если в окружении
    // уже есть рабочий ALL_PROXY, подсистема принимает его как upstream и
    // честно отвечает `ready` — это другой, тоже допустимый сценарий.
    let direct = proxy::ensure(target_url, 0);
    if started.external {
        assert_eq!(direct.state, "ready", "external upstream must be ready");
    } else {
        assert_eq!(direct.state, "direct", "unblocked domain must not scan");
    }

    // Искусственный транспортный сбой помечает домен и запускает поиск.
    assert!(proxy::report_url_failure(
        target_url,
        "connection reset by peer"
    ));
    let report = proxy::ensure(target_url, 300_000);
    println!("ensure report: {report:?}");
    assert!(
        report.working > 0,
        "expected at least one working proxy, got {report:?}"
    );

    assert_eq!(proxy::route_for_url(target_url).as_str(), "proxy");

    // Реальный HTTPS через локальный SOCKS5 -> выбранный upstream.
    let response = protewine_core::net::fetch(
        "https://www.steamgriddb.com/",
        &protewine_core::net::FetchOptions::default(),
    );
    println!("fetch through proxy: {response:?}");
    let response = response.expect("HTTPS through local SOCKS5 must succeed");
    assert!(response.status < 600, "status={}", response.status);
    assert!(response.body.contains("steamgriddb") || !response.body.is_empty());

    // Скачивание идёт тем же транспортом с прогрессом и докачкой.
    let image = root.join("favicon.png");
    protewine_core::net::download(
        "https://www.steamgriddb.com/static/favicon/16.png",
        &image.to_string_lossy(),
        None,
        false,
        &mut |_progress: protewine_core::Progress| {},
    )
    .expect("download through local SOCKS5 must succeed");
    assert!(
        std::fs::metadata(&image)
            .map(|meta| meta.len())
            .unwrap_or(0)
            > 0
    );

    // Сканер обязан дойти до порога и остановиться самостоятельно.
    let scan_deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        let status = proxy::status();
        if !status.discovery.starts_with("scanning") || std::time::Instant::now() >= scan_deadline {
            println!("final status: {status:?}");
            assert!(
                status.upstreams >= 10,
                "expected at least 10 working proxies, got {}",
                status.upstreams
            );
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    proxy::stop();
    assert!(!proxy::status().running);

    let _ = std::fs::remove_dir_all(root);
}

/// Диагностика одного HTTPS-прокси из живого списка: печатает ошибку проверки.
#[test]
#[ignore = "uses real network"]
fn probes_single_https_proxy() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();
    let pool = protewine_core::proxy::probe::ProbePool::new(1, std::time::Duration::from_secs(3));
    let target = protewine_core::proxy::Target::new("www.steamgriddb.com".to_string(), 443);
    let candidate = protewine_core::proxy::model::Candidate {
        endpoint: protewine_core::proxy::ProxyEndpoint::new("84.17.47.150".to_string(), 9002),
        protocol: protewine_core::proxy::ProxyProtocol::Https,
    };
    let results = pool.probe_batch(&target, vec![candidate]);
    println!("result: {results:#?}");
}

/// Пользовательский `ALL_PROXY` из окружения становится upstream'ом, если он
/// действительно достаёт целевой домен. Запуск:
/// `ALL_PROXY=https://<host>:<port> cargo test ... adopts_user_proxy -- --ignored`
#[test]
#[ignore = "requires ALL_PROXY in the environment"]
fn adopts_user_proxy_from_env() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();
    let Ok(value) = std::env::var("ALL_PROXY") else {
        println!("ALL_PROXY is not set, skipping");
        return;
    };
    assert!(!value.trim().is_empty());

    let root = temporary_directory("external");
    let started = proxy::start(StartOptions {
        dir: Some(root.join("proxy").to_string_lossy().into_owned()),
        port: Some(0),
        ..StartOptions::default()
    })
    .expect("start proxy subsystem");
    assert!(started.external, "user proxy must be adopted: {started:?}");

    let response = protewine_core::net::fetch(
        "https://www.steamgriddb.com/",
        &protewine_core::net::FetchOptions::default(),
    );
    println!("fetch through user proxy: {response:?}");
    let response = response.expect("HTTPS through user proxy must succeed");
    assert_eq!(response.status, 200);

    proxy::stop();
    let _ = std::fs::remove_dir_all(root);
}
