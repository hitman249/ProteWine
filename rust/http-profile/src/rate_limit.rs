//! Ограничение частоты HTTP-запросов к одному домену.
//!
//! Провайдеры и анти-бот сервисы считают плотную пачку запросов к одному хосту
//! спамом и банят IP/домен. Поэтому у ProteWine единый на процесс лимитер:
//! старты запросов к одному домену разнесены минимум на `MIN_REQUEST_INTERVAL`,
//! а запросы к разным доменам идут параллельно и друг друга не ждут.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Минимальный интервал между стартами запросов к одному домену.
pub const MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(300);

/// После какого числа доменов карта очищается от устаревших записей.
const PRUNE_THRESHOLD: usize = 256;

/// Выделить домен из URL: без схемы, userinfo, порта и в нижнем регистре.
/// `None` для относительных/некорректных URL — их нечего ограничивать.
fn host_from_url(url: &str) -> Option<String> {
    let (_, rest) = url.trim().split_once("://")?;
    let authority: &str = rest.split(['/', '?', '#']).next()?;
    let hostport: &str = match authority.rsplit_once('@') {
        Some((_, host)) => host,
        None => authority,
    };
    let host: &str = if let Some(bracketed) = hostport.strip_prefix('[') {
        let (host, _) = bracketed.split_once(']')?;
        host
    } else {
        hostport.split(':').next().unwrap_or(hostport)
    };
    let host: String = host.trim().trim_end_matches('.').to_ascii_lowercase();

    (!host.is_empty()).then_some(host)
}

/// Хранилище ближайших разрешённых моментов запроса по доменам.
struct RateLimiter {
    slots: Mutex<HashMap<String, Instant>>,
}

/// Зарезервировать ближайший допустимый старт запроса к домену и вернуть,
/// сколько должен подождать вызывающий поток. Резерв под мьютексом, сон —
/// уже после его освобождения, поэтому один домен не блокирует другие.
fn reserve_slot(slots: &mut HashMap<String, Instant>, host: &str, now: Instant) -> Duration {
    if slots.len() > PRUNE_THRESHOLD
        && let Some(expired_before) = now.checked_sub(MIN_REQUEST_INTERVAL)
    {
        slots.retain(|_, slot| *slot > expired_before);
    }

    let slot: Instant = slots
        .get(host)
        .copied()
        .filter(|slot| *slot > now)
        .unwrap_or(now);
    slots.insert(host.to_string(), slot + MIN_REQUEST_INTERVAL);
    slot.saturating_duration_since(now)
}

impl RateLimiter {
    fn new() -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
        }
    }

    fn reserve(&self, host: &str) -> Duration {
        let mut slots: MutexGuard<'_, HashMap<String, Instant>> = self
            .slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Метка времени снимается под мьютексом: иначе поток, задержанный
        // до захвата, резервировал бы слот в прошлом и обходил интервал.
        let now: Instant = Instant::now();
        reserve_slot(&mut slots, host, now)
    }
}

fn limiter() -> &'static RateLimiter {
    static LIMITER: OnceLock<RateLimiter> = OnceLock::new();
    LIMITER.get_or_init(RateLimiter::new)
}

/// Выдержать паузу перед новым HTTP-запросом к домену из URL.
/// Вызывать непосредственно перед отправкой запроса (до `.call()`/`send_bytes`).
pub fn throttle_url(url: &str) {
    let Some(host) = host_from_url(url) else {
        return;
    };
    throttle_host(&host);
}

/// То же для готового имени хоста (например, WebSocket-CM Steam).
pub fn throttle_host(host: &str) {
    let host: String = host
        .trim()
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        return;
    }

    let wait: Duration = limiter().reserve(&host);
    if !wait.is_zero() {
        std::thread::sleep(wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_host_from_urls() {
        assert_eq!(
            host_from_url("https://Example.COM:443/a?b#c"),
            Some("example.com".to_string())
        );
        assert_eq!(
            host_from_url("http://user:pass@cdn.example.com/x"),
            Some("cdn.example.com".to_string())
        );
        assert_eq!(
            host_from_url("https://[::1]:8080/x"),
            Some("::1".to_string())
        );
        assert_eq!(
            host_from_url("https://raw.githubusercontent.com./a"),
            Some("raw.githubusercontent.com".to_string())
        );
        assert_eq!(host_from_url("https:///a"), None);
        assert_eq!(host_from_url("/relative/path"), None);
    }

    #[test]
    fn same_host_requests_are_spaced() {
        let mut slots: HashMap<String, Instant> = HashMap::new();
        let now = Instant::now();

        assert_eq!(reserve_slot(&mut slots, "example.com", now), Duration::ZERO);
        assert_eq!(
            reserve_slot(&mut slots, "example.com", now),
            MIN_REQUEST_INTERVAL
        );
        assert_eq!(
            reserve_slot(&mut slots, "example.com", now),
            MIN_REQUEST_INTERVAL * 2
        );
        // Другой домен не ждёт очередь первого.
        assert_eq!(
            reserve_slot(&mut slots, "cdn.example.com", now),
            Duration::ZERO
        );

        let later = now + Duration::from_millis(450);
        assert_eq!(
            reserve_slot(&mut slots, "example.com", later),
            Duration::from_millis(450)
        );

        let after_pause = now + Duration::from_secs(2);
        assert_eq!(
            reserve_slot(&mut slots, "example.com", after_pause),
            Duration::ZERO
        );
    }

    #[test]
    fn throttle_url_waits_between_same_domain_requests() {
        let started = Instant::now();
        throttle_url("https://throttle-test.invalid/first");
        throttle_url("https://throttle-test.invalid/second");
        assert!(started.elapsed() >= MIN_REQUEST_INTERVAL);
    }
}
