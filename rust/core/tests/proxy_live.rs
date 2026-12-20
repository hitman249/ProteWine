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

/// Первый запуск находит рабочие прокси и сохраняет пул в `dir`. `false` —
/// в окружении задан пользовательский `ALL_PROXY`, сценарий не применим.
fn discover_pool_for_www(root: &std::path::Path, dir: &std::path::Path) -> bool {
    let www_url = "https://www.steamgriddb.com/api/v2/search/autocomplete/test";
    let started = proxy::start(StartOptions {
        dir: Some(dir.to_string_lossy().into_owned()),
        port: Some(0),
        ..StartOptions::default()
    })
    .expect("start proxy subsystem");
    assert!(started.running);
    if started.external {
        proxy::stop();
        let _ = std::fs::remove_dir_all(root);
        return false;
    }

    assert!(proxy::report_url_failure(
        www_url,
        "connection reset by peer"
    ));
    let first = proxy::ensure(www_url, 300_000);
    assert!(first.working >= 10, "first discovery: {first:?}");
    proxy::stop();
    true
}

/// Все кеши списков помечены failed с нулём строк — состояние целевого ПК.
fn poison_source_caches(dir: &std::path::Path) {
    let lists = dir.join("lists");
    let _ = std::fs::remove_dir_all(&lists);
    std::fs::create_dir_all(&lists).expect("lists dir");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for (index, source) in protewine_core::proxy::sources::SOURCES.iter().enumerate() {
        let meta = format!(
            r#"{{"fetchedAt":{now},"ok":false,"lines":0,"url":"{}"}}"#,
            source.url
        );
        std::fs::write(lists.join(format!("source-{index}.json")), meta).expect("meta");
        std::fs::write(lists.join(format!("source-{index}.txt")), "").expect("lines");
    }
}

/// Кеш пула прошлой сессии перепроверяется для нового домена без чтения
/// списков GitHub. Сценарий целевого ПК: списки источников помечены failed с
/// пустым кешем, поэтому старый сканер завершался за 0.0 s с нулём рабочих
/// прокси, хотя в `proxies.json` лежали 48 upstream'ов.
#[test]
#[ignore = "uses real network and free proxy lists"]
fn reuses_cached_pool_for_new_domain() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();
    let root = temporary_directory("cache-seed");
    let dir = root.join("proxy");
    if !discover_pool_for_www(&root, &dir) {
        return;
    }

    // Второй запуск читает тот же пул, но домен картинок для него новый.
    let restarted = proxy::start(StartOptions {
        dir: Some(dir.to_string_lossy().into_owned()),
        port: Some(0),
        ..StartOptions::default()
    })
    .expect("restart proxy subsystem");
    assert!(!restarted.external, "pool must be restored from cache");
    assert!(restarted.upstreams >= 10, "cached upstreams: {restarted:?}");
    poison_source_caches(&dir);

    let cdn_url = "https://cdn2.steamgriddb.com/thumb/cache-seed-test.jpg";
    assert!(proxy::report_url_failure(
        cdn_url,
        "connection reset by peer"
    ));
    let report = proxy::ensure(cdn_url, 120_000);
    println!("cached-pool ensure: {report:?}");
    assert!(
        report.working >= 10,
        "cached pool must cover the new domain: {report:?}"
    );

    let status = proxy::status();
    println!("cached-pool status: {status:?}");
    // Сканер остановился на перепроверке кеша: одна пачка 48 кандидатов,
    // без чтения списков GitHub.
    assert_eq!(status.batches, 1, "sources must not be fetched again");
    assert_eq!(status.probes, status.upstreams as u64);

    proxy::stop();
    let _ = std::fs::remove_dir_all(root);
}

/// Пустой failed-кеш источника не должен блокировать сетевую попытку в окне
/// `FAILED_SOURCE_RETRY`: иначе на фильтрованной сети сканер навсегда
/// застревал на «source recently failed; stale cache used» с нулём строк.
#[test]
#[ignore = "uses real network and free proxy lists"]
fn retries_empty_failed_source_cache() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();
    let root = temporary_directory("source-retry");
    let dir = root.join("proxy");
    if !discover_pool_for_www(&root, &dir) {
        return;
    }

    // Порог 64 выше 48 точек кеша: сканер обязан дойти до списков GitHub.
    let restarted = proxy::start(StartOptions {
        dir: Some(dir.to_string_lossy().into_owned()),
        port: Some(0),
        min_working: Some(64),
        ..StartOptions::default()
    })
    .expect("restart proxy subsystem");
    assert!(!restarted.external);
    poison_source_caches(&dir);

    let cdn_url = "https://cdn2.steamgriddb.com/thumb/source-retry-test.jpg";
    assert!(proxy::report_url_failure(
        cdn_url,
        "connection reset by peer"
    ));
    let report = proxy::ensure(cdn_url, 180_000);
    println!("source-retry ensure: {report:?}");
    assert!(report.working >= 10, "scan must still work: {report:?}");

    // `ensure` возвращается, как только появились первые рабочие прокси;
    // сканер продолжает добирать до порога 64 в фоне.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let status = loop {
        let status = proxy::status();
        if (status.probes > restarted.upstreams as u64 && !status.discovery.starts_with("scanning"))
            || std::time::Instant::now() >= deadline
        {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    println!("source-retry status: {status:?}");
    assert!(
        status.probes > restarted.upstreams as u64,
        "empty failed cache must not skip source network fetch: {status:?}"
    );

    proxy::stop();
    let _ = std::fs::remove_dir_all(root);
}

/// Источник недоступен напрямую (политика уже держит его в blocked): список
/// тянется через локальный SOCKS5 и кеш пула, а при полном отказе скан не
/// зависает на 38 одинаковых таймаутах — `transport_failed` обрывает проход.
#[test]
#[ignore = "uses real network and free proxy lists"]
fn blocked_source_host_does_not_hang_scan() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();
    let root = temporary_directory("source-blocked");
    let dir = root.join("proxy");
    if !discover_pool_for_www(&root, &dir) {
        return;
    }

    // Прямой raw.githubusercontent.com уже помечен как проблемный в domains.json.
    let domains_path = dir.join("domains.json");
    let text = std::fs::read_to_string(&domains_path).expect("domains.json");
    let mut stored: serde_json::Value = serde_json::from_str(&text).expect("domains json");
    let blocked = stored
        .get_mut("blocked")
        .and_then(|value: &mut serde_json::Value| value.as_array_mut())
        .expect("blocked list");
    blocked.push(serde_json::Value::String(
        "raw.githubusercontent.com".to_string(),
    ));
    std::fs::write(
        &domains_path,
        serde_json::to_string_pretty(&stored).expect("policy json"),
    )
    .expect("write domains");

    let restarted = proxy::start(StartOptions {
        dir: Some(dir.to_string_lossy().into_owned()),
        port: Some(0),
        min_working: Some(64),
        ..StartOptions::default()
    })
    .expect("restart proxy subsystem");
    assert!(!restarted.external);
    poison_source_caches(&dir);

    let started_at = std::time::Instant::now();
    let cdn_url = "https://cdn2.steamgriddb.com/thumb/source-blocked-test.jpg";
    assert!(proxy::report_url_failure(
        cdn_url,
        "connection reset by peer"
    ));
    let report = proxy::ensure(cdn_url, 60_000);
    println!("blocked-source ensure: {report:?}");
    assert!(report.working >= 10, "cached pool must still be ready");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
    let status = loop {
        let status = proxy::status();
        if !status.discovery.starts_with("scanning") || std::time::Instant::now() >= deadline {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let elapsed = started_at.elapsed();
    println!(
        "blocked-source status in {:.1}s: {status:?}",
        elapsed.as_secs_f64()
    );
    assert!(
        elapsed < std::time::Duration::from_secs(40),
        "blocked source host must fail fast, not stall the scan"
    );

    proxy::stop();
    let _ = std::fs::remove_dir_all(root);
}
