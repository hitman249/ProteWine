//! Автоматический поиск прокси и локальный SOCKS5.
//!
//! Схема:
//! 1. При старте приложения поднимается локальный SOCKS5 на `127.0.0.1`.
//! 2. Внешние процессы получают `ALL_PROXY=socks5h://127.0.0.1:<port>`.
//! 3. Первый прямой запрос к домену либо проходит, либо помечает домен как
//!    проблемный (`Policy`). Для проблемного домена лениво запускается
//!    сканер: HTTPS → HTTP → SOCKS5 → SOCKS4, пачки по 500, таймаут 3 s.
//! 4. Как только для домена найдено ≥10 рабочих прокси, сканирование
//!    прекращается (текущая пачка доводится до конца), пул кешируется.
//! 5. Локальный сервер ведёт соединения через пул с балансировкой и
//!    failover'ом до первого ответа цели.
//!
//! Пользовательский `ALL_PROXY`/`HTTPS_PROXY` проверяется при старте; если он
//! работает, он становится единственным upstream, авто-поиск не запускается.

pub mod model;
pub mod normalize;
pub mod policy;
pub mod pool;
pub mod probe;
pub mod service;
pub mod socks;
pub mod sources;
pub mod tunnel;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use model::{ProxyEndpoint, ProxyProtocol, Target};
pub use policy::{Route, classify_transport_error, is_suspicious_status};
pub use service::{EnsureReport, Status};

use service::{Options, STATE_DISABLED, Service};

/// Переменные, которые внешние программы понимают как «иди через SOCKS5».
/// `socks5h` — имя резолвит прокси/локальный сервер, а не клиент.
const PROXY_ENV_KEYS: &[&str] = &[
    "ALL_PROXY",
    "all_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
];

struct Runtime {
    service: Arc<Service>,
    server: Mutex<Option<socks::SocksServer>>,
}

static RUNTIME: Mutex<Option<Arc<Runtime>>> = Mutex::new(None);

/// Параметры старта из `core.proxy.start`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StartOptions {
    pub dir: Option<String>,
    pub port: Option<u16>,
    pub min_working: Option<usize>,
    pub max_working: Option<usize>,
    pub batch_size: Option<usize>,
    pub probe_timeout_ms: Option<u64>,
    pub workers: Option<usize>,
    pub list_ttl_hours: Option<u64>,
}

impl StartOptions {
    fn into_options(self) -> Options {
        let mut options = Options::default();
        options.dir = self.dir;
        if let Some(port) = self.port {
            options.port = port;
        }
        options.min_working = self
            .min_working
            .unwrap_or(service::MIN_WORKING)
            .clamp(1, 64);
        options.max_working = self
            .max_working
            .unwrap_or(service::MAX_WORKING)
            .clamp(options.min_working, 128);
        options.batch_size = self
            .batch_size
            .unwrap_or(service::BATCH_SIZE)
            .clamp(1, 5000);
        options.probe_timeout = Duration::from_millis(
            self.probe_timeout_ms
                .unwrap_or(service::PROBE_TIMEOUT.as_millis() as u64)
                .clamp(300, 15000),
        );
        options.workers = self.workers.unwrap_or(service::PROBE_WORKERS).clamp(1, 512);
        options.list_ttl_hours = self.list_ttl_hours.unwrap_or(12).clamp(1, 24 * 30);
        options
    }
}

/// Поднять локальный SOCKS5 и (опционально) принять пользовательский прокси.
/// Идемпотентно: повторный вызов возвращает текущий статус.
pub fn start(options: StartOptions) -> anyhow::Result<Status> {
    {
        let guard = RUNTIME.lock().unwrap();
        if let Some(runtime) = guard.as_ref() {
            return Ok(runtime.service.status());
        }
    }

    let options = options.into_options();
    let service = Service::create(options);

    let router: Arc<dyn socks::SocksRouter> = service.clone();
    let server = match socks::SocksServer::start(service.options.port, router.clone()) {
        Ok(server) => server,
        Err(error) => {
            // Порт занят (второй экземпляр или чужой процесс): берём
            // эфемерный. Внешние программы получат фактический адрес из env.
            log::warn!(
                "proxy: port {} is unavailable ({error}), binding an ephemeral port",
                service.options.port
            );
            socks::SocksServer::start(0, router)?
        }
    };
    let address = server.addr();
    service.set_server_addr(address);

    // Пользовательский прокси имеет приоритет над авто-поиском. Проверка
    // идёт после bind: локальный сервер уже жив, а `is_own_address` знает
    // фактический порт. Если прокси не работает — молча продолжаем: первый
    // сбой домена запустит сканер.
    let _external = service.adopt_external_proxy();

    let runtime = Arc::new(Runtime {
        service: service.clone(),
        server: Mutex::new(Some(server)),
    });

    let mut guard = RUNTIME.lock().unwrap();
    if let Some(existing) = guard.as_ref() {
        // Проиграли гонку со вторым стартом: свою подсистему гасим.
        if let Some(server) = runtime.server.lock().unwrap().take() {
            server.stop();
        }
        service.stop();
        // Победивший экземпляр мог остаться без выставленного адреса, если
        // проигравший стартовал первым: ассеты обязаны смотреть на живой сервер.
        if let Some(existing_address) = existing.service.server_address() {
            http_profile::set_asset_proxy(Some(format!("socks5://{existing_address}")));
        }
        return Ok(existing.service.status());
    }
    *guard = Some(runtime);

    // GPUI-картинки (`<img src="https://…">`) идут через тот же локальный
    // SOCKS5: иначе заблокированный CDN галереи обходит прокси-политику.
    http_profile::set_asset_proxy(Some(format!("socks5://{address}")));
    // Ошибка/таймаут загрузки картинки обязан пометить домен проблемным и
    // запустить автопоиск — иначе CDN с зависшим телом остаётся в direct.
    http_profile::set_asset_hooks(Some(confirm_direct), Some(report_url_failure));

    log::info!(
        "proxy: local SOCKS5 at socks5h://{address}, external upstream: {}",
        service.status().external
    );
    Ok(service.status())
}

pub fn stop() {
    let runtime = RUNTIME.lock().unwrap().take();
    let Some(runtime) = runtime else {
        return;
    };
    if let Some(server) = runtime.server.lock().unwrap().take() {
        server.stop();
    }
    runtime.service.stop();
    http_profile::set_asset_proxy(None);
    http_profile::set_asset_hooks(None, None);
    log::info!("proxy: stopped");
}

pub fn status() -> Status {
    let guard = RUNTIME.lock().unwrap();
    match guard.as_ref() {
        Some(runtime) => runtime.service.status(),
        None => Status {
            running: false,
            address: None,
            port: socks::DEFAULT_PORT,
            upstreams: 0,
            external: false,
            direct_domains: 0,
            blocked_domains: 0,
            discovery: STATE_DISABLED.to_string(),
            batches: 0,
            probes: 0,
            added: 0,
            current_protocol: None,
        },
    }
}

pub(crate) fn current_service() -> Option<Arc<Service>> {
    let guard = RUNTIME.lock().unwrap();
    guard.as_ref().map(|runtime| runtime.service.clone())
}

fn current_address() -> Option<std::net::SocketAddr> {
    let guard = RUNTIME.lock().unwrap();
    let runtime = guard.as_ref()?;
    runtime.service.server_address()
}

/// `core.proxy.ensure(target, waitMs)`: запустить поиск и подождать рабочие
/// прокси. `waitMs = 0` — только запуск, без ожидания.
pub fn ensure(input: &str, wait_ms: u64) -> EnsureReport {
    let Some(service) = current_service() else {
        let target = Target::parse(input);
        return EnsureReport {
            target: target
                .as_ref()
                .map(|target| target.authority())
                .unwrap_or_else(|| input.to_string()),
            domain: target
                .as_ref()
                .map(|target| target.host.clone())
                .unwrap_or_default(),
            port: target.as_ref().map(|target| target.port).unwrap_or(0),
            state: STATE_DISABLED.to_string(),
            working: 0,
            external: false,
        };
    };
    service.ensure_target(input, wait_ms)
}

/// Маршрут для внутреннего HTTP-клиента (`core.net`).
pub fn route_for_url(url: &str) -> Route {
    Service::route_for_url(url)
}

/// Маршрут для произвольного TCP-соединения (WebSocket-CM и т.п.).
pub fn route_host(host: &str, port: u16) -> Route {
    Service::route_host(host, port)
}

/// TCP-соединение через локальный SOCKS5 (`CONNECT`, имя резолвит сервер).
/// Нужно транспортам, которые не умеют прокси-переменные (WebSocket-CM).
/// Таймаут распространяется на handshake: локальный сервер сам ждёт upstream.
pub fn local_connect(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let address = current_address().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotConnected,
            "proxy: local SOCKS5 is not running",
        )
    })?;
    let mut sock = TcpStream::connect_timeout(&address, timeout)?;
    sock.set_nodelay(true).ok();
    sock.set_read_timeout(Some(timeout))?;
    sock.set_write_timeout(Some(timeout))?;

    sock.write_all(&[0x05, 0x01, 0x00])?;
    let mut greeting = [0u8; 2];
    sock.read_exact(&mut greeting)?;
    if greeting != [0x05, 0x00] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("proxy: local SOCKS5 greeting rejected: {greeting:?}"),
        ));
    }

    let mut request = vec![0x05, 0x01, 0x00];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            request.push(0x01);
            request.extend_from_slice(&ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            request.push(0x04);
            request.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            let bytes = host.as_bytes();
            if bytes.len() > 255 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "proxy: host too long",
                ));
            }
            request.push(0x03);
            request.push(bytes.len() as u8);
            request.extend_from_slice(bytes);
        }
    }
    request.extend_from_slice(&port.to_be_bytes());
    sock.write_all(&request)?;

    let mut head = [0u8; 4];
    sock.read_exact(&mut head)?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("proxy: local SOCKS5 connect rejected: {head:?}"),
        ));
    }

    let tail = match head[3] {
        0x01 => 4 + 2,
        0x04 => 16 + 2,
        0x03 => {
            let mut length = [0u8; 1];
            sock.read_exact(&mut length)?;
            usize::from(length[0]) + 2
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("proxy: local SOCKS5 bad address type {other}"),
            ));
        }
    };
    let mut bound = vec![0u8; tail];
    sock.read_exact(&mut bound)?;
    Ok(sock)
}

/// Дождаться хотя бы одного рабочего прокси для URL.
pub fn wait_for_url(url: &str, max: Duration) -> bool {
    ensure(url, max.as_millis() as u64).working > 0
}

/// Сообщить о транспортном сбое прямого запроса. `true` — домен помечен
/// проблемным и поиск запущен.
pub fn report_url_failure(url: &str, message: &str) -> bool {
    Service::report_url_failure(url, message)
}

/// Прямой запрос через прокси прошёл: домен точно фильтруется напрямую.
pub fn confirm_blocked(url: &str) {
    Service::confirm_blocked(url);
}

/// Прямой запрос прошёл: домен в белом списке.
pub fn confirm_direct(url: &str) {
    Service::confirm_direct(url);
}

/// `socks5://127.0.0.1:<port>` для ureq. `None`, пока сервер не поднят.
pub fn local_socks_url() -> Option<String> {
    current_address().map(|address| format!("socks5://{address}"))
}

/// Адрес локального сервера.
pub fn local_address() -> Option<String> {
    current_address().map(|address| address.to_string())
}

/// Вставить `ALL_PROXY` в окружение spawn'а, если прокси-подсистема жива.
///
/// Явные прокси-переменные вызывающего не перетираются: если JS передал свой
/// прокси в `env`, это осознанный выбор. Иначе внешняя программа получает
/// локальный сервер — и уже он балансирует/failover'ит upstream'ы.
pub fn inject_env(env: &mut HashMap<String, String>) {
    let Some(address) = current_address() else {
        return;
    };
    if PROXY_ENV_KEYS
        .iter()
        .any(|key: &&str| env.contains_key(*key))
    {
        return;
    }

    let value = format!("socks5h://{address}");
    for key in PROXY_ENV_KEYS {
        env.insert((*key).to_string(), value.clone());
    }
}

/// Значения для диагностики/JS.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvReport {
    pub local: Option<String>,
    pub variables: HashMap<String, String>,
}

pub fn env_report() -> EnvReport {
    let local = local_socks_url();
    let mut variables = HashMap::new();
    if let Some(value) = &local {
        let socks = value.replacen("socks5://", "socks5h://", 1);
        for key in PROXY_ENV_KEYS {
            variables.insert((*key).to_string(), socks.clone());
        }
    }
    EnvReport { local, variables }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_sanitized() {
        let options = StartOptions {
            port: Some(1),
            min_working: Some(0),
            max_working: Some(500),
            batch_size: Some(100_000),
            probe_timeout_ms: Some(1),
            workers: Some(10_000),
            dir: None,
            list_ttl_hours: Some(0),
        }
        .into_options();

        assert_eq!(options.port, 1);
        assert_eq!(options.min_working, 1);
        assert_eq!(options.max_working, 128);
        assert_eq!(options.batch_size, 5000);
        assert_eq!(options.probe_timeout, Duration::from_millis(300));
        assert_eq!(options.workers, 512);
        assert_eq!(options.list_ttl_hours, 1);
    }

    #[test]
    fn empty_proxy_env_keys_are_covered() {
        assert!(PROXY_ENV_KEYS.contains(&"ALL_PROXY"));
        assert!(PROXY_ENV_KEYS.contains(&"all_proxy"));
    }

    /// Сквозной старт: сервер слушает, env получает фактический адрес,
    /// остановка освобождает порт.
    #[test]
    fn starts_and_stops_local_server() {
        let dir = std::env::temp_dir().join(format!("protewine-proxy-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let started = start(StartOptions {
            dir: Some(dir.to_string_lossy().into_owned()),
            port: Some(0),
            ..StartOptions::default()
        })
        .expect("start proxy");

        assert!(started.running);
        assert!(started.address.is_some());

        let mut env: HashMap<String, String> = HashMap::new();
        inject_env(&mut env);
        let proxy = env.get("ALL_PROXY").expect("ALL_PROXY must be injected");
        assert!(proxy.starts_with("socks5h://127.0.0.1:"));
        assert!(env.contains_key("HTTPS_PROXY"));

        stop();
        assert!(!status().running);
        let _ = std::fs::remove_dir_all(dir);
    }
}
