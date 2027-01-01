//! Оркестратор: политика доменов + пул прокси + сканер + локальный SOCKS5.
//!
//! Сканирование запускается лениво: только когда домен попал в чёрный список
//! и для него ещё нет рабочих прокси. Фазы идут в порядке из ТЗ —
//! HTTPS → HTTP → SOCKS5 → SOCKS4. Пачки по 500 проверяются целиком; при
//! достижении порога рабочие прокси уже в полёте не обрываются, а просто не
//! запускаются следующие пачки.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::model::{Candidate, ProxyEndpoint, ProxyProtocol, Target, WorkingProxy};
use super::normalize::normalize_line;
use super::policy::{self, Policy, Route};
use super::pool::ProxyPool;
use super::probe::{self, ProbePool};
use super::socks::{self, RouteDecision, SocksRouter};
use super::sources::{self, CacheState, ListCache, SOURCE_GAP};
use super::tunnel::{self, DirectCheck};

/// Пресеты из ТЗ и разумные границы.
pub const MIN_WORKING: usize = 10;
pub const MAX_WORKING: usize = 48;
pub const BATCH_SIZE: usize = 500;
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
pub const PROBE_WORKERS: usize = probe::PROBE_WORKERS;
/// Состояния `EnsureReport`, которые читает JS.
pub const STATE_READY: &str = "ready";
pub const STATE_SCANNING: &str = "scanning";
pub const STATE_FAILED: &str = "failed";
pub const STATE_DIRECT: &str = "direct";
pub const STATE_DISABLED: &str = "disabled";
pub const STATE_INVALID: &str = "invalid";
/// После успешного сканирования домен пересканируем не чаще этого срока.
const RESCAN_AFTER: Duration = Duration::from_secs(30 * 60);
/// Пустой результат (прокси не найдены) повторяем раньше: списки живы,
/// но в этот проход могли попасть только мёртвые точки.
const RESCAN_AFTER_EMPTY: Duration = Duration::from_secs(5 * 60);
/// Принудительный перезапуск (после отвала upstream) — не чаще этого срока.
const FORCE_RESCAN_AFTER: Duration = Duration::from_secs(2 * 60);
/// Сколько кандидатов держим в очереди другого протокола (найденных в чужом
/// списке), чтобы не раздувать память.
const MAX_PENDING_PER_PROTOCOL: usize = 4096;
/// Сколько доменов проверяем напрямую одновременно.
const MAX_DIRECT_CHECKS: usize = 8;
/// Предел памяти на дедупликацию кандидатов. При переполнении набор
/// очищается: дубликаты отсеет пул, зато память не растёт с размером списков.
const MAX_SEEN: usize = 200_000;
const DIRECT_CHECK_TIMEOUT: Duration = Duration::from_secs(5);
/// Как долго не повторяем фоновую проверку, если корень цели промолчал
/// (TLS есть, HTTP-ответа нет): реальный запрос приложения сам решит.
const INCONCLUSIVE_RECHECK: Duration = Duration::from_secs(10 * 60);
/// Таймаут проверки пользовательского ALL_PROXY при старте.
const EXTERNAL_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const DEFAULT_TARGET_HOST: &str = "www.steamgriddb.com";

#[derive(Debug, Clone)]
pub struct Options {
    pub dir: Option<String>,
    pub port: u16,
    pub min_working: usize,
    pub max_working: usize,
    pub batch_size: usize,
    pub probe_timeout: Duration,
    pub workers: usize,
    pub list_ttl_hours: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            dir: None,
            port: socks::DEFAULT_PORT,
            min_working: MIN_WORKING,
            max_working: MAX_WORKING,
            batch_size: BATCH_SIZE,
            probe_timeout: PROBE_TIMEOUT,
            workers: PROBE_WORKERS,
            list_ttl_hours: 12,
        }
    }
}

#[derive(Debug, Clone)]
struct DiscoveryState {
    running: bool,
    current: Option<Target>,
    pending: VecDeque<Target>,
    completed: HashMap<String, Instant>,
    current_protocol: Option<ProxyProtocol>,
    batches: u64,
    probes: u64,
    added: u64,
    started_at: Option<Instant>,
    error: Option<String>,
}

impl DiscoveryState {
    fn new() -> Self {
        Self {
            running: false,
            current: None,
            pending: VecDeque::new(),
            completed: HashMap::new(),
            current_protocol: None,
            batches: 0,
            probes: 0,
            added: 0,
            started_at: None,
            error: None,
        }
    }
}

/// Живой статус подсистемы.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub running: bool,
    pub address: Option<String>,
    pub port: u16,
    pub upstreams: usize,
    pub external: bool,
    pub direct_domains: usize,
    pub blocked_domains: usize,
    pub discovery: String,
    pub batches: u64,
    pub probes: u64,
    pub added: u64,
    pub current_protocol: Option<String>,
}

/// Результат `ensure`: можно ли уже ходить через прокси.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnsureReport {
    pub target: String,
    pub domain: String,
    pub port: u16,
    pub state: String,
    pub working: usize,
    pub external: bool,
}

pub struct Service {
    pub options: Options,
    pool: Arc<ProxyPool>,
    policy: Arc<Policy>,
    cache: Arc<ListCache>,
    probe_pool: OnceLock<Arc<ProbePool>>,
    discovery: Mutex<DiscoveryState>,
    server_addr: Mutex<Option<std::net::SocketAddr>>,
    stop: AtomicBool,
    weak: Weak<Service>,
    direct_inflight: Mutex<HashSet<String>>,
    direct_inconclusive: Mutex<HashMap<String, Instant>>,
    direct_active: AtomicUsize,
}

impl Service {
    /// Создать сервис. `Weak` нужен методам маршрутизатора: они получают
    /// `&self`, а сканер запускается отдельным потоком с `Arc<Service>`.
    pub fn create(options: Options) -> Arc<Self> {
        let pool_path = options
            .dir
            .as_ref()
            .map(|dir| std::path::Path::new(dir).join("proxies.json"));
        let policy_path = options
            .dir
            .as_ref()
            .map(|dir| std::path::Path::new(dir).join("domains.json"));
        let cache_dir = options.dir.clone().unwrap_or_default();

        Arc::new_cyclic(|weak: &Weak<Service>| {
            let pool = ProxyPool::new(pool_path);
            let policy = Policy::new(policy_path);
            let cache = Arc::new(ListCache::new(
                cache_dir,
                Duration::from_secs(options.list_ttl_hours * 3600),
            ));

            Self {
                options,
                pool,
                policy,
                cache,
                probe_pool: OnceLock::new(),
                discovery: Mutex::new(DiscoveryState::new()),
                server_addr: Mutex::new(None),
                stop: AtomicBool::new(false),
                weak: weak.clone(),
                direct_inflight: Mutex::new(HashSet::new()),
                direct_inconclusive: Mutex::new(HashMap::new()),
                direct_active: AtomicUsize::new(0),
            }
        })
    }

    pub fn set_server_addr(&self, addr: std::net::SocketAddr) {
        *self.server_addr.lock().unwrap() = Some(addr);
    }

    pub fn server_address(&self) -> Option<std::net::SocketAddr> {
        *self.server_addr.lock().unwrap()
    }

    fn probe(&self) -> Arc<ProbePool> {
        self.probe_pool
            .get_or_init(|| ProbePool::new(self.options.workers.max(1), self.options.probe_timeout))
            .clone()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.pool.flush();
        self.policy.flush();
    }

    pub fn status(&self) -> Status {
        let discovery = self.discovery.lock().unwrap();
        let (direct, blocked) = self.policy.counts();

        // Снимки берём отдельными выражениями: временный MutexGuard живёт до
        // конца всей структуры, и `server_address()` ниже заблокировал бы тот
        // же mutex навсегда.
        let address = self.server_address();
        let port = address
            .map(|address| address.port())
            .unwrap_or(self.options.port);
        let upstreams = self.pool.total();
        let external = self.pool.external_active();
        let discovery_text = self.describe_discovery(&discovery);

        Status {
            running: !self.stop.load(Ordering::Acquire),
            address: address.map(|address| address.to_string()),
            port,
            upstreams,
            external,
            direct_domains: direct,
            blocked_domains: blocked,
            discovery: discovery_text,
            batches: discovery.batches,
            probes: discovery.probes,
            added: discovery.added,
            current_protocol: discovery
                .current_protocol
                .map(|protocol| protocol.to_string()),
        }
    }

    fn describe_discovery(&self, state: &DiscoveryState) -> String {
        if state.running {
            let target = state
                .current
                .as_ref()
                .map(|target| target.authority())
                .unwrap_or_else(|| "-".to_string());
            let protocol = state
                .current_protocol
                .map(|protocol| protocol.to_string())
                .unwrap_or_else(|| "-".to_string());
            format!("scanning {protocol} -> {target}")
        } else if !state.pending.is_empty() {
            format!("queued ({})", state.pending.len())
        } else if let Some(error) = &state.error {
            format!("idle (last error: {error})")
        } else {
            "idle".to_string()
        }
    }

    /// Использовать прокси, заданный пользователем в системе.
    ///
    /// Проверяем `ALL_PROXY`, затем scheme-specific переменные: многие
    /// окружения задают именно `HTTPS_PROXY`. Прокси обязан пройти проверку
    /// на целевой домен, иначе `false` — и тогда работает авто-поиск.
    pub fn adopt_external_proxy(self: &Arc<Self>) -> bool {
        let target = Target::new(DEFAULT_TARGET_HOST.to_string(), 443);
        let mut seen: HashSet<(String, u16)> = HashSet::new();

        for name in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ] {
            let Some(value) = crate::os::env_get(name) else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let Some(candidate) = super::normalize::normalize_external(value) else {
                log::warn!("proxy: cannot parse user proxy from {name}");
                continue;
            };
            // Не зацикливаемся на своём же порту.
            if self.is_own_address(&candidate.endpoint) {
                log::warn!("proxy: {name} points to the local proxy, ignoring");
                continue;
            }
            if !seen.insert((candidate.endpoint.host.clone(), candidate.endpoint.port)) {
                continue;
            }

            if let Some(effective) =
                probe_external(&candidate.endpoint, candidate.protocol, &target)
            {
                self.pool
                    .add_external(&candidate.endpoint, effective, DEFAULT_TARGET_HOST);
                log::info!(
                    "proxy: using user-configured upstream {}://{}",
                    effective.scheme(),
                    candidate.endpoint.authority()
                );
                return true;
            }
            log::warn!(
                "proxy: user proxy {}://{} does not reach {}:{}",
                candidate.protocol.scheme(),
                candidate.endpoint.authority(),
                target.host,
                target.port
            );
        }
        false
    }

    fn is_own_address(&self, endpoint: &ProxyEndpoint) -> bool {
        let own = self.server_addr.lock().unwrap();
        let Some(own) = own.as_ref() else {
            return false;
        };
        let own_port = own.port();
        endpoint.port == own_port
            && (endpoint.host == "127.0.0.1"
                || endpoint.host == "localhost"
                || endpoint.host == "::1")
    }

    /// Запустить поиск прокси для цели. `force` — пересканировать даже если
    /// недавно уже сканировали (нужно при деградации пула).
    pub fn request_scan(self: &Arc<Self>, target: &Target, force: bool) {
        // Списки бесплатных прокси проверяются по HTTPS/HTTP-портам; туннель
        // на произвольный порт (SMTP, IMAP) не имеет смысла в этой задаче.
        if self.stop.load(Ordering::Acquire)
            || target.is_local()
            || !matches!(target.port, 80 | 443)
        {
            return;
        }

        let key = target.key();
        let mut state = self.discovery.lock().unwrap();

        if state
            .current
            .as_ref()
            .is_some_and(|current| current.key() == key)
            || state.pending.iter().any(|pending| pending.key() == key)
        {
            return;
        }

        if force {
            let recently_completed = state
                .completed
                .get(&key)
                .is_some_and(|at: &Instant| at.elapsed() < FORCE_RESCAN_AFTER);
            if recently_completed {
                return;
            }
        } else {
            // Если порог 10 не набран, следующий заход должен попробовать
            // снова раньше, даже когда несколько рабочих точек уже есть.
            let ttl = rescan_ttl(
                self.pool.verified_count(&target.host),
                self.options.min_working,
            );
            let recently_completed = state
                .completed
                .get(&key)
                .is_some_and(|at: &Instant| at.elapsed() < ttl);
            if recently_completed {
                return;
            }
        }

        state.pending.push_back(target.clone());

        if state.running {
            return;
        }

        state.running = true;
        state.started_at = Some(Instant::now());
        state.error = None;
        drop(state);

        let service = self.clone();
        let spawned = std::thread::Builder::new()
            .name("proxy-discovery".to_string())
            .spawn(move || service.run_discovery());

        if let Err(error) = spawned {
            let mut state = self.discovery.lock().unwrap();
            state.running = false;
            state.pending.clear();
            state.error = Some(format!("cannot spawn discovery: {error}"));
        }
    }

    fn run_discovery(self: Arc<Self>) {
        loop {
            let target = {
                let mut state = self.discovery.lock().unwrap();
                if self.stop.load(Ordering::Acquire) {
                    // `running = false` ставим под тем же lock, что и проверку
                    // очереди: иначе `request_scan` между «очередь пуста» и
                    // финальным сбросом флага добавил бы цель и не запустил
                    // новый поток.
                    state.running = false;
                    state.current = None;
                    state.current_protocol = None;
                    break;
                }
                let Some(target) = state.pending.pop_front() else {
                    state.running = false;
                    state.current = None;
                    state.current_protocol = None;
                    break;
                };
                state.current = Some(target.clone());
                state.current_protocol = None;
                target
            };

            let started = Instant::now();
            let domain = target.host.clone();
            // Паника в скане не должна оставить `running=true` навсегда:
            // иначе все следующие `ensure` будут ждать поток, которого уже нет.
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.scan(&target)))
                    .unwrap_or_else(|_| Err("discovery scan panicked".to_string()));
            let found = self.pool.verified_count(&domain);

            {
                let mut state = self.discovery.lock().unwrap();
                state.completed.insert(target.key(), Instant::now());
                state.current = None;
                state.current_protocol = None;
                if let Err(error) = result {
                    state.error = Some(error);
                }
            }

            log::info!(
                "proxy: scan {}:{} finished in {:.1} s, {} working for domain",
                target.host,
                target.port,
                started.elapsed().as_secs_f64(),
                found
            );
        }

        // `running=false` уже выставлен под тем же lock, что и проверка
        // очереди. Повторный сброс здесь мог бы затереть `running=true`
        // нового потока, запущенного между этими двумя lock'ами, и допустить
        // два сканера одновременно.
        self.pool.flush();
        self.policy.flush();
    }

    /// Полный проход по протоколам в приоритетном порядке.
    fn scan(self: &Arc<Self>, target: &Target) -> Result<(), String> {
        let domain = target.host.clone();
        let mut seen: HashSet<CandidateKeyOwned> = HashSet::new();
        let mut queues: HashMap<ProxyProtocol, VecDeque<Candidate>> = HashMap::new();
        let mut batch: Vec<Candidate> = Vec::new();
        let mut added: usize = 0;
        let mut stop = false;
        let mut egress_error: Option<String> = None;

        // Сначала перепроверяем точки, уже лежащие в пуле (включая кеш
        // прошлой сессии). Список GitHub может быть недоступен под фильтром
        // провайдера, но рабочие прокси из кеша всё ещё годны для цели —
        // без этого сканер возвращал «0 working» за 0.0 s, хотя пул не пуст.
        let mut cached: Vec<Candidate> = self.pool.cached_candidates();
        cached.sort_by_key(|candidate: &Candidate| candidate.protocol);
        for candidate in cached {
            let protocol = candidate.protocol;
            push_candidate(
                self,
                target,
                protocol,
                candidate,
                false,
                &mut seen,
                &mut queues,
                &mut batch,
                &mut added,
                &mut stop,
            );
            if stop {
                break;
            }
        }
        if !stop && !batch.is_empty() {
            flush_batch(self, target, &mut batch, &mut added);
            if self.pool.verified_count(&domain) >= self.options.min_working {
                stop = true;
            }
        }

        'phases: for protocol in ProxyProtocol::PRIORITY {
            if self.scan_stop(&domain) {
                stop = true;
                break;
            }
            self.set_current_protocol(Some(protocol));

            // Кандидаты этого протокола, попавшиеся в списках предыдущих фаз.
            if let Some(queue) = queues.remove(&protocol) {
                for candidate in queue {
                    push_candidate(
                        self,
                        target,
                        protocol,
                        candidate,
                        true,
                        &mut seen,
                        &mut queues,
                        &mut batch,
                        &mut added,
                        &mut stop,
                    );
                    if stop {
                        break 'phases;
                    }
                }
            }

            for (index, source) in sources::sources_for(protocol) {
                if stop || self.scan_stop(&domain) {
                    stop = true;
                    break 'phases;
                }

                let on_line = |line: &str| -> sources::LineAction {
                    if stop || self.scan_stop(&domain) {
                        return sources::LineAction::Stop;
                    }
                    let Ok(candidate) = normalize_line(line, source.protocol) else {
                        return sources::LineAction::Rejected;
                    };
                    let accepted = push_candidate(
                        self,
                        target,
                        protocol,
                        candidate,
                        false,
                        &mut seen,
                        &mut queues,
                        &mut batch,
                        &mut added,
                        &mut stop,
                    );
                    // push_candidate мог набрать порог и выставить stop:
                    // тогда дальнейшее чтение списка бессмысленно.
                    if stop || self.scan_stop(&domain) {
                        return sources::LineAction::Stop;
                    }
                    if accepted {
                        sources::LineAction::Accepted
                    } else {
                        sources::LineAction::Rejected
                    }
                };

                let report = sources::load_source(&self.cache, index, on_line);

                log::info!(
                    "proxy: source #{} {} ({}): lines={} accepted={} markup={} bytes={}",
                    index,
                    protocol,
                    match report.cache {
                        CacheState::Network => "network",
                        CacheState::FreshCache => "cache",
                        CacheState::StaleCache => "stale cache",
                        CacheState::Skipped => "skipped",
                    },
                    report.lines,
                    report.accepted,
                    report.markup_rejected,
                    report.bytes
                );
                if let Some(error) = &report.error {
                    log::warn!("proxy: source {}: {error}", report.url);
                }
                if stop || self.scan_stop(&domain) {
                    // Порог уже набран: следующий источник не понадобится,
                    // пауза перед ним только задержала бы завершение скана.
                    stop = true;
                    break 'phases;
                }
                if report.transport_failed
                    && report.lines == 0
                    && report.accepted == 0
                    && !report.stopped
                {
                    // Все источники лежат на одном хосте. Если он недоступен
                    // и напрямую, и через локальный SOCKS, остальные списки
                    // в этом проходе упрутся в тот же таймаут.
                    egress_error = report
                        .error
                        .clone()
                        .or_else(|| Some("source transport failed".to_string()));
                    break 'phases;
                }
                // Пауза после любого реального запроса к GitHub, даже
                // неудачного: иначе мёртвые/лимитированные источники идут
                // подряд без передышки.
                if report.network_attempted {
                    std::thread::sleep(SOURCE_GAP);
                }
            }

            // Хвост пачки (<500) добиваем в конце фазы.
            if !stop && !batch.is_empty() {
                flush_batch(self, target, &mut batch, &mut added);
                if self.pool.verified_count(&domain) >= self.options.min_working {
                    stop = true;
                }
            }
        }

        if !stop {
            // Последний хвост после всех фаз.
            flush_batch(self, target, &mut batch, &mut added);
        }

        match egress_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn set_current_protocol(&self, protocol: Option<ProxyProtocol>) {
        self.discovery.lock().unwrap().current_protocol = protocol;
    }

    fn scan_stop(&self, domain: &str) -> bool {
        self.stop.load(Ordering::Acquire)
            || self.pool.verified_count(domain) >= self.options.min_working
    }

    /// Проверить цель и дождаться результата (или таймаута). Используется
    /// `core.net` перед повторным запросом через прокси.
    pub fn ensure_target(self: &Arc<Self>, input: &str, wait_ms: u64) -> EnsureReport {
        let Some(target) = Target::parse(input) else {
            return EnsureReport {
                target: input.to_string(),
                domain: String::new(),
                port: 0,
                state: STATE_INVALID.to_string(),
                working: 0,
                external: self.pool.external_active(),
            };
        };

        if target.is_local() {
            return self.ensure_report(&target, STATE_DIRECT, 1);
        }
        if self.pool.external_active() {
            return self.ensure_report(&target, STATE_READY, 1);
        }
        // Прокси-пул проверяется только на 80/443; на прочих портах
        // маршрут всегда прямой, ждать сканер бессмысленно.
        if !matches!(target.port, 80 | 443) {
            return self.ensure_report(&target, STATE_DIRECT, 0);
        }

        let working = self.pool.verified_count(&target.host);
        if working >= self.options.min_working {
            return self.ensure_report(&target, STATE_READY, working);
        }

        // Поиск запускается только для домена, который уже признан
        // проблемным. Иначе любой сбой приложения превращался бы в скан
        // всех списков GitHub.
        if !self.policy.is_blocked(&target.host) {
            return self.ensure_report(&target, STATE_DIRECT, working);
        }

        self.request_scan(&target, false);

        if wait_ms == 0 {
            let state = if working > 0 {
                STATE_READY
            } else {
                STATE_SCANNING
            };
            return self.ensure_report(&target, state, working);
        }

        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let working = self.pool.verified_count(&target.host);
            if working > 0 {
                return self.ensure_report(&target, STATE_READY, working);
            }

            let (running, completed_recent) = {
                let state = self.discovery.lock().unwrap();
                (
                    state.running,
                    state
                        .completed
                        .get(&target.key())
                        .is_some_and(|at: &Instant| at.elapsed() < RESCAN_AFTER),
                )
            };

            if !running && completed_recent {
                return self.ensure_report(&target, STATE_FAILED, 0);
            }
            if Instant::now() >= deadline {
                return self.ensure_report(&target, STATE_SCANNING, working);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    fn ensure_report(&self, target: &Target, state: &str, working: usize) -> EnsureReport {
        EnsureReport {
            target: target.authority(),
            domain: target.host.clone(),
            port: target.port,
            state: state.to_string(),
            working,
            external: self.pool.external_active(),
        }
    }

    /// Дождаться хотя бы одного прокси для цели (блокирующе, с потолком).
    pub fn wait_ready(&self, host: &str, port: u16, max: Duration) -> bool {
        if self.pool.verified_count(host) > 0 {
            return true;
        }
        // Без отметки «домен проблемный» сканер не запускаем.
        if !self.policy.is_blocked(host) {
            return false;
        }

        let Some(service) = self.weak.upgrade() else {
            return false;
        };
        let target = Target::new(host.to_string(), port);
        service.request_scan(&target, false);

        let deadline = Instant::now() + max;
        loop {
            if self.pool.verified_count(host) > 0 {
                return true;
            }

            let (running, completed_recent) = {
                let state = self.discovery.lock().unwrap();
                (
                    state.running,
                    state
                        .completed
                        .get(&target.key())
                        .is_some_and(|at: &Instant| at.elapsed() < RESCAN_AFTER),
                )
            };
            if !running && completed_recent {
                return false;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    }

    /// Проверка прямого доступа к домену в фоне. Не блокирует клиента и не
    /// занимает поток relay: результат обновляет политику.
    fn spawn_direct_check(self: &Arc<Self>, host: &str, port: u16) {
        let target = Target::new(host.to_string(), port);
        // Проверяем только веб-порты: CONNECT/HTTP-семантика на 25/993/etc.
        // ничего не говорит о фильтрации и дала бы ложные блокировки.
        if !target.is_public() || !matches!(port, 80 | 443) {
            return;
        }
        // Домен уже классифицирован — повторная TLS-проверка не нужна.
        // Иначе каждое новое соединение к тому же CDN запускало бы
        // отдельное рукопожатие.
        if self.policy.is_direct(host) || self.policy.is_blocked(host) {
            return;
        }

        let now = Instant::now();
        {
            let mut inconclusive = self.direct_inconclusive.lock().unwrap();
            inconclusive.retain(|_, at: &mut Instant| now.duration_since(*at) < INCONCLUSIVE_RECHECK);
            if inconclusive.contains_key(host) {
                return;
            }
        }

        let key = target.key();
        {
            let mut inflight = self.direct_inflight.lock().unwrap();
            if inflight.contains(&key) {
                return;
            }
            inflight.insert(key.clone());
        }

        let active = self.direct_active.fetch_add(1, Ordering::AcqRel);
        if active >= MAX_DIRECT_CHECKS {
            self.direct_active.fetch_sub(1, Ordering::AcqRel);
            self.direct_inflight.lock().unwrap().remove(&key);
            return;
        }

        let weak = self.weak.clone();
        let cleanup_key = key.clone();
        let spawned = std::thread::Builder::new()
            .name("proxy-direct-check".to_string())
            .spawn(move || {
                // Паника в TLS-проверке не должна оставить `direct_active`
                // и `direct_inflight` занятыми навсегда.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    probe::check_direct(&target, DIRECT_CHECK_TIMEOUT)
                }))
                .unwrap_or(DirectCheck::Inconclusive);
                if let Some(service) = weak.upgrade() {
                    match outcome {
                        DirectCheck::Direct => {
                            service.policy.mark_direct(&target.host);
                        }
                        DirectCheck::Blocked => {
                            log::info!(
                                "proxy: direct access to {}:{} is blocked, switching domain to proxies",
                                target.host,
                                target.port
                            );
                            service.policy.mark_blocked(&target.host);
                            service.request_scan(&target, false);
                        }
                        DirectCheck::Inconclusive => {
                            log::info!(
                                "proxy: direct check for {}:{} is inconclusive (no HTTP root response); waiting for real traffic",
                                target.host,
                                target.port
                            );
                            service
                                .direct_inconclusive
                                .lock()
                                .unwrap()
                                .insert(target.host.clone(), Instant::now());
                        }
                    }
                    service.direct_active.fetch_sub(1, Ordering::AcqRel);
                    service.direct_inflight.lock().unwrap().remove(&cleanup_key);
                }
            });
        if spawned.is_err() {
            self.direct_active.fetch_sub(1, Ordering::AcqRel);
            self.direct_inflight.lock().unwrap().remove(&key);
        }
    }

    pub fn route_for_url(url: &str) -> Route {
        let Some(target) = Target::parse(url) else {
            return Route::Direct;
        };
        if target.is_local() || !matches!(target.port, 80 | 443) {
            return Route::Direct;
        }
        Self::route_host(&target.host, target.port)
    }

    /// Маршрут для произвольного TCP-соединения (в том числе WebSocket-CM).
    /// Пользовательский внешний прокси ведёт все порты; найденный пул и
    /// его ожидание работают только на веб-портах 80/443.
    ///
    /// Заблокированный домен всегда идёт через локальный SOCKS5, даже если
    /// пул ещё пуст: сервер сам запустит автопоиск и дождётся upstream'а.
    /// Раньше условие `verified_count > 0` отправляло такой запрос напрямую,
    /// а успешный прямой ответ снимал домен с чёрного списка — блокировка
    /// осциллировала и сканер не запускался (`idle`).
    pub fn route_host(host: &str, port: u16) -> Route {
        let Some(service) = super::current_service() else {
            return Route::Direct;
        };
        service.route_for_host(host, port)
    }

    /// Instance-вариант `route_host`: нужен тестам и локальному SOCKS5.
    pub fn route_for_host(&self, host: &str, port: u16) -> Route {
        let target = Target::new(host.to_string(), port);
        if target.is_local() {
            return Route::Direct;
        }
        if self.pool.external_active() {
            return Route::Proxy;
        }
        if matches!(port, 80 | 443) && self.policy.is_blocked(&target.host) {
            return Route::Proxy;
        }
        Route::Direct
    }

    /// Отметить транспортный сбой прямого запроса и запустить поиск.
    pub fn report_url_failure(url: &str, message: &str) -> bool {
        let Some(target) = Target::parse(url) else {
            return false;
        };
        // 403/451 — не транспортная строка, но для фильтра это тот же сигнал:
        // провайдер/сайт отдаёт код вместо честного ответа.
        let http_blocked = has_http_block_marker(message);
        if target.is_local()
            || !matches!(target.port, 80 | 443)
            || (!policy::classify_transport_error(message) && !http_blocked)
        {
            return false;
        }
        // Проверку `is_connected` здесь не ставим: в сетях с фильтром DNS
        // пробные TCP-адреса могут быть закрыты, хотя HTTPS к цели работает.
        // Офлайн-запросы уже отсекает `Network.isConnected` в JS.
        let Some(service) = super::current_service() else {
            return false;
        };
        service.policy.mark_blocked(&target.host);
        service.request_scan(&target, false);
        true
    }

    pub fn confirm_blocked(url: &str) {
        let Some(target) = Target::parse(url) else {
            return;
        };
        if let Some(service) = super::current_service() {
            service.policy.mark_blocked(&target.host);
        }
    }

    pub fn confirm_direct(url: &str) {
        let Some(target) = Target::parse(url) else {
            return;
        };
        if let Some(service) = super::current_service() {
            // Успешный запрос приложения напрямую — снимаем блокировку.
            service.policy.mark_direct_confirmed(&target.host);
        }
    }

    /// Прокси отвалился на уже установленном соединении. Если живых не
    /// осталось, нужен новый поиск.
    fn note_proxy_failure(&self, host: &str, port: u16) {
        if !matches!(port, 80 | 443) || Target::new(host.to_string(), port).is_local() {
            return;
        }
        // Пересканируем только когда для домена не осталось ни одной живой
        // точки. Пауза (cooldown) — не повод снова тянуть списки GitHub.
        let no_available = self.pool.available_count(host) == 0;
        let external_only = self.pool.external_active() && self.pool.verified_count(host) == 1;
        if self.pool.verified_count(host) == 0 || (no_available && external_only) {
            // Пользовательский прокси мог отвалиться: переводим домен в
            // прокси-режим, чтобы найденный пул начал использоваться.
            self.policy.mark_blocked(host);
            if let Some(service) = self.weak.upgrade() {
                service.request_scan(&Target::new(host.to_string(), port), true);
            }
        }
    }
}

impl SocksRouter for Service {
    fn decide(&self, host: &str, port: u16) -> RouteDecision {
        let target = Target::new(host.to_string(), port);
        if target.is_local() {
            return RouteDecision::Direct;
        }
        if self.pool.external_active() {
            return RouteDecision::Proxy;
        }
        match self.policy.route(host) {
            // Прокси-пул проверен только на веб-портах; CONNECT на 22/25/993
            // через бесплатные прокси не обещан и может утечь чужой трафик.
            Some(Route::Proxy) if matches!(port, 80 | 443) => RouteDecision::Proxy,
            _ => RouteDecision::Direct,
        }
    }

    fn ensure(&self, host: &str, port: u16) {
        if !self.policy.is_blocked(host) {
            return;
        }
        if let Some(service) = self.weak.upgrade() {
            service.request_scan(&Target::new(host.to_string(), port), false);
        }
    }

    fn wait_for_proxy(&self, host: &str, port: u16, max: Duration) -> bool {
        self.wait_ready(host, port, max)
    }

    fn lease(&self, host: &str) -> Option<super::pool::Lease> {
        self.pool.select(host)
    }

    fn direct_connected(&self, host: &str, port: u16) {
        if let Some(service) = self.weak.upgrade() {
            service.spawn_direct_check(host, port);
        }
    }

    fn direct_failed(&self, host: &str, port: u16) {
        // Сбой SSH/IMAP/БД не доказывает веб-фильтр и не должен отправлять
        // веб-трафик домена через прокси.
        if !matches!(port, 80 | 443) || Target::new(host.to_string(), port).is_local() {
            return;
        }
        self.policy.mark_blocked(host);
        if let Some(service) = self.weak.upgrade() {
            service.request_scan(&Target::new(host.to_string(), port), false);
        }
    }

    fn proxy_failed(&self, host: &str, port: u16) {
        self.note_proxy_failure(host, port);
    }
}

type CandidateKeyOwned = super::model::CandidateKey;

/// Положить кандидата в пачку текущего протокола или в очередь другого
/// протокола. Возвращает `true`, если кандидат принят.
#[allow(clippy::too_many_arguments)]
fn push_candidate(
    service: &Service,
    target: &Target,
    protocol: ProxyProtocol,
    candidate: Candidate,
    from_queue: bool,
    seen: &mut HashSet<CandidateKeyOwned>,
    queues: &mut HashMap<ProxyProtocol, VecDeque<Candidate>>,
    batch: &mut Vec<Candidate>,
    added: &mut usize,
    stop: &mut bool,
) -> bool {
    if *stop {
        return false;
    }

    if !from_queue {
        if seen.len() >= MAX_SEEN {
            seen.clear();
        }
        if !seen.insert(candidate.key()) {
            return false;
        }
    }
    // Уже известную точку не пробуем повторно: она либо рабочая, либо
    // признана мёртвой в пуле.
    if service
        .pool
        .already_verified(&candidate.endpoint, &target.host)
    {
        return false;
    }

    if candidate.protocol > protocol {
        // Протокол ещё впереди: держим кандидата до его фазы.
        let queue = queues.entry(candidate.protocol).or_default();
        if queue.len() >= MAX_PENDING_PER_PROTOCOL {
            return false;
        }
        queue.push_back(candidate);
        // Кандидат валиден и будет проверен в своей фазе: для кеша источника
        // это «принятая» строка.
        return true;
    }
    // Равный протокол или протокол предыдущей (уже пройденной) фазы:
    // проверяем сразу по объявленному протоколу кандидата. Иначе явный
    // `https://` в http-листе потерялся бы навсегда.
    batch.push(candidate);
    if batch.len() >= service.options.batch_size {
        flush_batch(service, target, batch, added);
        if service.pool.verified_count(&target.host) >= service.options.min_working {
            *stop = true;
        }
    }

    true
}

/// Проверить пачку целиком и добавить успешные точки в пул.
fn flush_batch(service: &Service, target: &Target, batch: &mut Vec<Candidate>, added: &mut usize) {
    if batch.is_empty() {
        return;
    }

    let candidates = std::mem::take(batch);
    let count = candidates.len();
    let started = Instant::now();
    let results = service.probe().probe_batch(target, candidates);

    let mut working: Vec<_> = results.iter().filter(|result| result.ok).collect();
    working.sort_by_key(|result| result.latency_ms);

    // Провал точки, уже известной пулу, обязан включить ей cooldown/мёртвое
    // состояние: иначе она оставалась доступным fallback'ом и снова
    // выбиралась каждым клиентским соединением. Для новых кандидатов это no-op.
    for result in results.iter().filter(|result| !result.ok) {
        service.pool.note_failure(&result.candidate.endpoint);
    }

    let mut successes = 0usize;
    for result in working {
        if service.pool.verified_count(&target.host) >= service.options.max_working {
            break;
        }
        let proxy = WorkingProxy {
            endpoint: result.candidate.endpoint.clone(),
            protocol: result.effective,
            latency: Duration::from_millis(result.latency_ms),
        };
        if service.pool.add_working(&proxy, &target.host) {
            successes += 1;
            *added += 1;
        }
    }

    {
        let mut state = service.discovery.lock().unwrap();
        state.batches += 1;
        state.probes += count as u64;
        state.added += successes as u64;
    }
    service.pool.save_if_due();

    log::info!(
        "proxy: batch {} for {}:{} — {} probes in {:.1} s, {} working (domain has {})",
        service.discovery.lock().unwrap().batches,
        target.host,
        target.port,
        count,
        started.elapsed().as_secs_f64(),
        successes,
        service.pool.verified_count(&target.host)
    );
}

/// Пауза между сканами: после достижения порога — длинная, после
/// недобора — короткая, чтобы попытаться добрать рабочие точки.
fn rescan_ttl(verified: usize, min_working: usize) -> Duration {
    if verified >= min_working {
        RESCAN_AFTER
    } else {
        RESCAN_AFTER_EMPTY
    }
}

/// HTTP-код блокировки в тексте ошибки `net.fetch/download`.
fn has_http_block_marker(message: &str) -> bool {
    ["HTTP 403", "HTTP 451"]
        .iter()
        .any(|marker: &&str| message.contains(*marker))
}

/// Проверить пользовательский upstream до старта пула. Используем обычные
/// таймауты сокета: сторож дедлайнов сканера здесь избыточен.
fn probe_external(
    endpoint: &ProxyEndpoint,
    protocol: ProxyProtocol,
    target: &Target,
) -> Option<ProxyProtocol> {
    let deadline = Instant::now() + EXTERNAL_PROBE_TIMEOUT;
    let Ok(socket) = tunnel::connect_proxy(endpoint, deadline) else {
        return None;
    };
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return None;
    }
    let _ = socket.set_read_timeout(Some(remaining));
    let _ = socket.set_write_timeout(Some(remaining));

    let Ok((transport, effective)) =
        tunnel::open_tunnel(socket, endpoint, protocol, target, deadline)
    else {
        return None;
    };

    tunnel::verify_target(transport, target, deadline, http_profile::tls_config())
        .is_ok()
        .then_some(effective)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_options_match_spec() {
        let options = Options::default();
        assert_eq!(options.min_working, 10);
        assert_eq!(options.batch_size, 500);
        assert_eq!(options.probe_timeout, Duration::from_secs(3));
        assert_eq!(options.port, 11088);
    }

    #[test]
    fn rescan_ttl_uses_short_window_below_threshold() {
        assert_eq!(rescan_ttl(9, 10), RESCAN_AFTER_EMPTY);
        assert_eq!(rescan_ttl(10, 10), RESCAN_AFTER);
        assert_eq!(rescan_ttl(0, 10), RESCAN_AFTER_EMPTY);
    }

    #[test]
    fn http_block_marker_is_recognized() {
        assert!(has_http_block_marker("HTTP 403"));
        assert!(has_http_block_marker("download: HTTP 451 for url"));
        assert!(!has_http_block_marker("connection reset by peer"));
    }

    #[test]
    fn proxy_route_is_limited_to_web_ports() {
        let dir = std::env::temp_dir().join(format!("pw-service-route-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let service = Service::create(Options {
            dir: Some(dir.to_string_lossy().to_string()),
            ..Options::default()
        });
        service.policy.mark_blocked("example.com");

        assert_eq!(
            service.decide("example.com", 443),
            RouteDecision::Proxy,
            "443 must go through the proxy"
        );
        assert_eq!(
            service.decide("example.com", 22),
            RouteDecision::Direct,
            "SSH must not go through the web proxy"
        );
        assert_eq!(service.decide("nas.lan", 443), RouteDecision::Direct);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocked_domain_routes_to_proxy_before_pool_is_ready() {
        let dir =
            std::env::temp_dir().join(format!("pw-service-route-blocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let service = Service::create(Options {
            dir: Some(dir.to_string_lossy().to_string()),
            ..Options::default()
        });
        service.policy.mark_blocked("cdn2.steamgriddb.com");
        assert_eq!(service.pool.verified_count("cdn2.steamgriddb.com"), 0);

        assert_eq!(
            service.route_for_host("cdn2.steamgriddb.com", 443),
            Route::Proxy,
            "a blocked domain must go to local SOCKS5 without waiting for the pool"
        );
        assert_eq!(
            service.route_for_host("cdn2.steamgriddb.com", 22),
            Route::Direct,
            "a non-web port stays direct"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn protocol_priority_matches_spec() {
        assert_eq!(
            ProxyProtocol::PRIORITY,
            [
                ProxyProtocol::Https,
                ProxyProtocol::Http,
                ProxyProtocol::Socks5,
                ProxyProtocol::Socks4,
            ]
        );
    }
}
