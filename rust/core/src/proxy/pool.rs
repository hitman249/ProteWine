//! Пул рабочих прокси: ранжирование, балансировка, отвал и кеш на диске.
//!
//! Выбор прокси для нового клиентского соединения — «наименее загруженный
//! среди самых быстрых»: `latency + active * penalty`. Это даёт
//! балансировку по соединениям, а не по байтам: один TCP-туннель всё равно
//! идёт через один прокси, но параллельные скачивания расходятся по разным.
//!
//! Отвал обрабатывается счётчиком ошибок с экспоненциальной паузой. После
//! нескольких ошибок прокси исключается, и сервис запускает доскан.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::model::{Candidate, ProxyEndpoint, ProxyProtocol, WorkingProxy};

/// Штраф за одно активное соединение при выборе прокси. Должен быть больше
/// типичного разброса задержек: иначе самый быстрый прокси забирает все
/// соединения и балансировки нет.
const LOAD_PENALTY_MS: u64 = 600;
/// Сколько прокси храним всего: рабочий запас + редкие медленные.
const MAX_ENTRIES: usize = 256;
/// Сколько доменов помним на одну точку.
const MAX_DOMAINS_PER_ENTRY: usize = 32;
/// После стольких ошибок подряд прокси считается мёртвым.
const DEAD_AFTER_FAILURES: u32 = 8;
/// Не чаще этого пишем пул на диск.
const SAVE_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
struct Entry {
    id: u64,
    endpoint: ProxyEndpoint,
    protocol: ProxyProtocol,
    latency_ms: u64,
    active: usize,
    failures: u32,
    cooldown_until: Option<Instant>,
    dead: bool,
    external: bool,
    domains: HashSet<String>,
}

impl Entry {
    fn available(&self, now: Instant) -> bool {
        !self.dead && self.cooldown_until.is_none_or(|until| until <= now)
    }

    fn score(&self) -> u64 {
        self.latency_ms
            .saturating_add(self.active as u64 * LOAD_PENALTY_MS)
            .saturating_add(self.failures as u64 * 500)
    }

    /// Отвал точки: экспоненциальная пауза, после `DEAD_AFTER_FAILURES` — мёртв.
    fn fail(&mut self, now: Instant) {
        self.failures = self.failures.saturating_add(1);
        if self.failures >= DEAD_AFTER_FAILURES {
            self.dead = true;
        } else {
            let seconds = 1u64 << self.failures.min(5);
            self.cooldown_until = Some(now + Duration::from_secs(seconds));
        }
    }
}

struct PoolInner {
    entries: Vec<Entry>,
    next_id: u64,
}

pub struct ProxyPool {
    inner: Mutex<PoolInner>,
    path: Option<PathBuf>,
    last_save: Mutex<Instant>,
}

impl ProxyPool {
    pub fn new(path: Option<PathBuf>) -> Arc<Self> {
        let pool = Arc::new(Self {
            inner: Mutex::new(PoolInner {
                entries: Vec::new(),
                next_id: 0,
            }),
            path,
            last_save: Mutex::new(Instant::now() - SAVE_INTERVAL),
        });
        pool.load();
        pool
    }

    /// Сколько точек проверено именно для этого домена.
    pub fn verified_count(&self, domain: &str) -> usize {
        let domain = normalize_domain(domain);
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter(|entry: &&Entry| !entry.dead && entry.domains.contains(&domain))
            .count()
    }

    /// Сколько точек доступно прямо сейчас (не в паузе и не мертвы).
    pub fn available_count(&self, domain: &str) -> usize {
        let domain = normalize_domain(domain);
        let now = Instant::now();
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter(|entry: &&Entry| entry.available(now) && entry.domains.contains(&domain))
            .count()
    }

    pub fn total(&self) -> usize {
        self.inner.lock().unwrap().entries.len()
    }

    pub fn external_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .any(|entry: &Entry| entry.external && !entry.dead)
    }

    /// Точки, уже лежащие в пуле (в том числе из кеша прошлой сессии).
    /// Сканер обязан проверять их для нового домена: иначе при недоступных
    /// списках GitHub кеш пула простаивал бы, а скан завершался за 0.0 s.
    pub fn cached_candidates(&self) -> Vec<Candidate> {
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter(|entry: &&Entry| !entry.dead)
            .map(|entry: &Entry| Candidate {
                endpoint: entry.endpoint.clone(),
                protocol: entry.protocol,
            })
            .collect()
    }

    /// Точка уже проверена именно для этого домена (или принята как
    /// пользовательский upstream). Проверка для другого домена не считается:
    /// прокси, работающий с Site A, может не достать Site B — его надо
    /// пробовать заново.
    pub fn already_verified(&self, endpoint: &ProxyEndpoint, domain: &str) -> bool {
        let domain = normalize_domain(domain);
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .any(|entry: &Entry| {
                same_endpoint(&entry.endpoint, endpoint)
                    && (entry.external || (!entry.dead && entry.domains.contains(&domain)))
            })
    }

    /// Выбрать прокси для нового соединения. `None` — пул пуст или всё в паузе.
    pub fn select(self: &Arc<Self>, domain: &str) -> Option<Lease> {
        let domain = normalize_domain(domain);
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();

        let mut preferred: Vec<usize> = Vec::new();
        let mut fallback: Vec<usize> = Vec::new();
        for (index, entry) in inner.entries.iter().enumerate() {
            if !entry.available(now) {
                continue;
            }
            if entry.domains.contains(&domain) {
                preferred.push(index);
            } else {
                fallback.push(index);
            }
        }

        let candidates = if preferred.is_empty() {
            fallback
        } else {
            preferred
        };
        let chosen = candidates
            .into_iter()
            .min_by_key(|index: &usize| inner.entries[*index].score())?;

        inner.entries[chosen].active += 1;
        let id = inner.entries[chosen].id;
        Some(Lease {
            pool: self.clone(),
            id,
            domain,
        })
    }

    /// Добавить проверенную точку. `true` — точка новая или обновила статистику.
    pub fn add_working(&self, proxy: &WorkingProxy, domain: &str) -> bool {
        let domain = normalize_domain(domain);
        let mut inner = self.inner.lock().unwrap();

        if let Some(entry) = inner
            .entries
            .iter_mut()
            .find(|entry: &&mut Entry| same_endpoint(&entry.endpoint, &proxy.endpoint))
        {
            let sample = proxy.latency.as_millis() as u64;
            entry.protocol = proxy.protocol;
            entry.latency_ms = (entry.latency_ms * 3 + sample) / 4;
            entry.failures = 0;
            entry.cooldown_until = None;
            entry.dead = false;
            add_domain(&mut entry.domains, &domain);
            drop(inner);
            self.save_if_due();
            return true;
        }

        inner.next_id += 1;
        let id = inner.next_id;
        let mut domains = HashSet::new();
        add_domain(&mut domains, &domain);
        inner.entries.push(Entry {
            id,
            endpoint: proxy.endpoint.clone(),
            protocol: proxy.protocol,
            latency_ms: proxy.latency.as_millis() as u64,
            active: 0,
            failures: 0,
            cooldown_until: None,
            dead: false,
            external: false,
            domains,
        });
        prune(&mut inner.entries, Some(&domain));
        drop(inner);
        self.save_if_due();
        true
    }

    /// Отметить отказ проверки уже известной в пуле точки. Кандидаты из
    /// свежих списков в пуле отсутствуют — для них это no-op.
    pub fn note_failure(&self, endpoint: &ProxyEndpoint) {
        let mut inner = self.inner.lock().unwrap();
        let now = Instant::now();
        let mut changed = false;
        if let Some(entry) = inner
            .entries
            .iter_mut()
            .find(|entry: &&mut Entry| same_endpoint(&entry.endpoint, endpoint))
        {
            entry.fail(now);
            changed = true;
        }
        drop(inner);
        if changed {
            self.save_if_due();
        }
    }

    /// Принять пользовательский ALL_PROXY как единственный upstream.
    pub fn add_external(
        &self,
        endpoint: &ProxyEndpoint,
        protocol: ProxyProtocol,
        domain: &str,
    ) -> bool {
        let domain = normalize_domain(domain);
        let mut inner = self.inner.lock().unwrap();
        if let Some(entry) = inner
            .entries
            .iter_mut()
            .find(|entry: &&mut Entry| same_endpoint(&entry.endpoint, endpoint))
        {
            entry.protocol = protocol;
            entry.external = true;
            entry.dead = false;
            entry.failures = 0;
            entry.cooldown_until = None;
            add_domain(&mut entry.domains, &domain);
            drop(inner);
            self.save_if_due();
            return true;
        }

        inner.next_id += 1;
        let id = inner.next_id;
        let mut domains = HashSet::new();
        add_domain(&mut domains, &domain);
        inner.entries.push(Entry {
            id,
            endpoint: endpoint.clone(),
            protocol,
            latency_ms: 0,
            active: 0,
            failures: 0,
            cooldown_until: None,
            dead: false,
            external: true,
            domains,
        });
        drop(inner);
        self.save_if_due();
        true
    }

    /// Записать пул без ожидания интервала.
    pub fn flush(&self) {
        self.save();
    }

    /// Записать пул, если с последней записи прошло `SAVE_INTERVAL`.
    pub fn save_if_due(&self) {
        if self.last_save.lock().unwrap().elapsed() >= SAVE_INTERVAL {
            self.save();
        }
    }

    /// Короткий снимок для статуса/логов.
    pub fn snapshot(&self) -> Vec<(String, ProxyProtocol, u64, bool)> {
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .map(|entry: &Entry| {
                (
                    entry.endpoint.display(),
                    entry.protocol,
                    entry.latency_ms,
                    entry.dead,
                )
            })
            .collect()
    }

    pub fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        *self.last_save.lock().unwrap() = Instant::now();

        let inner = self.inner.lock().unwrap();
        let stored = StoredPool {
            version: 1,
            updated: unix_now(),
            entries: inner
                .entries
                .iter()
                // Пользовательский upstream не пишем на диск: его учётные
                // данные приходят из env и не должны утекать в кеш.
                .filter(|entry: &&Entry| !entry.external)
                .map(|entry: &Entry| StoredEntry {
                    host: entry.endpoint.host.clone(),
                    port: u32::from(entry.endpoint.port),
                    username: entry.endpoint.username.clone(),
                    password: entry.endpoint.password.clone(),
                    protocol: entry.protocol.scheme().to_string(),
                    latency_ms: entry.latency_ms,
                    failures: entry.failures,
                    dead: entry.dead,
                    external: entry.external,
                    domains: entry.domains.iter().cloned().collect(),
                })
                .collect(),
        };
        drop(inner);

        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match serde_json::to_string_pretty(&stored) {
            Ok(text) => {
                let _ = fs::write(path, text);
            }
            Err(error) => log::warn!("proxy: pool serialization failed: {error}"),
        }
    }

    fn load(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        let Ok(stored) = serde_json::from_str::<StoredPool>(&text) else {
            log::warn!("proxy: pool cache is unreadable, starting empty");
            return;
        };

        let mut inner = self.inner.lock().unwrap();
        for item in stored.entries {
            let Some(protocol) = ProxyProtocol::from_scheme(&item.protocol) else {
                continue;
            };
            let Some(port) = u16::try_from(item.port).ok() else {
                continue;
            };
            if item.host.trim().is_empty() || port == 0 {
                continue;
            }
            inner.next_id += 1;
            let id = inner.next_id;
            inner.entries.push(Entry {
                id,
                endpoint: ProxyEndpoint {
                    host: item.host,
                    port,
                    username: item.username,
                    password: item.password,
                },
                protocol,
                latency_ms: item.latency_ms,
                active: 0,
                failures: item.failures,
                cooldown_until: None,
                dead: item.dead,
                external: item.external,
                domains: item
                    .domains
                    .into_iter()
                    .map(|domain: String| normalize_domain(&domain))
                    .collect(),
            });
        }
        prune(&mut inner.entries, None);
        log::info!(
            "proxy: loaded {} cached upstreams from {}",
            inner.entries.len(),
            path.display()
        );
    }
}

/// Аренда прокси на одно клиентское соединение. `Drop` уменьшает счётчик
/// активных соединений, поэтому балансировка не теряет загруженность.
pub struct Lease {
    pool: Arc<ProxyPool>,
    id: u64,
    domain: String,
}

impl Lease {
    pub fn endpoint(&self) -> ProxyEndpoint {
        let inner = self.pool.inner.lock().unwrap();
        inner
            .entries
            .iter()
            .find(|entry: &&Entry| entry.id == self.id)
            .map(|entry: &Entry| entry.endpoint.clone())
            .unwrap_or_else(|| ProxyEndpoint::new(String::new(), 0))
    }

    pub fn protocol(&self) -> ProxyProtocol {
        let inner = self.pool.inner.lock().unwrap();
        inner
            .entries
            .iter()
            .find(|entry: &&Entry| entry.id == self.id)
            .map(|entry: &Entry| entry.protocol)
            .unwrap_or(ProxyProtocol::Http)
    }

    /// Успех: обновляем задержку (EWMA), эффективный протокол, снимаем
    /// паузу и ошибки. Если HTTPS-прокси сработал только плоским CONNECT,
    /// следующий коннект не будет снова тратить время на TLS.
    pub fn success(&mut self, latency: Duration, protocol: ProxyProtocol) {
        let mut inner = self.pool.inner.lock().unwrap();
        if let Some(entry) = inner
            .entries
            .iter_mut()
            .find(|entry: &&mut Entry| entry.id == self.id)
        {
            let sample = latency.as_millis() as u64;
            entry.protocol = protocol;
            entry.latency_ms = (entry.latency_ms * 3 + sample) / 4;
            entry.failures = 0;
            entry.cooldown_until = None;
            entry.dead = false;
            // Успешный туннель — это и есть проверка домена. Без записи
            // домена `ensure/wait_ready` считали пул пустым и гоняли новый
            // скан, хотя прокси уже работал с целью.
            add_domain(&mut entry.domains, &self.domain);
        }
        drop(inner);
        self.pool.save_if_due();
    }

    /// Отвал: экспоненциальная пауза; после `DEAD_AFTER_FAILURES` — мёртв.
    pub fn failure(&mut self) {
        let mut inner = self.pool.inner.lock().unwrap();
        let now = Instant::now();
        if let Some(entry) = inner
            .entries
            .iter_mut()
            .find(|entry: &&mut Entry| entry.id == self.id)
        {
            entry.fail(now);
        }
        drop(inner);
        self.pool.save_if_due();
    }

    pub fn is_external(&self) -> bool {
        let inner = self.pool.inner.lock().unwrap();
        inner
            .entries
            .iter()
            .find(|entry: &&Entry| entry.id == self.id)
            .is_some_and(|entry: &Entry| entry.external)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut inner = self.pool.inner.lock().unwrap();
        if let Some(entry) = inner
            .entries
            .iter_mut()
            .find(|entry: &&mut Entry| entry.id == self.id)
            && entry.active > 0
        {
            entry.active -= 1;
        }
    }
}

fn same_endpoint(a: &ProxyEndpoint, b: &ProxyEndpoint) -> bool {
    a.host == b.host && a.port == b.port && a.username == b.username && a.password == b.password
}

fn add_domain(domains: &mut HashSet<String>, domain: &str) {
    if domains.len() >= MAX_DOMAINS_PER_ENTRY && !domains.contains(domain) {
        // Домены — вспомогательная память о проверках; самый старый не
        // отслеживается, достаточно не давать множеству расти.
        let victim = domains.iter().next().cloned();
        if let Some(victim) = victim {
            domains.remove(&victim);
        }
    }
    domains.insert(domain.to_string());
}

/// Урезать пул: сначала мёртвые, затем самые медленные незанятые.
///
/// `protect` — домен текущего сканирования: его точки нельзя вытеснять
/// медленными соседями из других домен, иначе новый домен никогда не
/// наберёт порог рабочих прокси.
fn prune(entries: &mut Vec<Entry>, protect: Option<&str>) {
    entries.retain(|entry: &Entry| !entry.dead || entry.external);

    while entries.len() > MAX_ENTRIES {
        let victim = entries
            .iter()
            .enumerate()
            .filter(|(_, entry): &(usize, &Entry)| {
                entry.active == 0
                    && !entry.external
                    && !protect.is_some_and(|domain: &str| entry.domains.contains(domain))
            })
            .max_by_key(|(_, entry): &(usize, &Entry)| entry.latency_ms)
            .map(|(index, _): (usize, &Entry)| index);
        match victim {
            Some(index) => {
                entries.remove(index);
            }
            None => break,
        }
    }
}

/// Нормализовать домен для ключей политики/пула.
///
/// Важно не резать IPv6 по первому `:`: `2001:db8::1` — это адрес, а не
/// `host:port`. Порт отрезается только у authority с одним двоеточием и
/// числовым портом, либо у IPv6 в квадратных скобках.
pub fn normalize_domain(value: &str) -> String {
    let value = value.trim().trim_end_matches('.');
    let value = value
        .split_once("://")
        .map(|(_, rest): (&str, &str)| rest.split(['/', '?', '#']).next().unwrap_or_default())
        .unwrap_or(value);
    let value = value
        .rsplit_once('@')
        .map(|(_, rest): (&str, &str)| rest)
        .unwrap_or(value)
        .trim();

    let host = if let Some(stripped) = value.strip_prefix('[') {
        stripped
            .split_once(']')
            .map(|(host, _)| host)
            .unwrap_or(stripped)
    } else if let Some((host, port)) = value.rsplit_once(':')
        && !host.contains(':')
        && port.parse::<u16>().is_ok()
    {
        host
    } else {
        value
    };

    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredEntry {
    host: String,
    port: u32,
    username: Option<String>,
    password: Option<String>,
    protocol: String,
    latency_ms: u64,
    failures: u32,
    dead: bool,
    external: bool,
    domains: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPool {
    version: u32,
    updated: u64,
    entries: Vec<StoredEntry>,
}

/// Проверка кеша пула для тестов и диагностики внешними инструментами.
pub fn pool_file_entries(path: &Path) -> Vec<(String, u16, String)> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(stored) = serde_json::from_str::<StoredPool>(&text) else {
        return Vec::new();
    };
    stored
        .entries
        .into_iter()
        .filter_map(|item: StoredEntry| {
            let port = u16::try_from(item.port).ok()?;
            Some((item.host, port, item.protocol))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn working(host: &str, port: u16, protocol: ProxyProtocol, latency_ms: u64) -> WorkingProxy {
        WorkingProxy {
            endpoint: ProxyEndpoint::new(host.to_string(), port),
            protocol,
            latency: Duration::from_millis(latency_ms),
        }
    }

    #[test]
    fn selects_fastest_verified_and_balances() {
        let pool = ProxyPool::new(None);
        pool.add_working(&working("1.1.1.1", 8080, ProxyProtocol::Http, 100), "a.com");
        pool.add_working(&working("2.2.2.2", 8080, ProxyProtocol::Http, 400), "a.com");

        let first = pool.select("a.com").expect("lease");
        assert_eq!(first.endpoint().host, "1.1.1.1");
        // Второе соединение должно уйти на менее загруженную точку.
        let second = pool.select("a.com").expect("lease");
        assert_eq!(second.endpoint().host, "2.2.2.2");
    }

    #[test]
    fn success_updates_effective_protocol() {
        let pool = ProxyPool::new(None);
        pool.add_working(&working("7.7.7.7", 443, ProxyProtocol::Https, 100), "a.com");
        let mut lease = pool.select("a.com").expect("lease");
        lease.success(Duration::from_millis(90), ProxyProtocol::Http);
        drop(lease);
        let lease = pool.select("a.com").expect("lease after fallback");
        assert_eq!(lease.protocol(), ProxyProtocol::Http);
    }

    #[test]
    fn lease_success_marks_domain_verified() {
        let pool = ProxyPool::new(None);
        pool.add_working(&working("5.5.5.5", 8080, ProxyProtocol::Http, 120), "b.com");
        // Для нового домена пул отдаёт точку как fallback.
        let mut lease = pool.select("c.com").expect("fallback lease");
        assert_eq!(pool.verified_count("c.com"), 0);
        lease.success(Duration::from_millis(110), ProxyProtocol::Http);
        drop(lease);
        assert_eq!(
            pool.verified_count("c.com"),
            1,
            "a successful tunnel must mark the domain as verified"
        );
    }

    #[test]
    fn cached_candidates_expose_pool_entries() {
        let pool = ProxyPool::new(None);
        pool.add_working(&working("6.6.6.6", 443, ProxyProtocol::Https, 90), "a.com");
        let candidates = pool.cached_candidates();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].endpoint.host, "6.6.6.6");
        assert_eq!(candidates[0].protocol, ProxyProtocol::Https);
    }

    #[test]
    fn note_failure_cools_down_existing_entry() {
        let pool = ProxyPool::new(None);
        pool.add_working(&working("8.8.8.8", 8080, ProxyProtocol::Http, 100), "a.com");
        let endpoint = ProxyEndpoint::new("8.8.8.8".to_string(), 8080);
        pool.note_failure(&endpoint);
        assert_eq!(pool.available_count("a.com"), 0);
    }

    #[test]
    fn prune_keeps_user_external_upstream() {
        let pool = ProxyPool::new(None);
        let external = ProxyEndpoint::new("user.proxy.example".to_string(), 8080);
        pool.add_external(&external, ProxyProtocol::Http, "www.steamgriddb.com");
        // Переполняем пул точками одного домена: protect не даст их вытеснить,
        // но внешний upstream тоже обязан пережить prune.
        for index in 0..300u16 {
            pool.add_working(
                &working(
                    "10.0.0.1",
                    1000 + index,
                    ProxyProtocol::Http,
                    500 + index as u64,
                ),
                "many.example",
            );
        }
        assert!(pool.external_active());
        assert!(pool.snapshot().iter().any(
            |(host, _, _, _): &(String, ProxyProtocol, u64, bool)| {
                host.contains("user.proxy.example:8080")
            }
        ));
    }

    #[test]
    fn failure_puts_proxy_into_cooldown() {
        let pool = ProxyPool::new(None);
        pool.add_working(
            &working("3.3.3.3", 1080, ProxyProtocol::Socks5, 100),
            "a.com",
        );
        let mut lease = pool.select("a.com").expect("lease");
        lease.failure();
        drop(lease);
        assert!(pool.select("a.com").is_none(), "cooldown must hide proxy");
        assert_eq!(pool.available_count("a.com"), 0);
    }

    #[test]
    fn ipv6_domain_is_not_cut_at_first_colon() {
        assert_eq!(normalize_domain("[::1]:8080"), "::1");
        assert_eq!(
            normalize_domain("https://[2001:db8::1]:443/x"),
            "2001:db8::1"
        );
        assert_eq!(normalize_domain("2001:db8::1"), "2001:db8::1");
        assert_eq!(normalize_domain("1.2.3.4:8080"), "1.2.3.4");
        assert_eq!(
            normalize_domain("www.steamgriddb.com:443"),
            "www.steamgriddb.com"
        );
    }

    #[test]
    fn domain_is_normalized() {
        assert_eq!(
            normalize_domain("https://WWW.Example.com:443/x"),
            "www.example.com"
        );
        assert_eq!(normalize_domain("user@example.com"), "example.com");
    }

    #[test]
    fn cache_roundtrip() {
        let path =
            std::env::temp_dir().join(format!("protewine-proxy-pool-{}.json", std::process::id()));
        let pool = ProxyPool::new(Some(path.clone()));
        pool.add_working(
            &working("4.4.4.4", 8080, ProxyProtocol::Https, 150),
            "b.com",
        );
        pool.save();

        let reloaded = ProxyPool::new(Some(path.clone()));
        assert_eq!(reloaded.verified_count("b.com"), 1);
        let lease = reloaded.select("b.com").expect("lease");
        assert_eq!(lease.endpoint().host, "4.4.4.4");
        assert_eq!(lease.protocol(), ProxyProtocol::Https);
        let _ = fs::remove_file(path);
    }
}
