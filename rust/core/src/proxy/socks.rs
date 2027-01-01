//! Локальный SOCKS5-сервер на 127.0.0.1.
//!
//! Зачем: внешние программы (`wine`, `curl`, скрипты установки) получают
//! `ALL_PROXY=socks5h://127.0.0.1:<port>` и весь их трафик идёт через один
//! локальный вход. Сервер сам решает, вести соединение напрямую или через
//! найденный прокси, балансирует upstream'ы между соединениями и переживает
//! отвал прокси, не обрывая клиента на этапе установки туннеля.
//!
//! Что не обещается: восстановление уже текущего TLS-потока после того, как
//! сервер успел отдать данные клиенту. Для произвольного TCP это
//! невозможно без знания протокола приложения. Поэтому failover выполняется
//! до первой порции данных от цели: клиентские байты (ClientHello и запрос)
//! буферизуются и переигрываются через другой прокси. Это покрывает
//! подавляющее большинство отвалов бесплатных прокси.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::io::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::model::Target;
use super::pool::Lease;
use super::tunnel::{self, ReadStep, Transport};

/// Локальный порт из ТЗ.
pub const DEFAULT_PORT: u16 = 11088;
/// Больше соединений одновременно — не держим: бесплатные прокси не любят
/// сотни параллельных туннелей, а память сервера не бесконечна.
const MAX_CLIENTS: usize = 192;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// Сколько ждём установки upstream-туннеля до ответа клиенту.
const ESTABLISH_TIMEOUT: Duration = Duration::from_secs(12);
/// Сколько разных прокси пробуем на одно соединение.
const MAX_UPSTREAM_ATTEMPTS: usize = 5;
/// Ожидание появления прокси, когда пул ещё пуст.
const WAIT_FOR_PROXY: Duration = Duration::from_secs(6);
const DIRECT_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
/// Бюджет прямого TCP-подключения (включая DNS) до перехода на прокси.
/// Раньше прямой путь мог занять весь 12-секундный `ESTABLISH_TIMEOUT` на
/// провайдерский DNS-timeout, и на перебор прокси не оставалось времени:
/// первая картинка галереи падала по 30-секундному таймауту HTTP-клиента.
#[cfg(not(test))]
const DIRECT_CONNECT_BUDGET: Duration = Duration::from_secs(7);
#[cfg(test)]
const DIRECT_CONNECT_BUDGET: Duration = Duration::from_millis(250);
/// Сколько ждём первый байт цели после отправки клиентского запроса (как на
/// прямом пути, так и через upstream-прокси), прежде чем переиграть запрос.
/// Обычный TLS отвечает ServerHello за десятки миллисекунд; 7 s не задерживают
/// рабочий путь, а зависший под фильтром или на плохом прокси поток не ждёт
/// 30-секундного таймаута HTTP-клиента и получает новый upstream.
#[cfg(not(test))]
const FIRST_RESPONSE_TIMEOUT: Duration = Duration::from_secs(7);
#[cfg(test)]
const FIRST_RESPONSE_TIMEOUT: Duration = Duration::from_millis(800);
/// Верхняя граница на одну попытку upstream в `establish_proxy`: один
/// зависший прокси не должен съедать весь 12-секундный бюджет и лишать
/// соединение шанса перебрать следующие точки пула.
#[cfg(not(test))]
const PROXY_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(test)]
const PROXY_ATTEMPT_TIMEOUT: Duration = Duration::from_millis(250);
/// Буфер переигрывания клиентских байтов до первого ответа цели.
const MAX_REPLAY: usize = 256 * 1024;
/// Простой relay.
const RELAY_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const RELAY_BUFFER: usize = 64 * 1024;
/// Клиент, который перестал читать ответ, не должен вечно держать поток.
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// Стек клиентского потока: relay держит буферы на куче, глубокий стек не нужен.
const CLIENT_STACK: usize = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteDecision {
    Direct,
    Proxy,
}

/// Всё, что серверу нужно от приложения-маршрутизатора. Отдельный trait
/// позволяет тестировать relay без живого сканера и пула.
pub trait SocksRouter: Send + Sync {
    fn decide(&self, host: &str, port: u16) -> RouteDecision;
    /// Запустить поиск прокси для цели (неблокирующе).
    fn ensure(&self, host: &str, port: u16);
    /// Подождать появления хотя бы одного прокси для цели.
    fn wait_for_proxy(&self, host: &str, port: u16, max: Duration) -> bool;
    fn lease(&self, host: &str) -> Option<Lease>;
    /// Прямое соединение установлено: маршрутизатор может проверить домен
    /// фоновым TLS-рукопожатием и обновить политику.
    fn direct_connected(&self, host: &str, port: u16);
    /// Прямое соединение не удалось: домен можно пометить как проблемный.
    fn direct_failed(&self, host: &str, port: u16);
    /// Отвал upstream на уже установленном соединении.
    fn proxy_failed(&self, host: &str, port: u16);
}

pub struct SocksServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl SocksServer {
    pub fn start(port: u16, router: Arc<dyn SocksRouter>) -> io::Result<Self> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));

        let stop_for_thread = stop.clone();
        let active_for_thread = active.clone();
        let handle = std::thread::Builder::new()
            .name("proxy-socks".to_string())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if stop_for_thread.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut client) = incoming else {
                        continue;
                    };

                    // Повторная проверка: соединение-будильник из `stop()`
                    // не должно стать клиентом с пустым handshake.
                    if stop_for_thread.load(Ordering::Acquire) {
                        let _ = client.shutdown(std::net::Shutdown::Both);
                        break;
                    }

                    if active_for_thread.fetch_add(1, Ordering::AcqRel) >= MAX_CLIENTS {
                        active_for_thread.fetch_sub(1, Ordering::AcqRel);
                        let _ = client.shutdown(std::net::Shutdown::Both);
                        continue;
                    }

                    let router = router.clone();
                    let active = active_for_thread.clone();
                    let own = addr;
                    let result = std::thread::Builder::new()
                        .name("proxy-socks-client".to_string())
                        .stack_size(CLIENT_STACK)
                        .spawn(move || {
                            let _ = handle_client(&mut client, router.as_ref(), own);
                            active.fetch_sub(1, Ordering::AcqRel);
                        });
                    if result.is_err() {
                        active_for_thread.fetch_sub(1, Ordering::AcqRel);
                    }
                }
            })?;

        Ok(Self {
            addr,
            stop,
            active,
            handle: Mutex::new(Some(handle)),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn active_clients(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        // accept() блокируется; соединение к себе его будит, после чего
        // цикл видит флаг и выходит.
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.lock().unwrap().take() {
            let _ = handle.join();
        }
    }
}

fn handle_client(
    client: &mut TcpStream,
    router: &dyn SocksRouter,
    own: SocketAddr,
) -> io::Result<()> {
    client.set_nodelay(true)?;
    client.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    client.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;

    read_greeting(client)?;

    // Только CONNECT: локальный сервер — транспорт, а не полноценный SOCKS
    // с UDP ASSOCIATE.
    let (host, port) = read_request(client)?;

    // Цель — сам локальный прокси: relay замкнулся бы на себя.
    if port == own.port() && matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        send_reply(client, 0x02)?;
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socks5: target is the local proxy itself",
        ));
    }

    client.set_read_timeout(None)?;
    client.set_write_timeout(Some(CLIENT_WRITE_TIMEOUT))?;

    let route = router.decide(&host, port);
    let deadline = Instant::now() + ESTABLISH_TIMEOUT;

    let established: Option<(Transport, Option<Lease>)> = match route {
        RouteDecision::Direct => establish_direct(router, &host, port, deadline),
        RouteDecision::Proxy => match establish_proxy(router, &host, port, deadline) {
            Ok((transport, lease)) => Some((transport, Some(lease))),
            Err(error) => {
                log::debug!("proxy: upstream to {host}:{port} failed: {error}");
                // Для явно проксируемого домена не откатываемся напрямую:
                // именно такой обход и создавал зависший TLS и осцилляцию
                // политики. Клиент получит ошибку и повторит запрос, а пул
                // успеет пересканироваться.
                None
            }
        },
    };

    let Some((transport, lease)) = established else {
        send_reply(client, 0x01)?;
        return Ok(());
    };

    send_reply(client, 0x00)?;
    // Таймауты были нужны только на установку туннеля.
    transport.clear_timeouts();
    // Прямое соединение и upstream-прокси переигрываются до первого байта
    // ответа цели: провайдерский фильтр или плохой прокси могут принять TCP,
    // но молчать на TLS ClientHello.
    let watch_first_response = matches!(port, 80 | 443) && !Target::new(host.clone(), port).is_local();
    relay(client, transport, lease, router, &host, port, watch_first_response);
    Ok(())
}

/// Прямое соединение. Возвращает `None`, если не удалось и прокси нет
/// (или наоборот — в зависимости от того, что было доступно).
fn establish_direct(
    router: &dyn SocksRouter,
    host: &str,
    port: u16,
    deadline: Instant,
) -> Option<(Transport, Option<Lease>)> {
    let direct_deadline = deadline.min(Instant::now() + DIRECT_CONNECT_BUDGET);
    match connect_direct(host, port, direct_deadline) {
        Ok(socket) => {
            router.direct_connected(host, port);
            Some((Transport::plain(socket), None))
        }
        Err(error) => {
            log::debug!("proxy: direct {host}:{port} failed: {error}");
            router.direct_failed(host, port);
            router.ensure(host, port);
            // Прямой путь уже потратил свой короткий бюджет. Прокси-пути
            // даём отдельный ESTABLISH_TIMEOUT: сканер успеет проверить
            // кеш пула, а локальный SOCKS — установить upstream-туннель
            // раньше, чем HTTP-клиент (30 s) отменит запрос.
            let proxy_deadline = deadline.max(Instant::now() + ESTABLISH_TIMEOUT);
            establish_proxy(router, host, port, proxy_deadline)
                .ok()
                .map(|(transport, lease)| (transport, Some(lease)))
        }
    }
}

/// Установить upstream-туннель с перебором прокси и обновлением статистики.
fn establish_proxy(
    router: &dyn SocksRouter,
    host: &str,
    port: u16,
    deadline: Instant,
) -> Result<(Transport, Lease), String> {
    let target = Target::new(host.to_string(), port);
    let mut attempts = 0usize;
    let mut last_error = String::from("no proxy available");

    router.ensure(host, port);

    while attempts < MAX_UPSTREAM_ATTEMPTS {
        let now = Instant::now();
        if now >= deadline {
            break;
        }

        let Some(mut lease) = router.lease(host) else {
            if !router.wait_for_proxy(
                host,
                port,
                WAIT_FOR_PROXY.min(deadline.saturating_duration_since(now)),
            ) {
                break;
            }
            // Пул мог сообщить «ready», но все точки в паузе: без паузы
            // получился бы busy-loop до дедлайна.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };

        let endpoint = lease.endpoint();
        let protocol = lease.protocol();
        if endpoint.port == 0 {
            lease.failure();
            break;
        }

        attempts += 1;
        let started = Instant::now();
        let attempt_deadline = deadline.min(started + PROXY_ATTEMPT_TIMEOUT);

        let socket = match tunnel::connect_proxy(&endpoint, attempt_deadline) {
            Ok(socket) => socket,
            Err(error) => {
                lease.failure();
                last_error = error;
                continue;
            }
        };

        // У серверного туннеля нет сторожа дедлайнов сканера, поэтому
        // ограничиваем чтение/запись остатком бюджета попытки: прокси, который
        // принял TCP и молчит, не должен держать клиента вечно и съедать
        // попытки на другие точки пула.
        let remaining = attempt_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            lease.failure();
            last_error = "deadline exceeded".to_string();
            break;
        }
        let _ = socket.set_read_timeout(Some(remaining));
        let _ = socket.set_write_timeout(Some(remaining));

        match tunnel::open_tunnel(socket, &endpoint, protocol, &target, attempt_deadline) {
            Ok((transport, effective)) => {
                lease.success(started.elapsed(), effective);
                return Ok((transport, lease));
            }
            Err(error) => {
                lease.failure();
                last_error = error;
            }
        }
    }

    // Все попытки исчерпаны: пул мог полностью деградировать. Сообщаем
    // маршрутизатору, чтобы он при необходимости запустил пересканирование.
    router.proxy_failed(host, port);
    Err(last_error)
}

fn connect_direct(host: &str, port: u16, deadline: Instant) -> Result<TcpStream, String> {
    let addresses = tunnel::resolve_host(host, port, deadline)
        .map_err(|error| format!("resolve {host}: {error}"))?;
    let mut last_error = String::from("no address");
    for address in &addresses {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let timeout = remaining.min(DIRECT_ATTEMPT_TIMEOUT);
        match TcpStream::connect_timeout(address, timeout) {
            Ok(socket) => {
                let _ = socket.set_nodelay(true);
                return Ok(socket);
            }
            Err(error) => last_error = error.to_string(),
        }
    }
    Err(last_error)
}

/// SOCKS5 greeting от клиента. Локальный сервер принимает только no-auth:
/// клиент и сервер на одной машине.
fn read_greeting(client: &mut TcpStream) -> io::Result<()> {
    let mut header = [0u8; 2];
    client.read_exact(&mut header)?;
    if header[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("socks5 greeting: bad version {}", header[0]),
        ));
    }
    let methods = header[1] as usize;
    let mut list = vec![0u8; methods];
    client.read_exact(&mut list)?;
    if !list.contains(&0x00) {
        client.write_all(&[0x05, 0xff])?;
        client.flush()?;
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "socks5: client does not offer no-auth method",
        ));
    }
    // 0x00 — no authentication.
    client.write_all(&[0x05, 0x00])?;
    client.flush()
}

/// SOCKS5 CONNECT-запрос: возвращает host/port. Поддерживаются IPv4, IPv6 и
/// доменное имя (socks5h — имя резолвит уже локальный сервер).
fn read_request(client: &mut TcpStream) -> io::Result<(String, u16)> {
    let mut header = [0u8; 4];
    client.read_exact(&mut header)?;
    if header[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "socks5 request: bad version",
        ));
    }
    if header[1] != 0x01 {
        // 0x07 — command not supported.
        send_reply(client, 0x07)?;
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "socks5: only CONNECT",
        ));
    }
    if header[2] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "socks5: bad reserved byte",
        ));
    }

    let host = match header[3] {
        0x01 => {
            let mut raw = [0u8; 4];
            client.read_exact(&mut raw)?;
            std::net::Ipv4Addr::from(raw).to_string()
        }
        0x04 => {
            let mut raw = [0u8; 16];
            client.read_exact(&mut raw)?;
            std::net::Ipv6Addr::from(raw).to_string()
        }
        0x03 => {
            let mut length = [0u8; 1];
            client.read_exact(&mut length)?;
            let mut raw = vec![0u8; length[0] as usize];
            client.read_exact(&mut raw)?;
            String::from_utf8_lossy(&raw).into_owned()
        }
        atyp => {
            send_reply(client, 0x08)?;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("socks5: unknown atyp {atyp}"),
            ));
        }
    };

    let mut raw_port = [0u8; 2];
    client.read_exact(&mut raw_port)?;
    let port = u16::from_be_bytes(raw_port);

    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 || port == 0 {
        send_reply(client, 0x01)?;
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "socks5: bad target",
        ));
    }

    Ok((host, port))
}

fn send_reply(client: &mut TcpStream, code: u8) -> io::Result<()> {
    // BND.ADDR/BND.PORT: 0.0.0.0:0 — адрес не раскрываем.
    let reply = [0x05, code, 0x00, 0x01, 0, 0, 0, 0, 0, 0];
    client.write_all(&reply)?;
    client.flush()
}

/// Двунаправленный relay через `poll`. Один поток на соединение, TLS
/// верхнего слоя читается шагами.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelayRecovery {
    Retried,
    Failed,
    Impossible,
}

/// Состояние одного клиентского relay. Вынесено в структуру, чтобы failover
/// из любого места цикла обновлял lifecycle transport/lease в одном методе,
/// а не повторял одинаковый блок в каждой ветке `poll`.
struct Relay<'a> {
    client: &'a mut TcpStream,
    transport: Transport,
    lease: Option<Lease>,
    router: &'a dyn SocksRouter,
    host: &'a str,
    port: u16,
    replay: Vec<u8>,
    delivered: bool,
    client_open: bool,
    upstream_failed: bool,
    proxy_mode: bool,
    watch_first_response: bool,
    first_response_deadline: Option<Instant>,
    client_buffer: Vec<u8>,
    tunnel_buffer: Vec<u8>,
}

impl Relay<'_> {
    /// Переиграть байты клиента через новый upstream. `Impossible` означает,
    /// что ответ уже начал идти клиенту (или буфер слишком велик) и
    /// произвольный TCP восстановить нельзя; `Failed` — перебор прокси не дал
    /// живого туннеля.
    fn try_failover(&mut self) -> RelayRecovery {
        let direct = !self.proxy_mode;
        if self.delivered
            || self.replay.len() > MAX_REPLAY
            || (direct && self.replay.is_empty())
        {
            return RelayRecovery::Impossible;
        }

        // Старую аренду забираем из relay: иначе её ошибка засчитается ещё
        // раз в конце relay, а новый прокси уже выбран.
        if let Some(mut old_lease) = self.lease.take() {
            old_lease.failure();
        }

        let Some((new_transport, new_lease)) = failover(
            self.router,
            self.host,
            self.port,
            &self.replay,
            self.delivered,
            direct,
        ) else {
            return RelayRecovery::Failed;
        };

        self.transport = new_transport;
        self.lease = new_lease;
        self.proxy_mode = true;
        // Следим за первым ответом только там, где это было нужно до
        // failover: веб-порты/прямой путь. Внешний прокси на произвольном
        // протоколе (SSH и т.п.) не должен получать 7-секундный watchdog.
        self.first_response_deadline = if self.watch_first_response
            && !self.replay.is_empty()
        {
            Some(Instant::now() + FIRST_RESPONSE_TIMEOUT)
        } else {
            None
        };
        RelayRecovery::Retried
    }

    /// Вернуть `true`, если соединение переиграно и цикл relay продолжается.
    fn recover_or_fail(&mut self) -> bool {
        match self.try_failover() {
            RelayRecovery::Retried => true,
            RelayRecovery::Failed => false,
            RelayRecovery::Impossible => {
                // Ответ уже пошёл клиенту (или буфер переполнен): переиграть
                // TLS-состояние нельзя. Аренду и `proxy_failed` обработает
                // завершение relay по флагу `upstream_failed`.
                if self.proxy_mode {
                    self.upstream_failed = true;
                }
                false
            }
        }
    }

    fn mark_delivered(&mut self) {
        self.delivered = true;
        self.replay.clear();
        self.watch_first_response = false;
        self.first_response_deadline = None;
    }

    fn relay_timeout_ms(&self) -> i32 {
        let mut timeout_ms = RELAY_IDLE_TIMEOUT.as_millis() as i32;
        if !self.delivered
            && self.watch_first_response
            && let Some(deadline) = self.first_response_deadline
        {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let remaining_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
            timeout_ms = timeout_ms.min(remaining_ms);
        }
        timeout_ms.max(0)
    }

    fn run(mut self) {
        loop {
            let response_watchdog_due = !self.delivered
                && self.watch_first_response
                && self
                    .first_response_deadline
                    .is_some_and(|deadline: Instant| deadline <= Instant::now());
            if response_watchdog_due {
                if self.recover_or_fail() {
                    continue;
                }
                break;
            }

            // TLS-слой мог прочитать больше одного record: остаток plaintext
            // лежит в его буфере и не будит poll. Вычерпываем до poll.
            match self.transport.pending_plaintext() {
                Ok(pending) if pending > 0 => {
                    match self.transport.step_read(&mut self.tunnel_buffer) {
                        Ok(ReadStep::Data(read)) => {
                            self.mark_delivered();
                            if let Err(error) = self.client.write_all(&self.tunnel_buffer[..read]) {
                                log::debug!("proxy: client write failed: {error}");
                                break;
                            }
                            continue;
                        }
                        Ok(ReadStep::Pending) => continue,
                        Ok(ReadStep::Eof) => {
                            // Прокси/цель закрыли соединение до первого байта:
                            // клиент ничего не получил, можно переиграть запрос
                            // через прокси (в том числе с прямого пути).
                            if !self.delivered
                                && (self.proxy_mode || self.watch_first_response)
                                && self.recover_or_fail()
                            {
                                continue;
                            }
                            let _ = self.client.shutdown(std::net::Shutdown::Write);
                            break;
                        }
                        Err(error) => {
                            log::debug!(
                                "proxy: upstream read failed for {}:{}: {error}",
                                self.host,
                                self.port
                            );
                            if (self.proxy_mode || self.watch_first_response)
                                && self.recover_or_fail()
                            {
                                continue;
                            }
                            break;
                        }
                    }
                }
                Err(error) => {
                    log::debug!(
                        "proxy: upstream tls state failed for {}:{}: {error}",
                        self.host,
                        self.port
                    );
                    self.upstream_failed = true;
                    break;
                }
                _ => {}
            }

            let mut fds = [
                libc::pollfd {
                    fd: self.client.as_raw_fd(),
                    events: if self.client_open {
                        libc::POLLIN as i16
                    } else {
                        0
                    },
                    revents: 0,
                },
                libc::pollfd {
                    fd: self.transport.fd(),
                    events: libc::POLLIN as i16,
                    revents: 0,
                },
            ];

            let timeout_ms = self.relay_timeout_ms();
            let result = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout_ms) };
            if result < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if result == 0 {
                // Простой: обе стороны молчат дольше 120 s. Если идёт ожидание
                // первого ответа, poll мог проснуться на долю миллисекунды
                // раньше дедлайна: пересчитываем остаток на следующем круге.
                if !self.delivered
                    && self.watch_first_response
                    && self.first_response_deadline.is_some()
                {
                    continue;
                }
                break;
            }

            let client_events = fds[0].revents;
            let tunnel_events = fds[1].revents;

            if client_events & (libc::POLLERR | libc::POLLNVAL) != 0 {
                break;
            }

            if self.client_open && client_events & (libc::POLLIN | libc::POLLHUP) != 0 {
                let read = match self.client.read(&mut self.client_buffer) {
                    Ok(0) => {
                        self.client_open = false;
                        self.transport.shutdown_write();
                        0
                    }
                    Ok(read) => read,
                    Err(error) => {
                        log::debug!("proxy: client read failed: {error}");
                        break;
                    }
                };

                if read > 0 {
                    if !self.delivered {
                        if self.watch_first_response && self.first_response_deadline.is_none() {
                            self.first_response_deadline =
                                Some(Instant::now() + FIRST_RESPONSE_TIMEOUT);
                        }
                        if self.replay.len() + read <= MAX_REPLAY {
                            self.replay.extend_from_slice(&self.client_buffer[..read]);
                        } else {
                            // Слишком длинный pre-response поток: переиграть
                            // его целиком через новый прокси уже нельзя.
                            self.mark_delivered();
                        }
                    }
                    let write_failed = self
                        .transport
                        .write_all(&self.client_buffer[..read])
                        .err();
                    if let Some(error) = write_failed {
                        log::debug!(
                            "proxy: upstream write failed for {}:{}: {error}",
                            self.host,
                            self.port
                        );
                        if (self.proxy_mode || self.watch_first_response)
                            && self.recover_or_fail()
                        {
                            continue;
                        }
                        break;
                    }
                }
            }

            if tunnel_events & (libc::POLLERR | libc::POLLNVAL) != 0 {
                log::debug!("proxy: upstream poll error for {}:{}", self.host, self.port);
                if (self.proxy_mode || self.watch_first_response) && self.recover_or_fail() {
                    continue;
                }
                break;
            }

            if tunnel_events & (libc::POLLIN | libc::POLLHUP) != 0 {
                match self.transport.step_read(&mut self.tunnel_buffer) {
                    Ok(ReadStep::Data(read)) => {
                        self.mark_delivered();
                        if let Err(error) = self.client.write_all(&self.tunnel_buffer[..read]) {
                            log::debug!("proxy: client write failed: {error}");
                            break;
                        }
                    }
                    Ok(ReadStep::Pending) => {}
                    Ok(ReadStep::Eof) => {
                        if !self.delivered
                            && (self.proxy_mode || self.watch_first_response)
                            && self.recover_or_fail()
                        {
                            continue;
                        }
                        // Цель/прокси закрыли поток: отдаём клиенту FIN, данные
                        // уже записаны выше.
                        let _ = self.client.shutdown(std::net::Shutdown::Write);
                        break;
                    }
                    Err(error) => {
                        log::debug!(
                            "proxy: upstream read failed for {}:{}: {error}",
                            self.host,
                            self.port
                        );
                        if (self.proxy_mode || self.watch_first_response)
                            && self.recover_or_fail()
                        {
                            continue;
                        }
                        break;
                    }
                }
            }
        }

        if self.upstream_failed {
            if let Some(lease) = self.lease.as_mut() {
                lease.failure();
            }
            self.router.proxy_failed(self.host, self.port);
        }
    }
}

/// Двунаправленный relay через `poll`. Один поток на соединение, TLS
/// верхнего слоя читается шагами.
fn relay(
    client: &mut TcpStream,
    transport: Transport,
    lease: Option<Lease>,
    router: &dyn SocksRouter,
    host: &str,
    port: u16,
    watch_first_response: bool,
) {
    let proxy_mode = lease.is_some();
    Relay {
        client,
        transport,
        lease,
        router,
        host,
        port,
        replay: Vec::with_capacity(8192),
        delivered: false,
        client_open: true,
        upstream_failed: false,
        proxy_mode,
        watch_first_response,
        first_response_deadline: None,
        client_buffer: vec![0u8; RELAY_BUFFER],
        tunnel_buffer: vec![0u8; RELAY_BUFFER],
    }
    .run();
}

/// Переустановить туннель до первой порции данных от цели и переиграть
/// клиентские байты. Возвращает новый туннель и аренду.
fn failover(
    router: &dyn SocksRouter,
    host: &str,
    port: u16,
    replay: &[u8],
    delivered: bool,
    direct: bool,
) -> Option<(Transport, Option<Lease>)> {
    if delivered || replay.len() > MAX_REPLAY || (direct && replay.is_empty()) {
        return None;
    }
    if direct {
        // Прямой путь не отдал ни байта ответа: помечаем домен проблемным,
        // запускаем автопоиск и переигрываем уже отправленные клиентом байты.
        router.direct_failed(host, port);
    }

    // Прямому пути нужен запас на сканер (около 3.5 s), прокси-путь обычно
    // переключается на другой upstream сразу.
    let budget = if direct {
        ESTABLISH_TIMEOUT
    } else {
        ESTABLISH_TIMEOUT / 2
    };
    let deadline = Instant::now() + budget;
    match establish_proxy(router, host, port, deadline) {
        Ok((mut transport, mut lease)) => {
            if let Err(error) = transport.write_all(replay) {
                log::debug!("proxy: replay to new upstream failed: {error}");
                lease.failure();
                router.proxy_failed(host, port);
                return None;
            }
            // Установочный дедлайн не должен стать таймаутом relay.
            transport.clear_timeouts();
            Some((transport, Some(lease)))
        }
        Err(error) => {
            log::debug!("proxy: failover for {host}:{port} failed: {error}");
            router.proxy_failed(host, port);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    struct DirectRouter {
        ensure_called: AtomicBool,
    }

    impl SocksRouter for DirectRouter {
        fn decide(&self, _host: &str, _port: u16) -> RouteDecision {
            RouteDecision::Direct
        }
        fn ensure(&self, _host: &str, _port: u16) {
            self.ensure_called.store(true, Ordering::Release);
        }
        fn wait_for_proxy(&self, _host: &str, _port: u16, _max: Duration) -> bool {
            false
        }
        fn lease(&self, _host: &str) -> Option<Lease> {
            None
        }
        fn direct_connected(&self, _host: &str, _port: u16) {}
        fn direct_failed(&self, _host: &str, _port: u16) {}
        fn proxy_failed(&self, _host: &str, _port: u16) {}
    }

    /// Сквозной тест: SOCKS5-клиент -> локальный сервер -> прямой TCP-эхо.
    #[test]
    fn relays_direct_socks_connection() {
        let echo = TcpListener::bind("127.0.0.1:0").expect("bind echo");
        let echo_addr = echo.local_addr().expect("echo addr");
        std::thread::spawn(move || {
            let (mut stream, _) = echo.accept().expect("accept");
            let mut buffer = [0u8; 64];
            let read = stream.read(&mut buffer).expect("echo read");
            stream.write_all(&buffer[..read]).expect("echo write");
        });

        let router = Arc::new(DirectRouter {
            ensure_called: AtomicBool::new(false),
        });
        let server = SocksServer::start(0, router).expect("start socks");
        let addr = server.addr();

        let mut client = TcpStream::connect(addr).expect("connect socks");
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        client.write_all(&[0x05, 0x01, 0x00]).expect("greeting");
        let mut reply = [0u8; 2];
        client.read_exact(&mut reply).expect("method reply");
        assert_eq!(reply, [0x05, 0x00]);

        let mut request = vec![0x05, 0x01, 0x00, 0x01];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&echo_addr.port().to_be_bytes());
        client.write_all(&request).expect("request");

        let mut connect_reply = [0u8; 10];
        client
            .read_exact(&mut connect_reply)
            .expect("connect reply");
        assert_eq!(connect_reply[1], 0x00);

        client.write_all(b"ping").expect("payload");
        let mut echo_reply = [0u8; 4];
        client.read_exact(&mut echo_reply).expect("relay reply");
        assert_eq!(&echo_reply, b"ping");

        server.stop();
    }

    #[derive(Clone, Copy)]
    enum FakeMode {
        /// Ответить на CONNECT и сразу закрыть соединение.
        Close,
        /// Ответить на CONNECT и отразить 4 байта клиента.
        Echo,
        /// Ответить на CONNECT, принять запрос и молчать: прокси жив на
        /// этапе установки, но не проводит данные к цели.
        Silent,
        /// Ответить на CONNECT, принять запрос, подождать 900 ms и вернуть
        /// его: проверка, что watchdog первого ответа не срабатывает на
        /// не-веб-портах после failover.
        DelayedEcho,
        /// Принять TCP и молчать уже на SOCKS-greeting: connect/read stall.
        GreetingHang,
    }

    fn spawn_fake_socks(mode: FakeMode) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").expect("fake proxy bind");
        let address = listener.local_addr().expect("fake addr");
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("fake accept");
            if matches!(mode, FakeMode::GreetingHang) {
                // Держим TCP открытым, но не отвечаем на SOCKS greeting:
                // установка обязана уложиться в PROXY_ATTEMPT_TIMEOUT.
                std::thread::sleep(Duration::from_secs(5));
                return;
            }
            let mut header = [0u8; 2];
            stream.read_exact(&mut header).expect("greeting");
            let mut methods = vec![0u8; header[1] as usize];
            stream.read_exact(&mut methods).expect("methods");
            stream.write_all(&[0x05, 0x00]).expect("method reply");

            let mut request = [0u8; 4];
            stream.read_exact(&mut request).expect("request");
            let addr_len = match request[3] {
                0x01 => 4,
                0x04 => 16,
                0x03 => {
                    let mut length = [0u8; 1];
                    stream.read_exact(&mut length).expect("domain len");
                    length[0] as usize
                }
                _ => 0,
            };
            let mut skip = vec![0u8; addr_len + 2];
            stream.read_exact(&mut skip).expect("target addr");
            stream
                .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .expect("connect reply");
            stream.flush().expect("flush");

            match mode {
                FakeMode::Close => {
                    // drop закрывает соединение до первого байта цели
                }
                FakeMode::Echo => {
                    let mut payload = [0u8; 4];
                    if stream.read_exact(&mut payload).is_ok() {
                        let _ = stream.write_all(&payload);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                FakeMode::Silent => {
                    let mut payload = [0u8; 4];
                    let _ = stream.read_exact(&mut payload);
                    std::thread::sleep(Duration::from_secs(5));
                }
                FakeMode::DelayedEcho => {
                    let mut payload = [0u8; 4];
                    if stream.read_exact(&mut payload).is_ok() {
                        std::thread::sleep(Duration::from_millis(900));
                        let _ = stream.write_all(&payload);
                    }
                }
                FakeMode::GreetingHang => unreachable!("handled before greeting"),
            }
        });
        address
    }

    struct PoolRouter {
        pool: Arc<super::super::pool::ProxyPool>,
    }

    impl SocksRouter for PoolRouter {
        fn decide(&self, _host: &str, _port: u16) -> RouteDecision {
            RouteDecision::Proxy
        }
        fn ensure(&self, _host: &str, _port: u16) {}
        fn wait_for_proxy(&self, _host: &str, _port: u16, _max: Duration) -> bool {
            true
        }
        fn lease(&self, host: &str) -> Option<Lease> {
            self.pool.select(host)
        }
        fn direct_connected(&self, _host: &str, _port: u16) {}
        fn direct_failed(&self, _host: &str, _port: u16) {}
        fn proxy_failed(&self, _host: &str, _port: u16) {}
    }

    /// Прокси отвечает на CONNECT и сразу умирает. Клиентское соединение не
    /// должно оборваться: сервер переигрывает запрос через второй прокси.
    #[test]
    fn failover_before_first_response_keeps_client_connection() {
        use super::super::model::{ProxyEndpoint, ProxyProtocol, WorkingProxy};
        use super::super::pool::ProxyPool;

        let dead_addr = spawn_fake_socks(FakeMode::Close);
        let echo_addr = spawn_fake_socks(FakeMode::Echo);

        let pool = ProxyPool::new(None);
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), dead_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(100),
            },
            "127.0.0.1",
        );
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), echo_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(300),
            },
            "127.0.0.1",
        );

        let router = Arc::new(PoolRouter { pool });
        let server = SocksServer::start(0, router).expect("start socks");
        let mut client = TcpStream::connect(server.addr()).expect("connect socks");
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");

        client.write_all(&[0x05, 0x01, 0x00]).expect("greeting");
        let mut method = [0u8; 2];
        client.read_exact(&mut method).expect("method");
        assert_eq!(method, [0x05, 0x00]);

        let mut request = vec![0x05, 0x01, 0x00, 0x01];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&80u16.to_be_bytes());
        client.write_all(&request).expect("request");

        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).expect("connect reply");
        assert_eq!(reply[1], 0x00);

        client.write_all(b"ping").expect("payload");
        let mut echoed = [0u8; 4];
        client.read_exact(&mut echoed).expect("failover echo");
        assert_eq!(&echoed, b"ping");

        server.stop();
    }

    #[test]
    fn rejects_non_connect_commands() {
        let router = Arc::new(DirectRouter {
            ensure_called: AtomicBool::new(false),
        });
        let server = SocksServer::start(0, router).expect("start socks");
        let mut client = TcpStream::connect(server.addr()).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        client.write_all(&[0x05, 0x01, 0x00]).expect("greeting");
        let mut method = [0u8; 2];
        client.read_exact(&mut method).expect("method");

        // BIND (0x02) не поддерживаем.
        client
            .write_all(&[0x05, 0x02, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
            .expect("bind");
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).expect("reply");
        assert_eq!(reply[1], 0x07);

        server.stop();
    }

    struct DirectFailoverRouter {
        pool: Arc<super::super::pool::ProxyPool>,
        failed: AtomicBool,
    }

    impl SocksRouter for DirectFailoverRouter {
        fn decide(&self, _host: &str, _port: u16) -> RouteDecision {
            RouteDecision::Direct
        }
        fn ensure(&self, _host: &str, _port: u16) {}
        fn wait_for_proxy(&self, _host: &str, _port: u16, _max: Duration) -> bool {
            true
        }
        fn lease(&self, host: &str) -> Option<Lease> {
            self.pool.select(host)
        }
        fn direct_connected(&self, _host: &str, _port: u16) {}
        fn direct_failed(&self, _host: &str, _port: u16) {
            self.failed.store(true, Ordering::Release);
        }
        fn proxy_failed(&self, _host: &str, _port: u16) {}
    }

    /// Прямое подключение не удалось (connection refused): `establish_direct`
    /// обязан перейти к пулу с отдельным бюджетом и отдать рабочий транспорт.
    #[test]
    fn direct_connect_failure_uses_proxy_budget() {
        use super::super::model::{ProxyEndpoint, ProxyProtocol, WorkingProxy};
        use super::super::pool::ProxyPool;

        let proxy_addr = spawn_fake_socks(FakeMode::Echo);
        let pool = ProxyPool::new(None);
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), proxy_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(40),
            },
            "127.0.0.1",
        );
        let router = Arc::new(DirectFailoverRouter {
            pool,
            failed: AtomicBool::new(false),
        });

        // Порт 1 на loopback закрыт: прямой connect отказывает сразу.
        let established = establish_direct(
            router.as_ref(),
            "127.0.0.1",
            1,
            Instant::now() + Duration::from_secs(3),
        );
        let (mut transport, lease) = established.expect("proxy fallback transport");
        assert!(lease.is_some(), "fallback must use a pool lease");
        assert!(router.failed.load(Ordering::Acquire));

        transport.write_all(b"ping").expect("write through proxy");
        let mut echoed = [0u8; 4];
        transport.read_exact(&mut echoed).expect("read through proxy");
        assert_eq!(&echoed, b"ping");
    }

    /// Провайдер принял прямой TCP, но молчит на TLS ClientHello. Relay обязан
    /// не ждать таймаута HTTP-клиента, а переиграть уже отправленные байты
    /// через прокси и пометить домен проблемным.
    #[test]
    fn direct_relay_failover_replays_client_bytes_through_proxy() {
        use super::super::model::{ProxyEndpoint, ProxyProtocol, WorkingProxy};
        use super::super::pool::ProxyPool;

        let silent = TcpListener::bind(("127.0.0.1", 0)).expect("silent bind");
        let silent_addr = silent.local_addr().expect("silent addr");
        let (hold_tx, hold_rx) = std::sync::mpsc::channel::<()>();
        let target_thread = std::thread::spawn(move || {
            let (mut stream, _) = silent.accept().expect("silent accept");
            let mut buffer = [0u8; 16];
            let _ = stream.read(&mut buffer);
            let _ = hold_rx.recv_timeout(Duration::from_secs(2));
        });

        let proxy_addr = spawn_fake_socks(FakeMode::Echo);
        let pool = ProxyPool::new(None);
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), proxy_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(50),
            },
            "127.0.0.1",
        );
        let router = Arc::new(DirectFailoverRouter {
            pool,
            failed: AtomicBool::new(false),
        });

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("client pair bind");
        let mut client = TcpStream::connect(listener.local_addr().expect("pair addr"))
            .expect("client pair connect");
        let (mut relay_client, _) = listener.accept().expect("relay side accept");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("client timeout");

        let target_socket = TcpStream::connect(silent_addr).expect("direct target connect");
        let router_for_thread = router.clone();
        let relay_thread = std::thread::spawn(move || {
            relay(
                &mut relay_client,
                Transport::plain(target_socket),
                None,
                router_for_thread.as_ref(),
                "127.0.0.1",
                80,
                true,
            );
        });

        client.write_all(b"ping").expect("client payload");
        let mut echoed = [0u8; 4];
        client
            .read_exact(&mut echoed)
            .expect("failover replay echo");
        assert_eq!(&echoed, b"ping");
        assert!(
            router.failed.load(Ordering::Acquire),
            "a direct failure must mark the domain as problematic"
        );

        drop(hold_tx);
        relay_thread.join().expect("relay thread");
        target_thread.join().expect("target thread");
    }

    /// Прокси установил туннель, но после ClientHello молчит. Relay обязан
    /// сработать по первому-response watchdog, пометить точку в пуле и
    /// переиграть байты через второй прокси, не дожидаясь 30 s таймаута ureq.
    #[test]
    fn proxy_relay_failover_after_silent_first_response() {
        use super::super::model::{ProxyEndpoint, ProxyProtocol, WorkingProxy};
        use super::super::pool::ProxyPool;

        let silent_addr = spawn_fake_socks(FakeMode::Silent);
        let echo_addr = spawn_fake_socks(FakeMode::Echo);
        let pool = ProxyPool::new(None);
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), silent_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(50),
            },
            "127.0.0.1",
        );
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), echo_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(100),
            },
            "127.0.0.1",
        );

        let router = Arc::new(PoolRouter { pool });
        let server = SocksServer::start(0, router).expect("start socks");
        let mut client = TcpStream::connect(server.addr()).expect("connect socks");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");

        client.write_all(&[0x05, 0x01, 0x00]).expect("greeting");
        let mut method = [0u8; 2];
        client.read_exact(&mut method).expect("method");
        let host = b"cdn2.steamgriddb.com";
        let mut request = vec![0x05, 0x01, 0x00, 0x03, host.len() as u8];
        request.extend_from_slice(host);
        request.extend_from_slice(&443u16.to_be_bytes());
        client.write_all(&request).expect("request");
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).expect("connect reply");
        assert_eq!(reply[1], 0x00);

        let started = Instant::now();
        client.write_all(b"ping").expect("payload");
        let mut echoed = [0u8; 4];
        client.read_exact(&mut echoed).expect("failover echo");
        assert_eq!(&echoed, b"ping");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "failover must not wait for the 30-second client timeout"
        );

        server.stop();
    }

    /// Первый прокси принял TCP и завис на SOCKS greeting. Одна попытка
    /// ограничена PROXY_ATTEMPT_TIMEOUT, поэтому соединение перебирает
    /// следующую точку пула, а не получает general SOCKS failure.
    #[test]
    fn establish_proxy_skips_stalled_proxy_attempt() {
        use super::super::model::{ProxyEndpoint, ProxyProtocol, WorkingProxy};
        use super::super::pool::ProxyPool;

        let stalled_addr = spawn_fake_socks(FakeMode::GreetingHang);
        let echo_addr = spawn_fake_socks(FakeMode::Echo);
        let pool = ProxyPool::new(None);
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), stalled_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(10),
            },
            "127.0.0.1",
        );
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), echo_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(100),
            },
            "127.0.0.1",
        );

        let router = Arc::new(PoolRouter { pool });
        let server = SocksServer::start(0, router).expect("start socks");
        let mut client = TcpStream::connect(server.addr()).expect("connect socks");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");

        client.write_all(&[0x05, 0x01, 0x00]).expect("greeting");
        let mut method = [0u8; 2];
        client.read_exact(&mut method).expect("method");
        client.write_all(&[0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
            .expect("request");
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).expect("connect reply");
        assert_eq!(reply[1], 0x00);

        client.write_all(b"ping").expect("payload");
        let mut echoed = [0u8; 4];
        client.read_exact(&mut echoed).expect("echo through second proxy");
        assert_eq!(&echoed, b"ping");

        server.stop();
    }
    /// После failover внешнего прокси на произвольном порту (не 80/443)
    /// watchdog первого ответа не должен включаться: иначе медленный, но
    /// живой протокол (SSH и т.п.) получал бы 7-секундный обрыв и лишний
    /// перебор прокси.
    #[test]
    fn proxy_failover_keeps_non_web_without_first_response_watchdog() {
        use super::super::model::{ProxyEndpoint, ProxyProtocol, WorkingProxy};
        use super::super::pool::ProxyPool;

        let dead_addr = spawn_fake_socks(FakeMode::Close);
        let slow_addr = spawn_fake_socks(FakeMode::DelayedEcho);
        let pool = ProxyPool::new(None);
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), dead_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(10),
            },
            "127.0.0.1",
        );
        pool.add_working(
            &WorkingProxy {
                endpoint: ProxyEndpoint::new("127.0.0.1".to_string(), slow_addr.port()),
                protocol: ProxyProtocol::Socks5,
                latency: Duration::from_millis(100),
            },
            "127.0.0.1",
        );

        let router = Arc::new(PoolRouter { pool });
        let server = SocksServer::start(0, router).expect("start socks");
        let mut client = TcpStream::connect(server.addr()).expect("connect socks");
        client
            .set_read_timeout(Some(Duration::from_secs(4)))
            .expect("timeout");

        client.write_all(&[0x05, 0x01, 0x00]).expect("greeting");
        let mut method = [0u8; 2];
        client.read_exact(&mut method).expect("method");
        client
            .write_all(&[0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1, 0, 22])
            .expect("request");
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).expect("connect reply");
        assert_eq!(reply[1], 0x00);

        client.write_all(b"ping").expect("payload");
        let mut echoed = [0u8; 4];
        client.read_exact(&mut echoed).expect("delayed non-web echo");
        assert_eq!(&echoed, b"ping");

        server.stop();
    }
}
