//! Нормализатор строк прокси-листов.
//!
//! Источники отдают данные как угодно: `host:port`, `scheme://host:port`,
//! `user:pass@host:port`, `host:port:user:pass`, строку с комментарием после
//! `#` или `|`, IPv6 в скобках. Живой список может внезапно начать отдавать
//! HTML или JSON с ошибкой — такие строки нормализатор обязан распознать и
//! выбросить, а не превратить в «прокси» с мусорным хостом.

use std::net::IpAddr;

use super::model::{Candidate, ProxyEndpoint, ProxyProtocol, is_public_ip};

/// Почему строка отклонена. Счётчики причин попадают в отчёт сканирования:
/// массовый `BadHost` означает, что источник сменил формат.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    Empty,
    Markup,
    TooLong,
    BadScheme,
    BadPort,
    BadHost,
    NonPublic,
}

impl RejectReason {
    pub fn as_str(self) -> &'static str {
        match self {
            RejectReason::Empty => "empty",
            RejectReason::Markup => "markup",
            RejectReason::TooLong => "tooLong",
            RejectReason::BadScheme => "badScheme",
            RejectReason::BadPort => "badPort",
            RejectReason::BadHost => "badHost",
            RejectReason::NonPublic => "nonPublic",
        }
    }
}

/// Похоже ли содержимое на ответ веб-сервера/ошибку, а не на список.
/// Проверяется первая значимая строка тела: HTML, JSON, «404: Not Found».
pub fn looks_like_markup(line: &str) -> bool {
    let trimmed = line.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return false;
    }

    if trimmed.starts_with('<') || trimmed.starts_with('{') {
        return true;
    }

    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("404: not found")
        || lower.starts_with("404 not found")
        || lower.starts_with("<!doctype")
        || lower.contains("<html")
        || lower.contains("<body")
        || lower.starts_with("[{\"")
}

/// Нормализовать одну строку списка.
///
/// `fallback` — протокол источника (каталог `https/`, `socks5/` и т.п.),
/// который используется, если в строке нет явной схемы. Явная схема
/// сильнее: элемент `socks5://…` внутри http-листа будет пробован как SOCKS5.
pub fn normalize_line(line: &str, fallback: ProxyProtocol) -> Result<Candidate, RejectReason> {
    parse_line(line, fallback, true, false)
}

/// Строка от пользователя (`ALL_PROXY`/`HTTPS_PROXY`). Петлевые и приватные
/// адреса допустимы: tor/локальный прокси пользователя — нормальный upstream.
pub fn normalize_external(value: &str) -> Option<Candidate> {
    parse_line(value, ProxyProtocol::Http, false, true).ok()
}

fn parse_line(
    line: &str,
    fallback: ProxyProtocol,
    require_public: bool,
    allow_single_label: bool,
) -> Result<Candidate, RejectReason> {
    let trimmed = line.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(RejectReason::Empty);
    }
    if trimmed.len() > 512 {
        return Err(RejectReason::TooLong);
    }
    if looks_like_markup(trimmed) {
        return Err(RejectReason::Markup);
    }

    // Комментарии: `#` — основной маркер, `|` — разделитель колонок в
    // табличных листах. Всё после них в прокси не входит.
    let body = trimmed.split('#').next().unwrap_or("").trim();
    if body.is_empty() {
        return Err(RejectReason::Empty);
    }

    let token = body
        .split(|character: char| character.is_whitespace() || character == '|')
        .next()
        .unwrap_or("")
        .trim();
    if token.is_empty() {
        return Err(RejectReason::Empty);
    }

    let had_scheme = token.contains("://");
    let (protocol, mut authority) = match token.split_once("://") {
        Some((scheme, rest)) => {
            let protocol = ProxyProtocol::from_scheme(scheme).ok_or(RejectReason::BadScheme)?;
            (protocol, rest)
        }
        None => (fallback, token),
    };

    // Путь `/` после authority не нужен; учётные данные и хост находятся
    // до первого слэша.
    authority = authority.split('/').next().unwrap_or(authority).trim();
    if authority.is_empty() {
        return Err(RejectReason::BadHost);
    }

    let (userinfo, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, host_port)) => (Some(userinfo), host_port),
        None => (None, authority),
    };

    let mut username: Option<String> = None;
    let mut password: Option<String> = None;

    if let Some(userinfo) = userinfo {
        if let Some((user, pass)) = userinfo.split_once(':') {
            username = sanitize_credentials(user);
            password = sanitize_credentials(pass);
        } else {
            username = sanitize_credentials(userinfo);
        }
        if username.is_none() {
            return Err(RejectReason::BadHost);
        }
    }

    let (host, port) = split_authority(
        host_port,
        protocol.default_port(),
        had_scheme,
        &mut username,
        &mut password,
    )?;

    if host.is_empty() || host.len() > 253 {
        return Err(RejectReason::BadHost);
    }
    if port == 0 {
        return Err(RejectReason::BadPort);
    }

    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Err(RejectReason::BadHost);
    }

    match host.parse::<IpAddr>() {
        Ok(ip) => {
            if require_public && !is_public_ip(ip) {
                return Err(RejectReason::NonPublic);
            }
        }
        Err(_) => {
            // Имя хоста допустимо, но только правдоподобное: буквы, цифры,
            // дефис, точка. Одиночная метка почти всегда — мусорная строка.
            let valid = host.chars().all(|character: char| {
                character.is_ascii_alphanumeric() || character == '-' || character == '.'
            });
            if !valid || (!allow_single_label && !host.contains('.')) {
                return Err(RejectReason::BadHost);
            }
        }
    }

    Ok(Candidate {
        endpoint: ProxyEndpoint {
            host,
            port,
            username,
            password,
        },
        protocol,
    })
}

/// Разобрать authority. Поддерживает:
/// * `host:port`;
/// * `[2001:db8::1]:port`;
/// * `host:port:user:pass` и `host:port:user` (socks-формат).
///
/// Голый IPv6 без скобок отклоняется: последний сегмент неотличим от порта.
fn split_authority(
    authority: &str,
    default_port: u16,
    allow_default_port: bool,
    username: &mut Option<String>,
    password: &mut Option<String>,
) -> Result<(String, u16), RejectReason> {
    let authority = authority.trim();
    if authority.is_empty() {
        return Err(RejectReason::BadHost);
    }

    if let Some(stripped) = authority.strip_prefix('[') {
        let (host, tail) = stripped.split_once(']').ok_or(RejectReason::BadHost)?;
        if tail.is_empty() {
            return if allow_default_port {
                Ok((host.to_string(), default_port))
            } else {
                Err(RejectReason::BadPort)
            };
        }
        let port = tail
            .strip_prefix(':')
            .ok_or(RejectReason::BadPort)?
            .parse::<u16>()
            .map_err(|_| RejectReason::BadPort)?;
        return Ok((host.to_string(), port));
    }

    let parts: Vec<&str> = authority.split(':').collect();

    // `host:port:user:pass` — учётные данные без `@`. Встречается в старых
    // socks-листах; порт обязан быть числом.
    if parts.len() >= 3 {
        let port = parts[1].parse::<u16>().map_err(|_| RejectReason::BadPort)?;
        let host = parts[0].to_string();

        if username.is_none() && parts.len() >= 4 {
            // `host:port:user:pass` — явные учётные данные.
            *username = sanitize_credentials(parts[2]);
            *password = sanitize_credentials(parts[3]);
        } else if username.is_none() && parts.len() == 3 {
            // `host:port:user` (SOCKS4) или `host:port:CC` (страна). Двухбуквенный
            // верхний регистр — метаданные страны, не логин: иначе SOCKS5
            // попытается аутентифицироваться «US»/«DE» и прокси отвалится.
            let candidate = parts[2].trim();
            let country_like = candidate.len() == 2
                && candidate
                    .chars()
                    .all(|character: char| character.is_ascii_uppercase());
            if !country_like {
                *username = sanitize_credentials(candidate);
            }
        }
        return Ok((host, port));
    }

    let Some((host, port)) = authority.rsplit_once(':') else {
        // Схема без порта (`https://proxy.example`) использует порт по
        // умолчанию. Голый `host` из списка без порта — мусорная строка:
        // порт нельзя угадать.
        return if allow_default_port {
            Ok((authority.to_string(), default_port))
        } else {
            Err(RejectReason::BadPort)
        };
    };
    if host.contains(':') {
        // Ветка `parts.len() >= 3` уже отсеяла бы такой случай, но оставляем
        // явную защиту от голого IPv6.
        return Err(RejectReason::BadHost);
    }
    let port = port.parse::<u16>().map_err(|_| RejectReason::BadPort)?;
    Ok((host.to_string(), port))
}

fn sanitize_credentials(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 96 {
        return None;
    }
    if trimmed
        .chars()
        .any(|character: char| character.is_control())
    {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::model::Target;
    use super::*;

    fn parsed(line: &str, fallback: ProxyProtocol) -> Candidate {
        normalize_line(line, fallback).expect("line must parse")
    }

    #[test]
    fn parses_plain_host_port() {
        let candidate = parsed("1.2.3.4:8080", ProxyProtocol::Http);
        assert_eq!(candidate.endpoint.host, "1.2.3.4");
        assert_eq!(candidate.endpoint.port, 8080);
        assert_eq!(candidate.protocol, ProxyProtocol::Http);
    }

    #[test]
    fn explicit_scheme_beats_source_category() {
        let candidate = parsed("socks5://5.6.7.8:1080", ProxyProtocol::Http);
        assert_eq!(candidate.protocol, ProxyProtocol::Socks5);
        assert_eq!(candidate.endpoint.host, "5.6.7.8");
    }

    #[test]
    fn parses_userinfo_and_url_path() {
        let candidate = parsed("http://user:secret@9.9.9.9:3128/", ProxyProtocol::Https);
        assert_eq!(candidate.endpoint.username.as_deref(), Some("user"));
        assert_eq!(candidate.endpoint.password.as_deref(), Some("secret"));
        assert_eq!(candidate.endpoint.port, 3128);
    }

    #[test]
    fn parses_colon_form_credentials() {
        let candidate = parsed("9.9.9.8:8000:user:pass", ProxyProtocol::Socks5);
        assert_eq!(candidate.endpoint.username.as_deref(), Some("user"));
        assert_eq!(candidate.endpoint.password.as_deref(), Some("pass"));
    }

    #[test]
    fn does_not_treat_country_code_as_credentials() {
        let candidate = parsed("9.9.9.9:8080:US", ProxyProtocol::Http);
        assert_eq!(candidate.endpoint.username, None);
        assert_eq!(candidate.endpoint.password, None);
        assert_eq!(candidate.endpoint.port, 8080);
    }

    #[test]
    fn parses_socks4_user_only() {
        let candidate = parsed("9.9.9.7:9050:alice", ProxyProtocol::Socks4);
        assert_eq!(candidate.endpoint.username.as_deref(), Some("alice"));
        assert_eq!(candidate.endpoint.password, None);
    }

    #[test]
    fn scheme_without_port_uses_default() {
        let candidate = parsed("https://proxy.example", ProxyProtocol::Http);
        assert_eq!(candidate.endpoint.port, 443);
        let candidate = parsed("socks5://proxy.example", ProxyProtocol::Http);
        assert_eq!(candidate.endpoint.port, 1080);
    }

    #[test]
    fn bare_host_without_port_is_rejected() {
        assert_eq!(
            normalize_line("proxy.example", ProxyProtocol::Http),
            Err(RejectReason::BadPort)
        );
    }

    #[test]
    fn parses_ipv6_in_brackets() {
        let candidate = parsed("[2001:4860:4860::8888]:8080", ProxyProtocol::Socks5);
        assert_eq!(candidate.endpoint.host, "2001:4860:4860::8888");
        assert_eq!(candidate.endpoint.port, 8080);
    }

    #[test]
    fn strips_comments_and_columns() {
        let candidate = parsed("8.8.8.8:8080 # US proxy", ProxyProtocol::Http);
        assert_eq!(candidate.endpoint.host, "8.8.8.8");
        let candidate = parsed("8.8.4.4:9090|DE|elite", ProxyProtocol::Http);
        assert_eq!(candidate.endpoint.port, 9090);
    }

    #[test]
    fn rejects_html_json_and_not_found() {
        assert_eq!(
            normalize_line("<!DOCTYPE html>", ProxyProtocol::Http),
            Err(RejectReason::Markup)
        );
        assert_eq!(
            normalize_line("{\"error\":\"rate limit\"}", ProxyProtocol::Http),
            Err(RejectReason::Markup)
        );
        assert_eq!(
            normalize_line("404: Not Found", ProxyProtocol::Http),
            Err(RejectReason::Markup)
        );
    }

    #[test]
    fn rejects_private_and_loopback() {
        assert_eq!(
            normalize_line("127.0.0.1:8080", ProxyProtocol::Http),
            Err(RejectReason::NonPublic)
        );
        assert_eq!(
            normalize_line("192.168.1.10:8080", ProxyProtocol::Http),
            Err(RejectReason::NonPublic)
        );
        assert_eq!(
            normalize_line("10.0.0.1:8080", ProxyProtocol::Http),
            Err(RejectReason::NonPublic)
        );
    }

    #[test]
    fn rejects_bad_ports_and_hosts() {
        assert_eq!(
            normalize_line("1.2.3.4:99999", ProxyProtocol::Http),
            Err(RejectReason::BadPort)
        );
        assert_eq!(
            normalize_line("1.2.3.4", ProxyProtocol::Http),
            Err(RejectReason::BadPort)
        );
        assert_eq!(
            normalize_line("not a proxy", ProxyProtocol::Http),
            Err(RejectReason::BadPort)
        );
        assert_eq!(
            normalize_line("2001:db8::1:8080", ProxyProtocol::Http),
            Err(RejectReason::BadPort)
        );
    }

    #[test]
    fn external_proxy_allows_single_label_host() {
        let candidate = normalize_external("http://proxy:3128").expect("external proxy");
        assert_eq!(candidate.endpoint.host, "proxy");
        assert_eq!(candidate.endpoint.port, 3128);
    }

    #[test]
    fn accepts_reasonable_hostnames() {
        let candidate = parsed("proxy.example.com:3128", ProxyProtocol::Http);
        assert_eq!(candidate.endpoint.host, "proxy.example.com");
    }

    #[test]
    fn target_parsing() {
        let target = Target::parse("https://www.steamgriddb.com/api/v2/foo").expect("target");
        assert_eq!(target.host, "www.steamgriddb.com");
        assert_eq!(target.port, 443);

        let target = Target::parse("www.steamgriddb.com").expect("target");
        assert_eq!(target.port, 443);

        let target = Target::parse("http://example.com:8081/x").expect("target");
        assert_eq!(target.port, 8081);
        assert!(!target.is_local());

        assert!(Target::parse("nas:445").expect("target").is_local());
        assert!(Target::parse("nas.lan:80").expect("target").is_local());
        assert!(
            Target::parse("router.home.arpa:80")
                .expect("target")
                .is_local()
        );
    }
}
