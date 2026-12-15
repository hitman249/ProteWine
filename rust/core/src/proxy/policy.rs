//! Политика доменов: белый список (водим напрямую) и чёрный (нужен прокси).
//!
//! Домен попадает в белый после успешной прямой проверки; в чёрный — после
//! транспортного сбоя, который похож на провайдерский фильтр. Политика
//! переживает перезапуск: следующий запуск сразу знает, какие домены надо
//! вести через прокси.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::pool::normalize_domain;

/// Сколько доменов помним. Больше — уже не «белый список», а мусорный кеш.
const MAX_DOMAINS: usize = 1024;
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Direct,
    Proxy,
}

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Route::Direct => "direct",
            Route::Proxy => "proxy",
        }
    }
}

struct DomainSet {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl DomainSet {
    fn new() -> Self {
        Self {
            set: HashSet::new(),
            order: VecDeque::new(),
        }
    }

    fn insert(&mut self, domain: &str) {
        let domain = normalize_domain(domain);
        if domain.is_empty() {
            return;
        }
        if self.set.insert(domain.clone()) {
            self.order.push_back(domain);
        }
        while self.order.len() > MAX_DOMAINS {
            if let Some(victim) = self.order.pop_front() {
                self.set.remove(&victim);
            }
        }
    }

    fn remove(&mut self, domain: &str) {
        let domain = normalize_domain(domain);
        if self.set.remove(&domain) {
            self.order.retain(|item: &String| item != &domain);
        }
    }

    fn contains(&self, domain: &str) -> bool {
        self.set.contains(&normalize_domain(domain))
    }

    fn from_list(list: Vec<String>) -> Self {
        let mut set = Self::new();
        for domain in list {
            set.insert(&domain);
        }
        set
    }

    fn to_list(&self) -> Vec<String> {
        self.order.iter().cloned().collect()
    }
}

pub struct Policy {
    direct: Mutex<DomainSet>,
    blocked: Mutex<DomainSet>,
    path: Option<PathBuf>,
    dirty: Mutex<(bool, Instant)>,
}

impl Policy {
    pub fn new(path: Option<PathBuf>) -> Arc<Self> {
        let policy = Arc::new(Self {
            direct: Mutex::new(DomainSet::new()),
            blocked: Mutex::new(DomainSet::new()),
            path,
            dirty: Mutex::new((false, Instant::now())),
        });
        policy.load();
        policy
    }

    pub fn is_direct(&self, domain: &str) -> bool {
        self.direct.lock().unwrap().contains(domain)
    }

    pub fn is_blocked(&self, domain: &str) -> bool {
        self.blocked.lock().unwrap().contains(domain)
    }

    /// Итоговый маршрут домена. Чёрный список сильнее белого: если домен
    /// сначала работал напрямую, а потом провайдер начал фильтровать, он
    /// обязан уйти через прокси.
    pub fn route(&self, domain: &str) -> Option<Route> {
        if self.is_blocked(domain) {
            return Some(Route::Proxy);
        }
        if self.is_direct(domain) {
            return Some(Route::Direct);
        }
        None
    }

    pub fn mark_direct(&self, domain: &str) {
        // Чёрный список не снимаем: успешное TLS-рукопожатие не доказывает,
        // что приложение получит ответ (фильтр может резать уже HTTP).
        // Блокировка снимается только явным подтверждением прямого запроса
        // на уровне приложения (`confirm_direct` при успешном fetch).
        self.direct.lock().unwrap().insert(domain);
        self.dirty.lock().unwrap().0 = true;
        self.save_if_due();
    }

    /// Прямой запрос приложения прошёл: домен точно обслуживается напрямую,
    /// поэтому снимаем прежнюю блокировку. Это сильнее фоновой TLS-проверки.
    pub fn mark_direct_confirmed(&self, domain: &str) {
        self.direct.lock().unwrap().insert(domain);
        self.blocked.lock().unwrap().remove(domain);
        self.dirty.lock().unwrap().0 = true;
        self.save_if_due();
    }

    pub fn mark_blocked(&self, domain: &str) {
        let domain = normalize_domain(domain);
        if domain.is_empty() {
            return;
        }
        self.blocked.lock().unwrap().insert(&domain);
        self.direct.lock().unwrap().remove(&domain);
        self.dirty.lock().unwrap().0 = true;
        self.save_if_due();
    }

    pub fn save_if_due(&self) {
        let due = {
            let dirty = self.dirty.lock().unwrap();
            dirty.0 && dirty.1.elapsed() >= SAVE_INTERVAL
        };
        if !due {
            return;
        }
        self.save();
    }

    /// Записать политику без ожидания интервала: вызывается на остановке
    /// и по завершении сканирования.
    pub fn flush(&self) {
        self.save();
    }

    /// (direct, blocked) для статуса. Гарды снимаются отдельными
    /// выражениями: иначе временный guard `direct` жил бы до конца tuple и
    /// мог пересечься с обратным порядком блокировок в `mark_blocked`.
    pub fn counts(&self) -> (usize, usize) {
        let direct = self.direct.lock().unwrap().set.len();
        let blocked = self.blocked.lock().unwrap().set.len();
        (direct, blocked)
    }

    pub fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        *self.dirty.lock().unwrap() = (false, Instant::now());

        // Снимки строго по отдельности: иначе guard `direct` удерживался бы
        // до конца struct-литерала, а `mark_blocked` берёт blocked → direct,
        // и два потока могли бы встать намертво.
        let direct = self.direct.lock().unwrap().to_list();
        let blocked = self.blocked.lock().unwrap().to_list();
        let stored = StoredPolicy {
            version: 1,
            direct,
            blocked,
        };

        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match serde_json::to_string_pretty(&stored) {
            Ok(text) => {
                let _ = fs::write(path, text);
            }
            Err(error) => log::warn!("proxy: policy serialization failed: {error}"),
        }
    }

    fn load(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        let Ok(stored) = serde_json::from_str::<StoredPolicy>(&text) else {
            log::warn!("proxy: domain policy cache is unreadable");
            return;
        };
        *self.direct.lock().unwrap() = DomainSet::from_list(stored.direct);
        *self.blocked.lock().unwrap() = DomainSet::from_list(stored.blocked);
        log::info!(
            "proxy: cached domains: {} direct, {} blocked",
            self.direct.lock().unwrap().set.len(),
            self.blocked.lock().unwrap().set.len()
        );
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPolicy {
    version: u32,
    direct: Vec<String>,
    blocked: Vec<String>,
}

/// Похож ли текст ошибки на провайдерский фильтр, а не на баг приложения.
///
/// Список намеренно покрывает DNS/TCP/TLS-сбои: DPI чаще всего рвёт
/// рукопожатие или подменяет DNS-ответ, а не отдаёт честный HTTP-код.
pub fn classify_transport_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    const MARKERS: &[&str] = &[
        "timed out",
        "timeout",
        "connection reset",
        "reset by peer",
        "connection refused",
        "network is unreachable",
        "no route to host",
        "tls",
        "certificate",
        "handshake",
        "failed to lookup",
        "dns",
        "unexpectedeof",
        "unexpected eof",
        "broken pipe",
        "connection closed",
        "connect error",
        "os error 101",
        "os error 104",
        "os error 111",
    ];
    MARKERS.iter().any(|marker: &&str| lower.contains(*marker))
}

/// HTTP-код, который может означать фильтр: 403 от провайдера/сайта,
/// 451 «недоступно по законным причинам», 407 от прокси.
pub fn is_suspicious_status(status: u16) -> bool {
    matches!(status, 403 | 407 | 451)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_beats_direct() {
        let policy = Policy::new(None);
        policy.mark_direct("example.com");
        assert_eq!(policy.route("example.com"), Some(Route::Direct));
        policy.mark_blocked("example.com");
        assert_eq!(policy.route("example.com"), Some(Route::Proxy));
        assert!(!policy.is_direct("example.com"));
    }

    #[test]
    fn confirmed_direct_unblocks_domain() {
        let policy = Policy::new(None);
        policy.mark_blocked("example.com");
        assert_eq!(policy.route("example.com"), Some(Route::Proxy));
        policy.mark_direct_confirmed("example.com");
        assert_eq!(policy.route("example.com"), Some(Route::Direct));
    }

    #[test]
    fn domain_set_is_bounded() {
        let mut set = DomainSet::new();
        for index in 0..(MAX_DOMAINS + 10) {
            set.insert(&format!("d{index}.example.com"));
        }
        assert_eq!(set.set.len(), MAX_DOMAINS);
        assert!(!set.contains("d0.example.com"));
    }

    #[test]
    fn classifies_transport_markers() {
        assert!(classify_transport_error("timed out reading response"));
        assert!(classify_transport_error("Connection reset by peer"));
        assert!(classify_transport_error("tls handshake failure"));
        assert!(!classify_transport_error("Invalid JSON response"));
        assert!(is_suspicious_status(403));
        assert!(!is_suspicious_status(404));
    }

    #[test]
    fn concurrent_mark_and_save_do_not_deadlock() {
        let dir = std::env::temp_dir().join(format!("pw-policy-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let policy = Policy::new(Some(dir.join("domains.json")));

        let saver = policy.clone();
        let writer = policy.clone();
        let direct_writer = policy.clone();
        let save_thread = std::thread::spawn(move || {
            for _ in 0..300 {
                saver.save();
            }
        });
        let mark_thread = std::thread::spawn(move || {
            for index in 0..300 {
                writer.mark_blocked(&format!("blocked{index}.example.com"));
            }
        });
        let direct_thread = std::thread::spawn(move || {
            for index in 0..300 {
                direct_writer.mark_direct_confirmed(&format!("direct{index}.example.com"));
            }
        });

        save_thread.join().expect("save thread");
        mark_thread.join().expect("mark thread");
        direct_thread.join().expect("direct thread");

        assert!(policy.is_blocked("blocked1.example.com"));
        assert!(policy.is_direct("direct1.example.com"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn policy_roundtrip() {
        let path = std::env::temp_dir().join(format!(
            "protewine-proxy-policy-{}.json",
            std::process::id()
        ));
        let policy = Policy::new(Some(path.clone()));
        policy.mark_direct("direct.example");
        policy.mark_blocked("blocked.example");
        policy.save();

        let reloaded = Policy::new(Some(path.clone()));
        assert_eq!(reloaded.route("direct.example"), Some(Route::Direct));
        assert_eq!(reloaded.route("blocked.example"), Some(Route::Proxy));
        let _ = fs::remove_file(path);
    }
}
