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
        RouteDecision::Direct => establish_direct(router, &host, port, deadline, true),
        RouteDecision::Proxy => match establish_proxy(router, &host, port, deadline) {
            Ok((transport, lease)) => Some((transport, Some(lease))),
            Err(error) => {
                log::debug!("proxy: upstream to {host}:{port} failed: {error}");
                // Последний шанс — напрямую. Если провайдер фильтрует только
                // TLS, клиент увидит свой обычный сбой, но SOCKS не сломается.
                establish_direct(router, &host, port, deadline, false)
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
    relay(client, transport, lease, router, &host, port);
    Ok(())
}

/// Прямое соединение. Возвращает `None`, если не удалось и прокси нет
/// (или наоборот — в зависимости от того, что было доступно).
fn establish_direct(
    router: &dyn SocksRouter,
    host: &str,
    port: u16,
    deadline: Instant,
    allow_proxy_fallback: bool,
) -> Option<(Transport, Option<Lease>)> {
    match connect_direct(host, port, deadline) {
        Ok(socket) => {
            router.direct_connected(host, port);
            Some((Transport::plain(socket), None))
        }
        Err(error) => {
            log::debug!("proxy: direct {host}:{port} failed: {error}");
            router.direct_failed(host, port);
            if !allow_proxy_fallback {
                return None;
            }
            router.ensure(host, port);
            if !router.wait_for_proxy(host, port, WAIT_FOR_PROXY) {
                return None;
            }
            establish_proxy(
                router,
                host,
                port,
                deadline.max(Instant::now() + WAIT_FOR_PROXY),
            )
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

        let socket = match tunnel::connect_proxy(&endpoint, deadline) {
            Ok(socket) => socket,
            Err(error) => {
                lease.failure();
                last_error = error;
                continue;
            }
        };

        // У серверного туннеля нет сторожа дедлайнов сканера, поэтому
        // ограничиваем чтение/запись остатком бюджета: прокси, который принял
        // TCP и молчит, не должен держать клиента вечно.
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            lease.failure();
            last_error = "deadline exceeded".to_string();
            break;
        }
        let _ = socket.set_read_timeout(Some(remaining));
        let _ = socket.set_write_timeout(Some(remaining));

        match tunnel::open_tunnel(socket, &endpoint, protocol, &target, deadline) {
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
fn relay(
    client: &mut TcpStream,
    mut transport: Transport,
    mut lease: Option<Lease>,
    router: &dyn SocksRouter,
    host: &str,
    port: u16,
) {
    let mut replay: Vec<u8> = Vec::with_capacity(8192);
    let mut delivered = false;
    let mut client_open = true;
    let mut upstream_failed = false;
    let mut client_buffer = vec![0u8; RELAY_BUFFER];
    let mut tunnel_buffer = vec![0u8; RELAY_BUFFER];
    // Failover имеет смысл только для upstream-прокси. Прямое соединение
    // нельзя «переиграть» через другой прокси: его просто закрываем.
    let proxy_mode = lease.is_some();

    loop {
        // TLS-слой мог прочитать больше одного record: остаток plaintext
        // лежит в его буфере и не будит poll. Вычерпываем до poll.
        match transport.pending_plaintext() {
            Ok(pending) if pending > 0 => {
                match transport.step_read(&mut tunnel_buffer) {
                    Ok(ReadStep::Data(read)) => {
                        delivered = true;
                        replay.clear();
                        if let Err(error) = client.write_all(&tunnel_buffer[..read]) {
                            log::debug!("proxy: client write failed: {error}");
                            break;
                        }
                        continue;
                    }
                    Ok(ReadStep::Pending) => continue,
                    Ok(ReadStep::Eof) => {
                        // Прокси закрыл соединение до первого байта цели:
                        // клиент ничего не получил, можно переиграть запрос
                        // через другую точку.
                        if !delivered && proxy_mode {
                            if let Some(lease) = lease.as_mut() {
                                lease.failure();
                            }
                            match failover(router, host, port, &replay, delivered) {
                                Some((new_transport, new_lease)) => {
                                    transport = new_transport;
                                    lease = new_lease;
                                    continue;
                                }
                                None => upstream_failed = true,
                            }
                        }
                        let _ = client.shutdown(std::net::Shutdown::Write);
                        break;
                    }
                    Err(error) => {
                        log::debug!("proxy: upstream read failed for {host}:{port}: {error}");
                        if !proxy_mode {
                            break;
                        }
                        if let Some(lease) = lease.as_mut() {
                            lease.failure();
                        }
                        match failover(router, host, port, &replay, delivered) {
                            Some((new_transport, new_lease)) => {
                                transport = new_transport;
                                lease = new_lease;
                            }
                            None => {
                                upstream_failed = true;
                                break;
                            }
                        }
                        continue;
                    }
                }
            }
            Err(error) => {
                log::debug!("proxy: upstream tls state failed for {host}:{port}: {error}");
                upstream_failed = true;
                break;
            }
            _ => {}
        }

        let mut fds = [
            libc::pollfd {
                fd: client.as_raw_fd(),
                events: if client_open { libc::POLLIN as i16 } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: transport.fd(),
                events: libc::POLLIN as i16,
                revents: 0,
            },
        ];

        let timeout_ms = RELAY_IDLE_TIMEOUT.as_millis() as i32;
        let result = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout_ms) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if result == 0 {
            // Простой: обе стороны молчат дольше 120 s.
            break;
        }

        let client_events = fds[0].revents;
        let tunnel_events = fds[1].revents;

        if client_events & (libc::POLLERR | libc::POLLNVAL) != 0 {
            break;
        }

        if client_open && client_events & (libc::POLLIN | libc::POLLHUP) != 0 {
            match client.read(&mut client_buffer) {
                Ok(0) => {
                    client_open = false;
                    transport.shutdown_write();
                }
                Ok(read) => {
                    let data = &client_buffer[..read];
                    if !delivered {
                        if replay.len() + read <= MAX_REPLAY {
                            replay.extend_from_slice(data);
                        } else {
                            // Слишком длинный pre-response поток: переиграть
                            // его целиком через новый прокси уже нельзя.
                            replay.clear();
                            delivered = true;
                        }
                    }
                    if let Err(error) = transport.write_all(data) {
                        log::debug!("proxy: upstream write failed for {host}:{port}: {error}");
                        if !proxy_mode {
                            break;
                        }
                        if let Some(lease) = lease.as_mut() {
                            lease.failure();
                        }
                        match failover(router, host, port, &replay, delivered) {
                            Some((new_transport, new_lease)) => {
                                transport = new_transport;
                                lease = new_lease;
                            }
                            None => {
                                upstream_failed = true;
                                break;
                            }
                        }
                    }
                }
                Err(error) => {
                    log::debug!("proxy: client read failed: {error}");
                    break;
                }
            }
        }

        if tunnel_events & (libc::POLLERR | libc::POLLNVAL) != 0 {
            log::debug!("proxy: upstream poll error for {host}:{port}");
            if !proxy_mode {
                break;
            }
            if let Some(lease) = lease.as_mut() {
                lease.failure();
            }
            match failover(router, host, port, &replay, delivered) {
                Some((new_transport, new_lease)) => {
                    transport = new_transport;
                    lease = new_lease;
                }
                None => {
                    upstream_failed = true;
                    break;
                }
            }
            continue;
        }

        if tunnel_events & (libc::POLLIN | libc::POLLHUP) != 0 {
            match transport.step_read(&mut tunnel_buffer) {
                Ok(ReadStep::Data(read)) => {
                    delivered = true;
                    replay.clear();
                    if let Err(error) = client.write_all(&tunnel_buffer[..read]) {
                        log::debug!("proxy: client write failed: {error}");
                        break;
                    }
                }
                Ok(ReadStep::Pending) => {}
                Ok(ReadStep::Eof) => {
                    if !delivered && proxy_mode {
                        if let Some(lease) = lease.as_mut() {
                            lease.failure();
                        }
                        match failover(router, host, port, &replay, delivered) {
                            Some((new_transport, new_lease)) => {
                                transport = new_transport;
                                lease = new_lease;
                                continue;
                            }
                            None => upstream_failed = true,
                        }
                    }
                    // Цель/прокси закрыли поток: отдаём клиенту FIN, данные
                    // уже записаны выше.
                    let _ = client.shutdown(std::net::Shutdown::Write);
                    break;
                }
                Err(error) => {
                    log::debug!("proxy: upstream read failed for {host}:{port}: {error}");
                    if !proxy_mode {
                        break;
                    }
                    if let Some(lease) = lease.as_mut() {
                        lease.failure();
                    }
                    match failover(router, host, port, &replay, delivered) {
                        Some((new_transport, new_lease)) => {
                            transport = new_transport;
                            lease = new_lease;
                        }
                        None => {
                            upstream_failed = true;
                            break;
                        }
                    }
                }
            }
        }
    }

    if upstream_failed {
        if let Some(lease) = lease.as_mut() {
            lease.failure();
        }
        router.proxy_failed(host, port);
    }
}

/// Переустановить туннель до первой порции данных от цели и переиграть
/// клиентские байты. Возвращает новый туннель и аренду.
fn failover(
    router: &dyn SocksRouter,
    host: &str,
    port: u16,
    replay: &[u8],
    delivered: bool,
) -> Option<(Transport, Option<Lease>)> {
    if delivered || replay.len() > MAX_REPLAY {
        return None;
    }

    let deadline = Instant::now() + ESTABLISH_TIMEOUT / 2;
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
    }

    fn spawn_fake_socks(mode: FakeMode) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").expect("fake proxy bind");
        let address = listener.local_addr().expect("fake addr");
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("fake accept");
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
}
