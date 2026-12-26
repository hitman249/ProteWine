//! Ленивая загрузка списков прокси.
//!
//! Требования к источнику:
//! * читать поток построчно и отдавать строки сканеру сразу, не дожидаясь
//!   конца файла (lazy load);
//! * не устраивать GitHub шторм: один источник за раз, пауза между ними,
//!   успешный ответ кешируется на диске;
//! * если ссылка умерла или вместо текста пришёл HTML/JSON — не валить весь
//!   поиск, а пропустить источник (и по возможности взять старый кеш).

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use http_profile::{agent_builder, throttle_url};
use serde::{Deserialize, Serialize};
use ureq::Proxy;

use crate::proxy::{self, Route};

use super::model::ProxyProtocol;
use super::normalize::looks_like_markup;

/// Один источник списка. `protocol` — протокол по умолчанию для строк без
/// явной схемы.
#[derive(Debug, Clone, Copy)]
pub struct ProxySource {
    pub protocol: ProxyProtocol,
    pub url: &'static str,
}

/// Полный набор источников из ТЗ. Порядок внутри протокола — порядок обхода.
pub const SOURCES: &[ProxySource] = &[
    // ── HTTPS ─────────────────────────────────────────────────────────
    // Порядок внутри протокола — по живому прогону: proxifly отдаёт явные
    // TLS-прокси с рабочим CONNECT, остальные списки чаще содержат мёртвые
    // или плоские HTTP-адреса. Приоритет протоколов (HTTPS → … → SOCKS4)
    // от этого не меняется.
    ProxySource {
        protocol: ProxyProtocol::Https,
        url: "https://raw.githubusercontent.com/proxifly/free-proxy-list/refs/heads/main/proxies/protocols/https/data.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Https,
        url: "https://raw.githubusercontent.com/ErcinDedeoglu/proxies/refs/heads/main/proxies/https.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Https,
        url: "https://raw.githubusercontent.com/noctiro/getproxy/refs/heads/main/file/https.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Https,
        url: "https://raw.githubusercontent.com/officialputuid/KangProxy/refs/heads/main/https/https.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Https,
        url: "https://raw.githubusercontent.com/roosterkid/openproxylist/refs/heads/main/HTTPS_RAW.txt",
    },
    // ── HTTP ──────────────────────────────────────────────────────────
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/noctiro/getproxy/refs/heads/main/file/http.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/Anonym0usWork1221/Free-Proxies/refs/heads/main/proxy_files/http_proxies.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/ErcinDedeoglu/proxies/refs/heads/main/proxies/http.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/ProxyScraper/ProxyScraper/refs/heads/main/http.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/TheSpeedX/PROXY-List/refs/heads/master/http.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/TuanMinPay/live-proxy/refs/heads/master/http.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/elliottophellia/proxylist/refs/heads/master/results/http/global/http_checked.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/monosans/proxy-list/refs/heads/main/proxies/http.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/officialputuid/KangProxy/refs/heads/main/http/http.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Http,
        url: "https://raw.githubusercontent.com/proxifly/free-proxy-list/refs/heads/main/proxies/protocols/http/data.txt",
    },
    // ── SOCKS5 ────────────────────────────────────────────────────────
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/noctiro/getproxy/refs/heads/main/file/socks5.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/ErcinDedeoglu/proxies/refs/heads/main/proxies/socks5.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/Anonym0usWork1221/Free-Proxies/refs/heads/main/proxy_files/socks5_proxies.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/ProxyScraper/ProxyScraper/refs/heads/main/socks5.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/TheSpeedX/PROXY-List/refs/heads/master/socks5.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/TuanMinPay/live-proxy/refs/heads/master/socks5.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/elliottophellia/proxylist/refs/heads/master/results/socks5/global/socks5_checked.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/hookzof/socks5_list/refs/heads/master/proxy.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/monosans/proxy-list/refs/heads/main/proxies/socks5.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/officialputuid/KangProxy/refs/heads/main/socks5/socks5.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/proxifly/free-proxy-list/refs/heads/main/proxies/protocols/socks5/data.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks5,
        url: "https://raw.githubusercontent.com/roosterkid/openproxylist/refs/heads/main/SOCKS5_RAW.txt",
    },
    // ── SOCKS4 ────────────────────────────────────────────────────────
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/noctiro/getproxy/refs/heads/main/file/socks4.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/ErcinDedeoglu/proxies/refs/heads/main/proxies/socks4.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/Anonym0usWork1221/Free-Proxies/refs/heads/main/proxy_files/socks4_proxies.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/ProxyScraper/ProxyScraper/refs/heads/main/socks4.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/TheSpeedX/PROXY-List/refs/heads/master/socks4.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/TuanMinPay/live-proxy/refs/heads/master/socks4.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/elliottophellia/proxylist/refs/heads/master/results/socks4/global/socks4_checked.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/monosans/proxy-list/refs/heads/main/proxies/socks4.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/officialputuid/KangProxy/refs/heads/main/socks4/socks4.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/proxifly/free-proxy-list/refs/heads/main/proxies/protocols/socks4/data.txt",
    },
    ProxySource {
        protocol: ProxyProtocol::Socks4,
        url: "https://raw.githubusercontent.com/roosterkid/openproxylist/refs/heads/main/SOCKS4_RAW.txt",
    },
];

/// Сколько ждать между запросами к GitHub. Один источник за раз — уже
/// защита от бана; пауза убирает «пачку» даже при быстрых источниках.
pub const SOURCE_GAP: Duration = Duration::from_millis(350);
/// Сколько успешный список живёт без перезагрузки.
pub const DEFAULT_LIST_TTL: Duration = Duration::from_secs(12 * 60 * 60);
/// Повторная попытка к недавно умершей ссылке — не чаще этого интервала.
pub const FAILED_SOURCE_RETRY: Duration = Duration::from_secs(2 * 60 * 60);

const MAX_SOURCE_BYTES: u64 = 24 * 1024 * 1024;
const MAX_SOURCE_LINES: u64 = 500_000;
const MAX_CACHED_LINES: usize = 400_000;
const MAX_LINE_BYTES: usize = 4096;

/// Откуда получены строки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheState {
    Network,
    FreshCache,
    StaleCache,
    Skipped,
}

#[derive(Debug, Clone)]
pub struct SourceReport {
    pub url: &'static str,
    pub protocol: ProxyProtocol,
    pub lines: u64,
    pub accepted: u64,
    pub markup_rejected: u64,
    pub bytes: u64,
    pub cache: CacheState,
    /// Был ли реальный запрос к GitHub (а не чтение кеша).
    pub network_attempted: bool,
    /// Сетевой путь до источника недоступен и напрямую, и через прокси.
    /// Все источники лежат на одном хосте, поэтому сканер прекращает
    /// чтение остальных списков в этом проходе.
    pub transport_failed: bool,
    /// Чтение оборвано из-за достигнутого порога: кешировать огрызок
    /// списка нельзя, иначе следующие 12 часов будем читать только его.
    pub stopped: bool,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceMeta {
    fetched_at: u64,
    ok: bool,
    lines: u64,
    /// URL, которому принадлежит кеш: порядок источников может меняться,
    /// индекс сам по себе не гарантирует тот же список.
    url: String,
}

pub struct ListCache {
    dir: PathBuf,
    ttl: Duration,
}

impl ListCache {
    pub fn new(dir: impl AsRef<Path>, ttl: Duration) -> Self {
        let dir = dir.as_ref().join("lists");
        let _ = fs::create_dir_all(&dir);
        Self { dir, ttl }
    }

    fn lines_path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("source-{index}.txt"))
    }

    fn meta_path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("source-{index}.json"))
    }

    fn meta(&self, index: usize, url: &str) -> Option<SourceMeta> {
        let text = fs::read_to_string(self.meta_path(index)).ok()?;
        let meta: SourceMeta = serde_json::from_str(&text).ok()?;
        (meta.url == url).then_some(meta)
    }

    fn age(&self, meta: &SourceMeta) -> Duration {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Duration::from_secs(now.saturating_sub(meta.fetched_at))
    }

    fn read_lines(&self, index: usize) -> Option<Vec<String>> {
        let text = fs::read_to_string(self.lines_path(index)).ok()?;
        Some(text.lines().map(|line: &str| line.to_string()).collect())
    }

    /// Пометить источник как неудачный, не перетирая старые строки:
    /// следующий запуск возьмёт их как stale cache и не будет долбить
    /// мёртвую ссылку каждый час.
    fn mark_failed(&self, index: usize, url: &str) {
        let existing = self.meta(index, url);
        let lines = existing
            .as_ref()
            .map(|meta: &SourceMeta| meta.lines)
            .unwrap_or(0);
        if existing.is_none() {
            // Тело в файле принадлежит другому URL (источники переставлены).
            // Оставлять его нельзя: stale() поверит новой мете и отдаст чужие
            // строки. Чистим тело, мета ниже привяжет индекс к новому URL.
            let _ = fs::write(self.lines_path(index), "");
        }
        let meta = SourceMeta {
            fetched_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            ok: false,
            lines,
            url: url.to_string(),
        };
        if let Ok(text) = serde_json::to_string(&meta) {
            let _ = fs::write(self.meta_path(index), text);
        }
    }

    fn write_lines(&self, index: usize, url: &str, lines: &[String], ok: bool) {
        let _ = fs::create_dir_all(&self.dir);
        let body = lines.join("\n");
        let _ = fs::write(self.lines_path(index), body);
        let meta = SourceMeta {
            fetched_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            ok,
            lines: lines.len() as u64,
            url: url.to_string(),
        };
        if let Ok(text) = serde_json::to_string(&meta) {
            let _ = fs::write(self.meta_path(index), text);
        }
    }

    /// Свежий успешный кеш. `None`, если кеша нет, он старый или помечен
    /// как неудачный.
    fn fresh(&self, index: usize, url: &str) -> Option<Vec<String>> {
        let meta = self.meta(index, url)?;
        if !meta.ok || self.age(&meta) > self.ttl {
            return None;
        }
        self.read_lines(index)
    }

    /// Любой кеш этого URL, включая старый и помеченный неудачным: последний
    /// шанс, когда источник умер. Кеш другого URL по тому же индексу не
    /// подходит — порядок источников может измениться.
    fn stale(&self, index: usize, url: &str) -> Option<Vec<String>> {
        self.meta(index, url)?;
        self.read_lines(index)
    }

    fn recent_failure(&self, index: usize, url: &str) -> bool {
        let Some(meta) = self.meta(index, url) else {
            return false;
        };
        !meta.ok && self.age(&meta) < FAILED_SOURCE_RETRY
    }

    /// Можно ли пережить недавнюю неудачу источника старым кешем.
    /// Пустой кеш (первый сбой без строк) не повод два часа вообще не
    /// пытаться скачать список: иначе сканер завершается за 0.0 s с нулём
    /// кандидатов и не восстанавливается до истечения окна повтора.
    fn skip_network(&self, index: usize, url: &str) -> Option<Vec<String>> {
        if !self.recent_failure(index, url) {
            return None;
        }
        self.stale(index, url)
            .filter(|lines: &Vec<String>| !lines.is_empty())
    }
}

/// Решение callback по строке источника.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineAction {
    /// Строка стала кандидатом.
    Accepted,
    /// Строка не подошла или кандидат уже известен.
    Rejected,
    /// Сканирование уже остановлено: дальше читать список незачем.
    Stop,
}

/// Загрузить один источник. Строки отдаются в `on_line`; `Stop` обрывает
/// чтение на текущей строке, не вычитывая весь список до конца.
///
/// Успешный ответ пишется в кеш. При сетевой ошибке используется старый кеш,
/// чтобы пережить временную недоступность GitHub.
pub fn load_source<F>(cache: &ListCache, index: usize, mut on_line: F) -> SourceReport
where
    F: FnMut(&str) -> LineAction,
{
    let source = SOURCES[index];
    let mut report = SourceReport {
        url: source.url,
        protocol: source.protocol,
        lines: 0,
        accepted: 0,
        markup_rejected: 0,
        bytes: 0,
        cache: CacheState::Skipped,
        network_attempted: false,
        transport_failed: false,
        stopped: false,
        error: None,
    };

    if let Some(lines) = cache.fresh(index, source.url) {
        emit_lines(&mut on_line, &lines, &mut report, CacheState::FreshCache);
        return report;
    }

    if let Some(lines) = cache.skip_network(index, source.url) {
        emit_lines(&mut on_line, &lines, &mut report, CacheState::StaleCache);
        report.error = Some("source recently failed; stale cache used".to_string());
        return report;
    }

    report.network_attempted = true;
    match fetch_stream(&source, &mut on_line, &mut report) {
        Ok(lines) => {
            if report.accepted > 0 && !report.stopped {
                cache.write_lines(index, source.url, &lines, true);
            } else if report.stopped {
                // Огрызок списка не кешируем: полный источник понадобится
                // следующему сканированию.
            } else {
                // Тело прочитано, но ни одной прокси-строки: смена формата
                // или текст ошибки с кодом 200. Старые строки не перетираем,
                // помечаем источник неудачным и берём их как stale cache.
                cache.mark_failed(index, source.url);
            }
            report.cache = CacheState::Network;
            report
        }
        Err(error) => {
            report.error = Some(error);
            let usable_stale = cache
                .stale(index, source.url)
                .filter(|lines: &Vec<String>| !lines.is_empty());
            if let Some(lines) = usable_stale {
                // Строки из сети уже могли попасть в callback до обрыва.
                // Кеш — отдельный источник, поэтому отдаём его целиком.
                report.lines = 0;
                report.accepted = 0;
                report.markup_rejected = 0;
                emit_lines(&mut on_line, &lines, &mut report, CacheState::StaleCache);
                if let Some(message) = &mut report.error {
                    *message = format!("{message}; stale cache used");
                }
                cache.mark_failed(index, source.url);
            } else {
                report.cache = CacheState::Skipped;
                cache.write_lines(index, source.url, &[], false);
            }
            report
        }
    }
}

fn emit_lines<F>(on_line: &mut F, lines: &[String], report: &mut SourceReport, state: CacheState)
where
    F: FnMut(&str) -> LineAction,
{
    report.cache = state;
    for line in lines {
        report.lines += 1;
        match on_line(line) {
            LineAction::Accepted => report.accepted += 1,
            LineAction::Rejected => {}
            LineAction::Stop => {
                report.stopped = true;
                break;
            }
        }
    }
}

/// Прямой запрос к источнику похож на провайдерский фильтр: транспортный
/// сбой (DNS/TCP/TLS) или HTTP-код фильтра, а не 404/ошибка формата.
fn source_blocked(error: &str) -> bool {
    proxy::classify_transport_error(error)
        || ["HTTP 403", "HTTP 407", "HTTP 451"]
            .iter()
            .any(|marker: &&str| error.contains(*marker))
}

/// Потоковое чтение. Первая значимая строка проверяется на HTML/JSON,
/// потому что мёртвые ссылки GitHub часто отдают `404: Not Found` или
/// страницу ошибки с кодом 200.
///
/// Все источники лежат на `raw.githubusercontent.com`. Если прямой запрос
/// упал по транспорту (DNS timeout/DPI) и домен ещё не был в чёрном списке,
/// помечаем его проблемным и один раз пробуем локальный SOCKS: пул мог уже
/// знать рабочие upstream'ы (например, из кеша прошлой сессии), даже если
/// сканер их ещё не проверял для этого хоста.
fn fetch_stream<F>(
    source: &ProxySource,
    on_line: &mut F,
    report: &mut SourceReport,
) -> Result<Vec<String>, String>
where
    F: FnMut(&str) -> LineAction,
{
    let via_proxy =
        proxy::route_for_url(source.url) == Route::Proxy && proxy::local_socks_url().is_some();
    if via_proxy {
        let result = fetch_stream_once(source, on_line, report, true);
        if let Err(error) = &result {
            report.transport_failed = proxy::classify_transport_error(error);
        }
        return result;
    }

    match fetch_stream_once(source, on_line, report, false) {
        Ok(lines) => Ok(lines),
        Err(error) => {
            if report.bytes > 0 || !source_blocked(&error) {
                return Err(error);
            }
            if proxy::local_socks_url().is_none() {
                report.transport_failed = true;
                return Err(error);
            }
            // Прямой путь к GitHub недоступен: локальный SOCKS должен вести
            // запрос через пул, а не повторять тот же прямой DNS-timeout.
            proxy::confirm_blocked(source.url);
            match fetch_stream_once(source, on_line, report, true) {
                Ok(lines) => Ok(lines),
                Err(proxy_error) => {
                    // HTTP-статус или HTML от прокси означает, что сеть до
                    // источника есть; фатальный по транспорту отказ — нет.
                    report.transport_failed = proxy::classify_transport_error(&proxy_error);
                    Err(format!("{error}; proxy retry: {proxy_error}"))
                }
            }
        }
    }
}

fn fetch_stream_once<F>(
    source: &ProxySource,
    on_line: &mut F,
    report: &mut SourceReport,
    via_proxy: bool,
) -> Result<Vec<String>, String>
where
    F: FnMut(&str) -> LineAction,
{
    let mut builder = agent_builder().timeout_read(Duration::from_secs(20));
    if via_proxy {
        let local =
            proxy::local_socks_url().ok_or_else(|| "local SOCKS5 is not running".to_string())?;
        let proxy =
            Proxy::new(&local).map_err(|error| format!("bad local proxy url {local}: {error}"))?;
        // Локальный SOCKS сначала пробует прямого клиента и перебирает пул:
        // короткий connect-таймаут оборвал бы такой туннель до ответа.
        builder = builder
            .timeout_connect(Duration::from_secs(25))
            .proxy(proxy);
    } else {
        builder = builder.timeout_connect(Duration::from_secs(10));
    }

    let agent = builder.build();

    // Все списки в основном лежат на одном хосте: лимит по домену не даёт
    // устроить GitHub шторм даже при обходе без SOURCE_GAP.
    throttle_url(source.url);
    let response = match agent.get(source.url).call() {
        Ok(response) => response,
        Err(ureq::Error::Status(code, _)) => {
            return Err(format!("HTTP {code}"));
        }
        Err(error) => return Err(format!("{error}")),
    };

    let started = Instant::now();
    let mut reader = BufReader::with_capacity(64 * 1024, response.into_reader());
    let mut cached: Vec<String> = Vec::new();
    let mut line = Vec::with_capacity(256);
    let mut checked = false;

    loop {
        line.clear();
        let read = reader
            .read_until(b'\n', &mut line)
            .map_err(|error| format!("read failed: {error}"))?;
        if read == 0 {
            break;
        }

        report.bytes += read as u64;
        if report.bytes > MAX_SOURCE_BYTES {
            return Err(format!("source body exceeds {} bytes", MAX_SOURCE_BYTES));
        }
        if started.elapsed() > Duration::from_secs(45) {
            return Err("source read exceeded 45 s".to_string());
        }

        if line.len() > MAX_LINE_BYTES {
            // Длинная строка почти наверняка не прокси; не режем поток.
            continue;
        }

        let text = String::from_utf8_lossy(&line)
            .trim_end_matches(['\r', '\n'])
            .trim_start_matches('\u{feff}')
            .trim()
            .to_string();

        if !checked {
            if text.is_empty() || text.starts_with('#') {
                continue;
            }
            checked = true;
            if looks_like_markup(&text) {
                report.markup_rejected += 1;
                return Err(format!("markup response: {}", truncate(&text, 80)));
            }
        }

        report.lines += 1;
        if report.lines > MAX_SOURCE_LINES {
            return Err(format!("source exceeds {MAX_SOURCE_LINES} lines"));
        }

        if cached.len() < MAX_CACHED_LINES {
            cached.push(text.clone());
        }

        match on_line(&text) {
            LineAction::Accepted => report.accepted += 1,
            LineAction::Rejected => {}
            LineAction::Stop => {
                report.stopped = true;
                return Ok(cached);
            }
        }
    }

    Ok(cached)
}

fn truncate(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_string();
    }
    value.chars().take(limit).collect()
}

/// Источники конкретного протокола с их глобальными индексами (индекс нужен
/// для файла кеша).
pub fn sources_for(
    protocol: ProxyProtocol,
) -> impl Iterator<Item = (usize, ProxySource)> + 'static {
    SOURCES
        .iter()
        .copied()
        .enumerate()
        .filter(move |(_, source): &(usize, ProxySource)| source.protocol == protocol)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cache_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("pw-sources-{name}-{}", std::process::id()))
    }

    #[test]
    fn stale_cache_keeps_lines_and_rejects_other_url() {
        let dir = temp_cache_dir("stale");
        let _ = fs::remove_dir_all(&dir);
        let cache = ListCache::new(dir.clone(), Duration::from_secs(12 * 3600));
        cache.write_lines(
            0,
            "https://a.example/list",
            &["1.2.3.4:8080".to_string()],
            true,
        );
        assert!(cache.fresh(0, "https://a.example/list").is_some());
        assert!(cache.stale(0, "https://a.example/list").is_some());

        cache.mark_failed(0, "https://a.example/list");
        assert!(cache.fresh(0, "https://a.example/list").is_none());
        assert!(cache.stale(0, "https://a.example/list").is_some());
        assert!(cache.stale(0, "https://b.example/list").is_none());

        // Источник переставлен: старые строки того же индекса не должны
        // привязаться к новому URL.
        cache.mark_failed(0, "https://b.example/list");
        assert!(
            cache
                .stale(0, "https://b.example/list")
                .is_some_and(|lines| lines.is_empty())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocked_source_errors_include_filter_statuses() {
        assert!(source_blocked("dns timeout"));
        assert!(source_blocked("HTTP 403"));
        assert!(!source_blocked("HTTP 404"));
        assert!(!source_blocked("markup response: <html>"));
    }

    #[test]
    fn empty_failed_cache_does_not_skip_network() {
        let dir = temp_cache_dir("empty");
        let _ = fs::remove_dir_all(&dir);
        let cache = ListCache::new(dir.clone(), Duration::from_secs(12 * 3600));
        let url = SOURCES[0].url;

        // Первый сбой без строк: кеш помечен failed и пуст.
        cache.write_lines(0, url, &[], false);
        assert!(cache.recent_failure(0, url));
        assert!(cache.stale(0, url).is_some());
        assert!(
            cache.skip_network(0, url).is_none(),
            "пустой stale-кеш не должен блокировать сетевую попытку"
        );

        // Непустой stale-кеш по-прежнему переживает окно повтора.
        cache.write_lines(0, url, &["1.2.3.4:8080".to_string()], false);
        let lines = cache.skip_network(0, url).expect("usable stale cache");
        assert_eq!(lines, vec!["1.2.3.4:8080".to_string()]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sources_cover_all_protocols_in_priority_order() {
        let mut last: Option<ProxyProtocol> = None;
        for source in SOURCES {
            if let Some(previous) = last {
                assert!(
                    previous <= source.protocol,
                    "sources must be grouped by protocol priority"
                );
            }
            last = Some(source.protocol);
        }
        for protocol in ProxyProtocol::PRIORITY {
            assert!(
                sources_for(protocol).count() > 0,
                "no sources for {protocol}"
            );
        }
    }
}
