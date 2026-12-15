//! Модель прокси: протокол, конечная точка, цель.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

/// Протокол промежуточного прокси.
///
/// Порядок вариантов — это и есть приоритет перебора: HTTPS-прокси для
/// провайдерского фильтра выглядит как обычный TLS к чужому серверу, дальше
/// идут плоский HTTP CONNECT, SOCKS5 и SOCKS4. Чем ниже протокол в списке,
/// тем заметнее трафик для DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProxyProtocol {
    Https,
    Http,
    Socks5,
    Socks4,
}

impl ProxyProtocol {
    /// Порядок фаз сканирования. Меняется только вместе с политикой поиска.
    pub const PRIORITY: [ProxyProtocol; 4] = [
        ProxyProtocol::Https,
        ProxyProtocol::Http,
        ProxyProtocol::Socks5,
        ProxyProtocol::Socks4,
    ];

    pub fn scheme(self) -> &'static str {
        match self {
            ProxyProtocol::Https => "https",
            ProxyProtocol::Http => "http",
            ProxyProtocol::Socks5 => "socks5",
            ProxyProtocol::Socks4 => "socks4",
        }
    }

    pub fn label(self) -> &'static str {
        // Именно label: списки часто содержат «https»-прокси, которые на деле
        // отвечают плоским CONNECT. Эффективный протокол пишется отдельно.
        self.scheme()
    }

    /// Разбор схемы из строки списка. Неизвестная схема — не прокси.
    pub fn from_scheme(scheme: &str) -> Option<Self> {
        match scheme.to_ascii_lowercase().as_str() {
            "https" => Some(ProxyProtocol::Https),
            "http" => Some(ProxyProtocol::Http),
            "socks5" | "socks5h" | "socks" => Some(ProxyProtocol::Socks5),
            "socks4" | "socks4a" => Some(ProxyProtocol::Socks4),
            _ => None,
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            ProxyProtocol::Https => 443,
            ProxyProtocol::Http => 80,
            ProxyProtocol::Socks5 | ProxyProtocol::Socks4 => 1080,
        }
    }
}

impl fmt::Display for ProxyProtocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.scheme())
    }
}

/// Конечная точка промежуточного прокси без привязки к протоколу.
///
/// Один и тот же `host:port` может встречаться в списках как HTTP и как
/// HTTPS: нормализатор не выбирает за него протокол, а сканер пробует
/// объявленный, затем плоский CONNECT.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProxyEndpoint {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl ProxyEndpoint {
    pub fn new(host: String, port: u16) -> Self {
        Self {
            host,
            port,
            username: None,
            password: None,
        }
    }

    /// `host:port` с квадратными скобками для IPv6.
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// Строка для логов и JSON-кеша.
    pub fn display(&self) -> String {
        match (&self.username, &self.password) {
            (Some(user), Some(password)) => format!(
                "{}://{}:{}@{}",
                self.scheme_for_display(),
                user,
                password,
                self.authority()
            ),
            (Some(user), None) => {
                format!(
                    "{}://{}@{}",
                    self.scheme_for_display(),
                    user,
                    self.authority()
                )
            }
            _ => format!("{}://{}", self.scheme_for_display(), self.authority()),
        }
    }

    /// Схема в `display` без протокола транспорта: только для читаемости.
    fn scheme_for_display(&self) -> &'static str {
        "proxy"
    }

    pub fn has_credentials(&self) -> bool {
        self.username.is_some()
    }
}

/// Кандидат из списка: точка + объявленный протокол.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Candidate {
    pub endpoint: ProxyEndpoint,
    pub protocol: ProxyProtocol,
}

impl Candidate {
    pub fn display(&self) -> String {
        format!("{}://{}", self.protocol.scheme(), self.endpoint.authority())
    }

    /// Ключ дедупликации: протокол + точка + учётные данные. Один и тот же
    /// адрес под разными протоколами пробуется отдельно, потому что шанс
    /// успеха у HTTPS и SOCKS5 разный.
    pub fn key(&self) -> CandidateKey {
        CandidateKey {
            protocol: self.protocol,
            host: self.endpoint.host.clone(),
            port: self.endpoint.port,
            username: self.endpoint.username.clone(),
            password: self.endpoint.password.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CandidateKey {
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

/// Проверенный рабочий прокси.
#[derive(Debug, Clone)]
pub struct WorkingProxy {
    pub endpoint: ProxyEndpoint,
    /// Протокол, который реально сработал (HTTPS-кандидат мог откатиться
    /// к плоскому CONNECT).
    pub protocol: ProxyProtocol,
    pub latency: Duration,
}

/// Цель, которую прокси обязан уметь достать.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub host: String,
    pub port: u16,
}

impl Target {
    pub fn new(host: String, port: u16) -> Self {
        Self { host, port }
    }

    /// Хост в URL или голый домен. Порт по умолчанию — из схемы.
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }

        if let Some((scheme, rest)) = trimmed.split_once("://") {
            let default_port = match scheme.to_ascii_lowercase().as_str() {
                "https" | "wss" => 443,
                "http" | "ws" => 80,
                _ => return None,
            };
            let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
            let host_port = authority
                .rsplit_once('@')
                .map(|(_, value)| value)
                .unwrap_or(authority);
            let (host, port) = split_host_port(host_port, default_port)?;
            return Some(Target::new(host, port));
        }

        // Голый домен или host:port — удобно для `ensure('www.steamgriddb.com')`.
        let (host, port) = split_host_port(
            trimmed.split(['/', '?', '#']).next().unwrap_or_default(),
            443,
        )?;
        Some(Target::new(host, port))
    }

    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn key(&self) -> String {
        format!("{}|{}", self.host.to_ascii_lowercase(), self.port)
    }

    /// Локальные и приватные адреса нельзя отправлять через публичный прокси:
    /// это либо pet-сервисы пользователя, либо утечка внутренней сети.
    pub fn is_local(&self) -> bool {
        if is_internal_name(&self.host) {
            return true;
        }
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => {
                ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_broadcast()
            }
            Ok(IpAddr::V6(ip)) => {
                ip.is_loopback() || is_unique_local_v6(ip) || is_link_local_v6(ip)
            }
            Err(_) => false,
        }
    }

    /// Публичный ли хост. Нужен для решения «проверять напрямую».
    pub fn is_public(&self) -> bool {
        if is_internal_name(&self.host) {
            return false;
        }
        match self.host.parse::<IpAddr>() {
            Ok(ip) => is_public_ip(ip),
            Err(_) => true,
        }
    }
}

/// `host:port` или `[ipv6]:port`; без порта — `default_port`.
fn split_host_port(input: &str, default_port: u16) -> Option<(String, u16)> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }

    if let Some(stripped) = input.strip_prefix('[') {
        let (host, tail) = stripped.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = match tail.strip_prefix(':') {
            Some(value) => value.parse::<u16>().ok()?,
            None if tail.is_empty() => default_port,
            None => return None,
        };
        if port == 0 {
            return None;
        }
        return Some((host.trim_end_matches('.').to_ascii_lowercase(), port));
    }

    if let Some((host, port)) = input.rsplit_once(':') {
        if host.contains(':') {
            // Голый IPv6 без скобок неоднозначен: последний сегмент можно
            // принять и за порт, и за часть адреса. Отбрасываем.
            return None;
        }
        if host.is_empty() {
            return None;
        }
        let port = port.parse::<u16>().ok()?;
        if port == 0 {
            return None;
        }
        return Some((host.trim_end_matches('.').to_ascii_lowercase(), port));
    }

    Some((
        input.trim_end_matches('.').to_ascii_lowercase(),
        default_port,
    ))
}

/// Имя без точки — поисковый домен локальной сети, а не публичный сайт.
/// Такие адреса нельзя отдавать публичному прокси: это утечка имён LAN.
fn is_internal_name(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.parse::<IpAddr>().is_ok() {
        return false;
    }
    host == "localhost"
        || !host.contains('.')
        || host.ends_with(".local")
        || host.ends_with(".lan")
        || host.ends_with(".home.arpa")
        || host.ends_with(".internal")
        || host.ends_with(".intranet")
        || host.ends_with(".corp")
}

pub fn is_unique_local_v6(ip: Ipv6Addr) -> bool {
    // fc00::/7: приватные адреса IPv6.
    ip.segments()[0] & 0xfe00 == 0xfc00
}

pub fn is_link_local_v6(ip: Ipv6Addr) -> bool {
    // fe80::/10.
    ip.segments()[0] & 0xffc0 == 0xfe80
}

/// Адрес годится как публичный прокси. Приватные, петлевые и служебные
/// диапазоны отбрасываются до сетевого опроса: они не могут быть прокси
/// для внешнего сайта, а соединения к ним заведомо бесполезны.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => {
            !(ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || is_unique_local_v6(ip)
                || is_link_local_v6(ip))
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || ip.is_unspecified()
        // 100.64.0.0/10 (carrier-grade NAT).
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        // 198.18.0.0/15 (benchmarking).
        || (octets[0] == 198 && (18..=19).contains(&octets[1])))
}
