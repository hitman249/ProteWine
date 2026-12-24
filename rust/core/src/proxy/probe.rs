//! Опрос прокси пачками.
//!
//! Пакетное сканирование: кандидаты режутся на пачки по `batch_size` (по ТЗ
//! 500), каждый кандидат проверяется с жёстким дедлайном `timeout` (3 s).
//! Пачка не обрывается при достижении порога: сканер обязан дождаться всех
//! уже запущенных проверок, иначе рабочие прокси теряются из-за раннего
//! выхода.
//!
//! Дедлайн закрывает сокет отдельным сторожем: rustls делает несколько
//! чтений на рукопожатии, и обычный `set_read_timeout` на каждом чтении
//! растянул бы общий срок.

use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rustls::ClientConfig;

use super::model::{Candidate, ProxyProtocol, Target};
use super::tunnel::{self, verify_target};

/// Жёсткий дедлайн одной проверки — 3 секунды из ТЗ.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Размер пачки — 500 кандидатов из ТЗ.
pub const BATCH_SIZE: usize = 500;
/// Сколько проверок выполняется одновременно. Ровно размер пачки: все 500
/// кандидатов стартуют вместе, пачка укладывается в один таймаут 3 s.
/// Потоки дешёвые (стек 512 KB), а TLS-буферы живут только на время проверки.
pub const PROBE_WORKERS: usize = BATCH_SIZE;
/// Стек проверяющего потока: по умолчанию Rust резервирует 8 MB на поток,
/// и сотни потоков съели бы гигабайты виртуальной памяти впустую.
const PROBE_STACK: usize = 384 * 1024;

/// Сторож дедлайнов: держит копии сокетов и закрывает их в срок.
struct GuardItem {
    id: u64,
    at: Instant,
    socket: TcpStream,
}

struct GuardInner {
    items: Vec<GuardItem>,
    next_id: u64,
    stop: bool,
}

pub struct DeadlineGuard {
    inner: Mutex<GuardInner>,
    signal: Condvar,
}

impl DeadlineGuard {
    pub fn spawn() -> Arc<Self> {
        let guard = Arc::new(Self {
            inner: Mutex::new(GuardInner {
                items: Vec::new(),
                next_id: 0,
                stop: false,
            }),
            signal: Condvar::new(),
        });

        let worker = guard.clone();
        std::thread::Builder::new()
            .name("proxy-deadline".to_string())
            .spawn(move || worker.run())
            .expect("spawn deadline guard");

        guard
    }

    /// Поставить сокет на закрытие в `at`. Возвращает id для `forget`.
    pub fn watch(&self, socket: &TcpStream, at: Instant) -> Option<u64> {
        let clone = socket.try_clone().ok()?;
        let mut inner = self.inner.lock().unwrap();
        inner.next_id += 1;
        let id = inner.next_id;
        inner.items.push(GuardItem {
            id,
            at,
            socket: clone,
        });
        self.signal.notify_all();
        Some(id)
    }

    /// Проверка завершилась раньше дедлайна: сокет больше не держим, чтобы
    /// список сторожей не рос на сотни завершённых соединений.
    pub fn forget(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap();
        inner.items.retain(|item: &GuardItem| item.id != id);
    }

    pub fn stop(&self) {
        self.inner.lock().unwrap().stop = true;
        self.signal.notify_all();
    }

    fn run(&self) {
        loop {
            let mut guard = self.inner.lock().unwrap();
            if guard.stop {
                break;
            }

            let now = Instant::now();
            let mut keep: Vec<GuardItem> = Vec::with_capacity(guard.items.len());
            for item in std::mem::take(&mut guard.items) {
                if item.at <= now {
                    // shutdown не блокирует и закрывает сокет под ожидающим
                    // read/write проверяющего потока.
                    let _ = item.socket.shutdown(std::net::Shutdown::Both);
                } else {
                    keep.push(item);
                }
            }
            guard.items = keep;

            let next = guard.items.iter().map(|item: &GuardItem| item.at).min();
            guard = match next {
                Some(at) => {
                    let wait = at.saturating_duration_since(Instant::now());
                    self.signal
                        .wait_timeout(guard, wait)
                        .expect("deadline guard lock")
                        .0
                }
                None => self.signal.wait(guard).expect("deadline guard lock"),
            };
            drop(guard);
        }
    }
}

/// Держит регистрацию сторожа, пока живёт проверка.
struct GuardLease {
    guard: Arc<DeadlineGuard>,
    id: Option<u64>,
}

impl GuardLease {
    fn new(guard: Arc<DeadlineGuard>, socket: &TcpStream, at: Instant) -> Self {
        let id = guard.watch(socket, at);
        Self { guard, id }
    }
}

impl Drop for GuardLease {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.guard.forget(id);
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub candidate: Candidate,
    pub ok: bool,
    /// Протокол, который реально сработал.
    pub effective: ProxyProtocol,
    pub latency_ms: u64,
    pub error: Option<String>,
}

struct ProbeJob {
    candidate: Candidate,
    target: Target,
}

pub struct ProbePool {
    jobs: Mutex<Sender<ProbeJob>>,
    results: Mutex<Receiver<ProbeResult>>,
    /// Держим сторож только для остановки при drop пула: иначе его поток
    /// ждёт на condvar вечно, потому что сам держит `Arc<DeadlineGuard>`.
    guard: Arc<DeadlineGuard>,
}

impl Drop for ProbePool {
    fn drop(&mut self) {
        self.guard.stop();
    }
}

impl ProbePool {
    pub fn new(workers: usize, timeout: Duration) -> Arc<Self> {
        let (job_tx, job_rx): (Sender<ProbeJob>, Receiver<ProbeJob>) = mpsc::channel();
        let (result_tx, result_rx): (Sender<ProbeResult>, Receiver<ProbeResult>) = mpsc::channel();
        let guard = DeadlineGuard::spawn();
        let tls = http_profile::tls_config();
        let job_rx = Arc::new(Mutex::new(job_rx));

        for index in 0..workers {
            let job_rx = job_rx.clone();
            let result_tx = result_tx.clone();
            let guard = guard.clone();
            let tls = tls.clone();
            std::thread::Builder::new()
                .name(format!("proxy-probe-{index}"))
                .stack_size(PROBE_STACK)
                .spawn(move || {
                    loop {
                        let job = {
                            let receiver = job_rx.lock().unwrap();
                            receiver.recv()
                        };
                        let Ok(job) = job else {
                            break;
                        };
                        let started = Instant::now();
                        // Паника внутри проверки не должна съедать результат:
                        // иначе `probe_batch` будет ждать ответа, который уже
                        // никто не пришлёт, и текущая пачка зависнет.
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            run_probe(&job, &guard, tls.clone(), timeout)
                        }))
                        .unwrap_or_else(|_| ProbeResult {
                            candidate: job.candidate.clone(),
                            ok: false,
                            effective: job.candidate.protocol,
                            latency_ms: started.elapsed().as_millis() as u64,
                            error: Some("probe panicked".to_string()),
                        });
                        if result_tx.send(result).is_err() {
                            break;
                        }
                    }
                })
                .expect("spawn probe worker");
        }

        Arc::new(Self {
            jobs: Mutex::new(job_tx),
            results: Mutex::new(result_rx),
            guard,
        })
    }

    /// Проверить пачку целиком. Возвращает результат каждой проверки:
    /// сканер решает, сколько из них рабочих.
    pub fn probe_batch(&self, target: &Target, candidates: Vec<Candidate>) -> Vec<ProbeResult> {
        if candidates.is_empty() {
            return Vec::new();
        }

        {
            let jobs = self.jobs.lock().unwrap();
            for candidate in candidates.iter() {
                let _ = jobs.send(ProbeJob {
                    candidate: candidate.clone(),
                    target: target.clone(),
                });
            }
        }

        let mut results: Vec<ProbeResult> = Vec::with_capacity(candidates.len());
        let receiver = self.results.lock().unwrap();
        for _ in 0..candidates.len() {
            match receiver.recv() {
                Ok(result) => results.push(result),
                Err(_) => break,
            }
        }
        results
    }
}

fn run_probe(
    job: &ProbeJob,
    guard: &Arc<DeadlineGuard>,
    tls: Arc<ClientConfig>,
    timeout: Duration,
) -> ProbeResult {
    let started = Instant::now();
    let deadline = started + timeout;

    let outcome: Result<(ProxyProtocol, Duration), String> = (|| {
        let socket = tunnel::connect_proxy(&job.candidate.endpoint, deadline)?;
        // Сторож закрывает сокет по дедлайну; таймауты — запасной вариант,
        // если `try_clone` для сторожа не удался.
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("deadline exceeded".to_string());
        }
        let _ = socket.set_read_timeout(Some(remaining));
        let _ = socket.set_write_timeout(Some(remaining));
        let lease = GuardLease::new(guard.clone(), &socket, deadline);

        let (transport, effective) = tunnel::open_tunnel(
            socket,
            &job.candidate.endpoint,
            job.candidate.protocol,
            &job.target,
            deadline,
        )?;

        verify_target(transport, &job.target, deadline, tls)?;
        // Если сторож сработал с задержкой, запоздавший успех всё равно
        // не считается: проверка обязана уложиться в timeout.
        if started.elapsed() > timeout {
            return Err("probe completed after deadline".to_string());
        }
        drop(lease);
        Ok((effective, started.elapsed()))
    })();

    match outcome {
        Ok((effective, latency)) => ProbeResult {
            candidate: job.candidate.clone(),
            ok: true,
            effective,
            latency_ms: latency.as_millis() as u64,
            error: None,
        },
        Err(error) => ProbeResult {
            candidate: job.candidate.clone(),
            ok: false,
            effective: job.candidate.protocol,
            latency_ms: started.elapsed().as_millis() as u64,
            error: Some(error),
        },
    }
}

/// Проверить прямую доступность цели. Используется политикой домена:
/// TCP-коннект ничего не говорит о TLS-фильтре провайдера, поэтому решаем
/// по рукопожатию с проверкой сертификата и запросу.
pub fn check_direct(target: &Target, timeout: Duration) -> tunnel::DirectCheck {
    tunnel::check_direct(target, timeout, http_profile::tls_config())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::thread;

    /// Проверка дедлайна: прокси принимает TCP, но молчит. Сторож обязан
    /// закрыть сокет за 3 s, а не ждать системный таймаут.
    #[test]
    fn deadline_guard_closes_silent_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("addr");
        let _server = thread::spawn(move || {
            let _ = listener.accept();
            thread::sleep(Duration::from_secs(10));
        });

        let guard = DeadlineGuard::spawn();
        let socket = TcpStream::connect(address).expect("connect");
        let deadline = Instant::now() + Duration::from_millis(200);
        let lease = GuardLease::new(guard.clone(), &socket, deadline);

        let mut buffer = [0u8; 1];
        let started = Instant::now();
        let result = socket.peer_addr().map(|_| ());
        assert!(result.is_ok());
        // Чтение разблокируется закрытием сокета сторожем.
        let _ = (&socket).read(&mut buffer);
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(lease);
        guard.stop();
    }
}
