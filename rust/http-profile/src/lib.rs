//! Профиль HTTP/HTTPS-запросов, представляющий приложение браузером Chrome.
//!
//! Зачем это нужно: часть CDN и API (в том числе GitHub API в некоторых сетях)
//! отсекает клиентов по связке «User-Agent + набор заголовков + TLS ClientHello».
//! `ureq` по умолчанию отправляет `ureq/<version>` и рукопожатие rustls,
//! которое не похоже на Chrome. Этот крейт собирает один транспорт:
//!
//! * браузерный User-Agent и заголовки `Sec-CH-UA`/`Sec-Fetch-*`;
//! * TLS 1.3 + 1.2, порядок cipher suite и key share групп как у Chrome
//!   (в пределах возможностей rustls);
//! * ALPN `http/1.1` — `ureq` не умеет HTTP/2, поэтому `h2` не предлагаем:
//!   иначе сервер выберет протокол, который клиент не сможет обслужить;
//! * резолвер, который ставит IPv4-адреса раньше IPv6. Сеть без IPv6-маршрута
//!   отвечает на connect к IPv6 `Network is unreachable`, и ureq делит общий
//!   таймаут соединения между адресами; IPv4-first даёт рабочему адресу
//!   полный срок, а не остаток после неудачной попытки.
//!
//! Точный отпечаток Chrome (порядок TLS-расширений, GREASE, HTTP/2) rustls
//! воспроизвести не может: порядок расширений задан реализацией. Здесь
//! совпадают те параметры, которыми можно управлять через публичный API.

use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::ring::cipher_suite::{
    TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256, TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
    TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256, TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
    TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384, TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
    TLS13_AES_128_GCM_SHA256, TLS13_AES_256_GCM_SHA384, TLS13_CHACHA20_POLY1305_SHA256,
};
use rustls::crypto::ring::kx_group::{SECP256R1, SECP384R1, X25519};
use rustls::crypto::{CryptoProvider, SupportedKxGroup};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme, SupportedCipherSuite,
};
use ureq::{Agent, AgentBuilder, Proxy, Request};

mod rate_limit;
pub use rate_limit::{MIN_REQUEST_INTERVAL, throttle_host, throttle_url};

/// Браузерный User-Agent. Версия должна совпадать с `Sec-CH-UA` ниже:
/// расхождение — заметный признак подделки.
pub const CHROME_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36";

const SEC_CH_UA: &str =
    "\"Chromium\";v=\"136\", \"Google Chrome\";v=\"136\", \"Not.A/Brand\";v=\"99\"";
const SEC_CH_UA_MOBILE: &str = "?0";
const SEC_CH_UA_PLATFORM: &str = "\"Linux\"";
const ACCEPT_LANGUAGE: &str = "en-US,en;q=0.9";

/// Навигация/скачивание файла: так Chrome открывает страницу и получает архив.
const ACCEPT_DOCUMENT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7";
/// XHR/fetch из приложения: JSON и произвольные тела.
const ACCEPT_FETCH: &str = "*/*";
/// Загрузка картинки (`<img>` в GPUI): Chrome не просит HTML.
const ACCEPT_IMAGE: &str = "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8";

/// Тип запроса влияет только на `Accept`/`Sec-Fetch-*`: Chrome отправляет
/// разные наборы для навигации, fetch и картинок.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeRequestKind {
    /// Переход по ссылке или скачивание файла.
    Document,
    /// `fetch`/XHR из приложения.
    Fetch,
    /// Загрузка изображения.
    Image,
}

/// Сколько ждём системный DNS. `ToSocketAddrs` умеет висеть вечно на poisoned
/// DNS у провайдера, а весь HTTP-запрос иначе ждал бы имя без границы.
const DNS_TIMEOUT: Duration = Duration::from_secs(5);
/// Кеш имён: картинки галереи идут на один CDN десятками, повторный getaddrinfo
/// для каждого из них не нужен.
const DNS_TTL: Duration = Duration::from_secs(60);

/// Резолвер ставит IPv4 раньше IPv6. `ToSocketAddrs` порядок не гарантирует,
/// а getaddrinfo в сети без IPv6-маршрута может отдать IPv6 первым.
///
/// Резолв вынесен в поток: системный вызов нельзя прервать по таймауту, но
/// результат можно не ждать дольше `DNS_TIMEOUT`.
pub fn ipv4_first(netloc: &str) -> io::Result<Vec<SocketAddr>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Vec<SocketAddr>)>>> = OnceLock::new();

    let key = netloc.to_string();
    {
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let guard = cache.lock().unwrap();
        if let Some((at, addresses)) = guard.get(&key)
            && at.elapsed() < DNS_TTL
        {
            return Ok(addresses.clone());
        }
    }

    let (sender, receiver) = std::sync::mpsc::channel();
    let resolver_host = key.clone();
    let spawned = std::thread::Builder::new()
        .name("http-dns".to_string())
        .spawn(move || {
            let result = ToSocketAddrs::to_socket_addrs(resolver_host.as_str())
                .map(|addresses| sort_ipv4_first(addresses.collect()));
            let _ = sender.send(result);
        });

    if let Err(error) = spawned {
        return Err(io::Error::other(format!("dns thread: {error}")));
    }

    let addresses = match receiver.recv_timeout(DNS_TIMEOUT) {
        Ok(result) => result?,
        Err(RecvTimeoutError::Timeout) => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("dns timeout for {netloc}"),
            ));
        }
        Err(RecvTimeoutError::Disconnected) => {
            return Err(io::Error::other("dns resolver disconnected"));
        }
    };

    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    cache
        .lock()
        .unwrap()
        .insert(key, (Instant::now(), addresses.clone()));

    Ok(addresses)
}

/// Вынесено отдельно, чтобы порядок можно было проверить тестом без DNS.
fn sort_ipv4_first(mut addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    addresses.sort_by_key(|address: &SocketAddr| u8::from(address.is_ipv6()));
    addresses
}

/// Порядок cipher suite как у Chrome для поддерживаемого rustls подмножества.
/// Chrome ставит AES-128 GCM первым, затем AES-256 GCM и ChaCha20.
fn chrome_cipher_suites() -> Vec<SupportedCipherSuite> {
    vec![
        // TLS 1.3
        TLS13_AES_128_GCM_SHA256,
        TLS13_AES_256_GCM_SHA384,
        TLS13_CHACHA20_POLY1305_SHA256,
        // TLS 1.2: Chrome предпочитает AES-128 GCM, затем AES-256 GCM,
        // затем ChaCha20; ECDSA-варианты идут раньше RSA.
        TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
        TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
        TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
        TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
        TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
        TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
    ]
}

/// Chrome предлагает X25519, затем P-256 и P-384. Порядок key share групп
/// входит в отпечаток ClientHello и управляется через `CryptoProvider`.
fn chrome_kx_groups() -> Vec<&'static dyn SupportedKxGroup> {
    vec![X25519, SECP256R1, SECP384R1]
}

fn chrome_provider() -> CryptoProvider {
    let mut provider: CryptoProvider = rustls::crypto::ring::default_provider();
    provider.cipher_suites = chrome_cipher_suites();
    provider.kx_groups = chrome_kx_groups();
    provider
}

/// TLS-конфигурация Chrome-профиля. Кешируется: сборка ClientConfig не должна
/// повторяться на каждый запрос.
pub fn chrome_tls_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();

    CONFIG
        .get_or_init(|| {
            let config: ClientConfig =
                ClientConfig::builder_with_provider(Arc::new(chrome_provider()))
                    .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
                    .expect("ring provider supports TLS 1.2 and TLS 1.3")
                    .with_root_certificates(RootCertStore {
                        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
                    })
                    .with_no_client_auth();

            let mut config: ClientConfig = config;
            // ureq — HTTP/1.1. Если объявить `h2`, сервер выберет HTTP/2,
            // и запрос сломается на первом же фрейме.
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            config.enable_sni = true;

            Arc::new(config)
        })
        .clone()
}

/// Локальный SOCKS5, через который GPUI-транспорт тянет удалённые ассеты.
/// `core.proxy.start()` выставляет его после bind; `stop()` снимает.
static ASSET_PROXY: Mutex<Option<String>> = Mutex::new(None);

pub fn set_asset_proxy(url: Option<String>) {
    *ASSET_PROXY.lock().unwrap() = url;
}

fn asset_proxy() -> Option<String> {
    ASSET_PROXY.lock().unwrap().clone()
}

/// Хуки прокси-политики для GPUI-ассетов. `gpuix-native` не зависит от
/// `protewine-core`, поэтому связь идёт через функции, которые регистрирует
/// `core.proxy`: успех подтверждает прямой путь, ошибка/таймаут помечает домен
/// проблемным и запускает автопоиск.
pub type AssetSuccessHook = fn(&str);
pub type AssetFailureHook = fn(&str, &str) -> bool;

static ASSET_HOOKS: Mutex<(Option<AssetSuccessHook>, Option<AssetFailureHook>)> =
    Mutex::new((None, None));

pub fn set_asset_hooks(success: Option<AssetSuccessHook>, failure: Option<AssetFailureHook>) {
    *ASSET_HOOKS.lock().unwrap() = (success, failure);
}

pub fn report_asset_success(url: &str) {
    let hook = ASSET_HOOKS.lock().unwrap().0;
    if let Some(hook) = hook {
        hook(url);
    }
}

pub fn report_asset_failure(url: &str, message: &str) -> bool {
    let hook = ASSET_HOOKS.lock().unwrap().1;
    hook.map(|hook| hook(url, message)).unwrap_or(false)
}

/// Строитель агента с Chrome-профилем. Вызывающий добавляет свои таймауты и
/// лимит редиректов: у core.net и GPUI-транспорта они разные.
pub fn agent_builder() -> AgentBuilder {
    AgentBuilder::new()
        .user_agent(CHROME_USER_AGENT)
        .resolver(ipv4_first)
        .tls_config(chrome_tls_config())
}

/// Агент для удалённых `img` GPUI: при живом локальном SOCKS5 идёт через него,
/// чтобы заблокированный CDN картинок попадал в прокси-политику и пул, а не
/// висел напрямую.
pub fn asset_agent_builder() -> AgentBuilder {
    let builder = agent_builder();

    let Some(url) = asset_proxy() else {
        return builder;
    };

    match Proxy::new(&url) {
        Ok(proxy) => builder.proxy(proxy),
        Err(_) => builder,
    }
}

/// Готовый агент с Chrome-профилем и без дополнительных политик.
pub fn agent() -> Agent {
    agent_builder().build()
}

/// Профильная TLS-конфигурация для собственных туннелей (проверка
/// доступности цели). Возвращает тот же ClientConfig, что и HTTP-агент.
pub fn tls_config() -> Arc<ClientConfig> {
    chrome_tls_config()
}

/// TLS-конфигурация для соединения **с самим прокси**.
///
/// HTTPS-прокси в списках заданы IP-адресом, а сертификат выписан на
/// доменное имя: проверка имени по IP заведомо провалится, и все такие
/// прокси будут отвергнуты. Проверять сертификат прокси бессмысленно ещё и
/// потому, что подлинность цели проверяется вложенным TLS с обычным
/// `tls_config`: подложный прокси не сможет подделать сертификат
/// SteamGridDB и максимум откажется обслуживать CONNECT.
pub fn tls_config_any_cert() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();

    CONFIG
        .get_or_init(|| {
            let config: ClientConfig =
                ClientConfig::builder_with_provider(Arc::new(chrome_provider()))
                    .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
                    .expect("ring provider supports TLS 1.2 and TLS 1.3")
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(AcceptAnyCertificate))
                    .with_no_client_auth();

            let mut config: ClientConfig = config;
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            config.enable_sni = true;
            Arc::new(config)
        })
        .clone()
}

/// Проверяющий, принимающий любой сертификат. Используется только для
/// внешнего TLS до прокси; цель внутри туннеля проверяется отдельно.
#[derive(Debug)]
struct AcceptAnyCertificate;

impl ServerCertVerifier for AcceptAnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        chrome_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Заголовки, которые Chrome отправляет независимо от типа запроса.
fn apply_common_headers(request: Request) -> Request {
    request
        .set("Accept-Language", ACCEPT_LANGUAGE)
        .set("Sec-CH-UA", SEC_CH_UA)
        .set("Sec-CH-UA-Mobile", SEC_CH_UA_MOBILE)
        .set("Sec-CH-UA-Platform", SEC_CH_UA_PLATFORM)
        .set("Connection", "keep-alive")
}

/// Дополнить запрос заголовками Chrome. Вызывать до пользовательских
/// заголовков: `set` заменяет не-`x-` заголовки, поэтому явный `Accept`
/// вызывающего переопределит профильный.
pub fn apply_chrome_headers(request: Request, kind: ChromeRequestKind) -> Request {
    let request: Request = apply_common_headers(request);

    match kind {
        ChromeRequestKind::Document => request
            .set("Accept", ACCEPT_DOCUMENT)
            .set("Upgrade-Insecure-Requests", "1")
            .set("Sec-Fetch-Site", "none")
            .set("Sec-Fetch-Mode", "navigate")
            .set("Sec-Fetch-User", "?1")
            .set("Sec-Fetch-Dest", "document")
            .set("Priority", "u=0, i"),
        ChromeRequestKind::Fetch => request
            .set("Accept", ACCEPT_FETCH)
            .set("Sec-Fetch-Site", "cross-site")
            .set("Sec-Fetch-Mode", "cors")
            .set("Sec-Fetch-Dest", "empty")
            .set("Priority", "u=1, i"),
        ChromeRequestKind::Image => request
            .set("Accept", ACCEPT_IMAGE)
            .set("Sec-Fetch-Site", "cross-site")
            .set("Sec-Fetch-Mode", "no-cors")
            .set("Sec-Fetch-Dest", "image")
            .set("Priority", "u=1, i"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener};
    use std::thread;

    #[test]
    fn resolver_prefers_ipv4() {
        let v6: SocketAddr = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 443);
        let v4: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 443);
        let sorted: Vec<SocketAddr> = sort_ipv4_first(vec![v6, v4]);

        assert!(sorted[0].is_ipv4());
        assert!(sorted[1].is_ipv6());
    }

    #[test]
    fn cipher_suite_order_matches_chrome() {
        let config: Arc<ClientConfig> = chrome_tls_config();
        let suites: Vec<rustls::CipherSuite> = config
            .crypto_provider()
            .cipher_suites
            .iter()
            .map(|suite: &SupportedCipherSuite| suite.suite())
            .collect();

        assert_eq!(
            suites,
            vec![
                rustls::CipherSuite::TLS13_AES_128_GCM_SHA256,
                rustls::CipherSuite::TLS13_AES_256_GCM_SHA384,
                rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
                rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
                rustls::CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
                rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
                rustls::CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
                rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
                rustls::CipherSuite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
            ]
        );

        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }

    #[test]
    fn sends_chrome_headers() {
        let listener: TcpListener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let address = listener.local_addr().expect("local address");

        let server = thread::spawn(move || -> String {
            let (mut stream, _) = listener.accept().expect("accept request");
            let mut buffer: [u8; 8192] = [0; 8192];
            let read: usize = stream.read(&mut buffer).expect("read request");
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .expect("write response");
            String::from_utf8_lossy(&buffer[..read]).into_owned()
        });

        let response = apply_chrome_headers(
            agent().get(&format!("http://{address}/")),
            ChromeRequestKind::Fetch,
        )
        .call()
        .expect("http request");
        assert_eq!(response.status(), 200);

        let request: String = server.join().expect("server thread");
        assert!(request.contains(&format!("User-Agent: {CHROME_USER_AGENT}")));
        assert!(request.contains("Sec-CH-UA:"));
        assert!(request.contains("Sec-Fetch-Site: cross-site"));
        assert!(request.contains("Sec-Fetch-Mode: cors"));
        assert!(request.contains("Sec-Fetch-Dest: empty"));
        assert!(request.contains("Accept-Language: en-US,en;q=0.9"));
    }

    #[test]
    fn document_kind_uses_navigation_headers() {
        let listener: TcpListener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let address = listener.local_addr().expect("local address");

        let server = thread::spawn(move || -> String {
            let (mut stream, _) = listener.accept().expect("accept request");
            let mut buffer: [u8; 8192] = [0; 8192];
            let read: usize = stream.read(&mut buffer).expect("read request");
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .expect("write response");
            String::from_utf8_lossy(&buffer[..read]).into_owned()
        });

        let response = apply_chrome_headers(
            agent().get(&format!("http://{address}/")),
            ChromeRequestKind::Document,
        )
        .call()
        .expect("http request");
        assert_eq!(response.status(), 200);

        let request: String = server.join().expect("server thread");
        assert!(request.contains("Sec-Fetch-Mode: navigate"));
        assert!(request.contains("Sec-Fetch-Dest: document"));
        assert!(request.contains("Upgrade-Insecure-Requests: 1"));
    }
}
