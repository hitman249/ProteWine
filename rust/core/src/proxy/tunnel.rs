//! Туннель до целевого сервера через промежуточный прокси.
//!
//! Поддерживаются четыре транспорта:
//! * HTTPS-прокси — TLS до прокси, затем `CONNECT` внутри TLS;
//! * HTTP-прокси — плоский `CONNECT` (при отказе TLS-рукопожатия
//!   HTTPS-кандидат автоматически откатывается сюда на том же сокете);
//! * SOCKS5 — greeting/auth/`CONNECT`, имя цели уходит прокси (socks5h);
//! * SOCKS4a — `CONNECT` с именем цели, чтобы резолв делал прокси.
//!
//! `Transport` умеет и блокирующее чтение (для вложенного TLS при проверке
//! цели), и шаговое (`step_read`) для relay через `poll` без двух потоков на
//! одно соединение.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::os::unix::io::{AsRawFd, RawFd};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Таймаут записи в relay. Чтение сторожит `poll`, а блокирующая запись в
/// мёртвый upstream иначе могла бы висеть бесконечно.
const RELAY_WRITE_TIMEOUT: Duration = Duration::from_secs(60);

use base64::Engine as _;
use http_profile::CHROME_USER_AGENT;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection};

use super::model::{ProxyEndpoint, ProxyProtocol, Target};

/// Сколько живёт DNS-ответ прокси/цели. Бесплатные списки в основном IP,
/// но доменные прокси не должны резолвиться на каждый опрос.
const DNS_TTL: Duration = Duration::from_secs(10 * 60);

static DNS_CACHE: Mutex<Option<HashMap<(String, u16), (Instant, Vec<SocketAddr>)>>> =
    Mutex::new(None);

/// Кеш DNS ограничен: списки могут содержать десятки тысяч хостов, а
/// кеш живёт весь процесс.
const MAX_DNS_ENTRIES: usize = 8192;
/// Стек потока резолвера: обычный системный DNS не должен наследовать
/// 8 MB стека на каждую проверку.
const DNS_RESOLVER_STACK: usize = 256 * 1024;

/// IPv4-first: в сети без IPv6-маршрута первый адрес иначе съедает бюджет
/// таймаута и рабочий адрес получает остаток.
///
/// Резолв выполняется в отдельном потоке с ожиданием не дольше дедлайна:
/// системный `to_socket_addrs` может зависнуть на poisoned DNS, а проверка
/// обязана уложиться в 3 s.
pub fn resolve_host(host: &str, port: u16, deadline: Instant) -> io::Result<Vec<SocketAddr>> {
    // IP-адрес не требует DNS вообще.
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }

    let key = (host.to_ascii_lowercase(), port);
    {
        let mut guard = DNS_CACHE.lock().unwrap();
        let cache = guard.get_or_insert_with(HashMap::new);
        if let Some((at, addresses)) = cache.get(&key)
            && at.elapsed() < DNS_TTL
        {
            return Ok(addresses.clone());
        }
    }

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "dns deadline exceeded",
        ));
    }

    let (sender, receiver) = std::sync::mpsc::channel();
    let resolver_host = host.to_string();
    let spawned = std::thread::Builder::new()
        .name("proxy-dns".to_string())
        .stack_size(DNS_RESOLVER_STACK)
        .spawn(move || {
            let result = (resolver_host.as_str(), port)
                .to_socket_addrs()
                .map(|addresses| addresses.collect::<Vec<SocketAddr>>());
            let _ = sender.send(result);
        });
    if let Err(error) = spawned {
        return Err(io::Error::other(format!("dns thread: {error}")));
    }

    let wait = deadline.saturating_duration_since(Instant::now());
    if wait.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "dns deadline exceeded",
        ));
    }
    let mut addresses = match receiver.recv_timeout(wait) {
        Ok(result) => result?,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "dns timeout"));
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            return Err(io::Error::other("dns resolver disconnected"));
        }
    };
    if addresses.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no addresses"));
    }
    addresses.sort_by_key(|address: &SocketAddr| u8::from(address.is_ipv6()));

    let mut guard = DNS_CACHE.lock().unwrap();
    let cache = guard.get_or_insert_with(HashMap::new);
    // Чистим просроченные; если всё ещё переполнено — начинаем кеш заново,
    // чтобы память не росла на десятках тысяч прокси.
    cache.retain(|_, (at, _): &mut (Instant, Vec<SocketAddr>)| at.elapsed() < DNS_TTL);
    if cache.len() >= MAX_DNS_ENTRIES {
        cache.clear();
    }
    cache.insert(key, (Instant::now(), addresses.clone()));
    Ok(addresses)
}

/// Подключиться к прокси в рамках дедлайна.
pub fn connect_proxy(endpoint: &ProxyEndpoint, deadline: Instant) -> Result<TcpStream, String> {
    let addresses = resolve_host(&endpoint.host, endpoint.port, deadline)
        .map_err(|error| format!("resolve {}: {error}", endpoint.authority()))?;

    let mut last_error = String::from("no address");
    // Каждому адресу — своя доля бюджета, иначе первый зависший адрес
    // съедает весь дедлайн и рабочий адрес проверить нечем.
    let per_address = remaining_divided(deadline, addresses.len());
    for address in &addresses {
        if per_address.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(address, per_address) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(error) => last_error = error.to_string(),
        }
    }

    Err(format!("connect {}: {last_error}", endpoint.authority()))
}

/// Остаток дедлайна, поделённый на число адресов; не больше самого остатка.
fn remaining_divided(deadline: Instant, addresses: usize) -> Duration {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if addresses <= 1 {
        return remaining;
    }
    remaining / addresses as u32
}

/// Шаг чтения для relay.
#[derive(Debug)]
pub enum ReadStep {
    Data(usize),
    /// Данных пока нет (TLS-запись не дала plaintext), но соединение живо.
    Pending,
    Eof,
}

/// Туннель: плоский TCP или TLS до прокси. Внутри TLS живёт такой же поток
/// байтов клиента, поэтому верхний слой просто пишет/читает.
pub enum TransportKind {
    Plain(TcpStream),
    Tls {
        sock: TcpStream,
        conn: ClientConnection,
    },
}

pub struct Transport {
    kind: TransportKind,
}

impl Transport {
    pub fn plain(sock: TcpStream) -> Self {
        Self {
            kind: TransportKind::Plain(sock),
        }
    }

    pub fn tls(sock: TcpStream, conn: ClientConnection) -> Self {
        Self {
            kind: TransportKind::Tls { sock, conn },
        }
    }

    pub fn fd(&self) -> RawFd {
        match &self.kind {
            TransportKind::Plain(sock) => sock.as_raw_fd(),
            TransportKind::Tls { sock, .. } => sock.as_raw_fd(),
        }
    }

    /// Один шаг чтения: не блокируется на уровне TLS, если нет plaintext.
    /// Для плоского сокета вызывается только после `poll`, поэтому чтение
    /// вернёт уже доступные байты либо EOF.
    pub fn step_read(&mut self, buffer: &mut [u8]) -> io::Result<ReadStep> {
        match &mut self.kind {
            TransportKind::Plain(sock) => {
                let read = sock.read(buffer)?;
                Ok(if read == 0 {
                    ReadStep::Eof
                } else {
                    ReadStep::Data(read)
                })
            }
            TransportKind::Tls { sock, conn } => {
                let read = conn.read_tls(sock)?;
                if read == 0 {
                    return Ok(ReadStep::Eof);
                }
                conn.process_new_packets().map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
                })?;

                match conn.reader().read(buffer) {
                    Ok(read) if read > 0 => Ok(ReadStep::Data(read)),
                    Ok(_) => Ok(ReadStep::Eof),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        Ok(ReadStep::Pending)
                    }
                    Err(error) => Err(error),
                }
            }
        }
    }

    pub fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        Write::write_all(self, data)
    }

    pub fn flush(&mut self) -> io::Result<()> {
        Write::flush(self)
    }

    /// Полу-закрыть отправную сторону. Для TLS сначала шлём `close_notify`,
    /// иначе peer может считать поток оборванным.
    pub fn shutdown_write(&mut self) {
        match &mut self.kind {
            TransportKind::Plain(sock) => {
                let _ = sock.shutdown(std::net::Shutdown::Write);
            }
            TransportKind::Tls { sock, conn } => {
                conn.send_close_notify();
                while conn.wants_write() {
                    if conn.write_tls(sock).is_err() {
                        break;
                    }
                }
                let _ = sock.shutdown(std::net::Shutdown::Write);
            }
        }
    }

    /// Перевести сокет из режима установки в режим relay: снять таймаут
    /// чтения (его сторожит `poll`) и оставить только таймаут записи, чтобы
    /// блокирующая отправка в мёртвый upstream не висела вечно.
    pub fn clear_timeouts(&self) {
        let sock = match &self.kind {
            TransportKind::Plain(sock) => sock,
            TransportKind::Tls { sock, .. } => sock,
        };
        let _ = sock.set_read_timeout(None);
        let _ = sock.set_write_timeout(Some(RELAY_WRITE_TIMEOUT));
    }

    /// Ограничить блокирующее чтение ответа (используется пробой цели).
    pub fn set_read_timeout(&self, timeout: Duration) {
        let sock = match &self.kind {
            TransportKind::Plain(sock) => sock,
            TransportKind::Tls { sock, .. } => sock,
        };
        let _ = sock.set_read_timeout(Some(timeout));
    }

    pub fn shutdown_both(&mut self) {
        let sock = match &self.kind {
            TransportKind::Plain(sock) => sock,
            TransportKind::Tls { sock, .. } => sock,
        };
        let _ = sock.shutdown(std::net::Shutdown::Both);
    }

    pub fn is_tls(&self) -> bool {
        matches!(self.kind, TransportKind::Tls { .. })
    }

    /// Есть ли уже расшифрованные байты в буфере TLS. `poll` их не увидит:
    /// сокет может быть пуст, а plaintext ещё не вычитан. Relay обязан
    /// сначала вычерпать буфер, иначе данные застрянут до нового пакета.
    pub fn pending_plaintext(&mut self) -> io::Result<usize> {
        match &mut self.kind {
            TransportKind::Plain(_) => Ok(0),
            TransportKind::Tls { conn, .. } => conn
                .process_new_packets()
                .map(|state| state.plaintext_bytes_to_read())
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string())),
        }
    }
}

/// Read для вложенного TLS: возвращает plaintext верхнего слоя, блокируясь
/// до появления данных. 0 — чистый EOF.
impl Read for Transport {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            match self.step_read(buffer)? {
                ReadStep::Data(read) => return Ok(read),
                ReadStep::Pending => continue,
                ReadStep::Eof => return Ok(0),
            }
        }
    }
}

/// Write для вложенного TLS: plaintext уходит в верхний слой и сразу
/// сбрасывается в сокет.
impl Write for Transport {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match &mut self.kind {
            TransportKind::Plain(sock) => sock.write(data),
            TransportKind::Tls { sock, conn } => {
                let written = conn.writer().write(data)?;
                while conn.wants_write() {
                    conn.write_tls(sock)?;
                }
                Ok(written)
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.kind {
            TransportKind::Plain(sock) => sock.flush(),
            TransportKind::Tls { sock, conn } => {
                while conn.wants_write() {
                    conn.write_tls(sock)?;
                }
                sock.flush()
            }
        }
    }
}

/// TLS-рукопожатие до самого прокси (HTTPS-прокси). При ошибке сокет
/// возвращается вызывающему: на нём можно попробовать плоский CONNECT.
fn tls_handshake_proxy(
    mut sock: TcpStream,
    host: &str,
    config: Arc<ClientConfig>,
) -> Result<(TcpStream, ClientConnection), (TcpStream, String)> {
    let server_name = match ServerName::try_from(host.to_string()) {
        Ok(name) => name,
        Err(error) => return Err((sock, format!("bad proxy server name: {error}"))),
    };

    let mut conn = match ClientConnection::new(config, server_name) {
        Ok(conn) => conn,
        Err(error) => return Err((sock, format!("tls client: {error}"))),
    };

    loop {
        if conn.wants_write()
            && let Err(error) = conn.write_tls(&mut sock)
        {
            return Err((sock, format!("tls write: {error}")));
        }

        // `wants_read` у открытого соединения всегда true: это не признак
        // незавершённого рукопожатия. Ждём только окончания handshake.
        if !conn.is_handshaking() {
            break;
        }

        match conn.read_tls(&mut sock) {
            Ok(0) => return Err((sock, "tls: proxy closed during handshake".to_string())),
            Ok(_) => {}
            Err(error) => return Err((sock, format!("tls read: {error}"))),
        }

        if let Err(error) = conn.process_new_packets() {
            return Err((sock, format!("tls handshake: {error}")));
        }
    }

    while conn.wants_write() {
        if let Err(error) = conn.write_tls(&mut sock) {
            return Err((sock, format!("tls flush: {error}")));
        }
    }

    Ok((sock, conn))
}

/// Открыть туннель до `target` через `endpoint`.
///
/// Возвращает транспорт и **эффективный** протокол: HTTPS-кандидат, у
/// которого TLS до прокси не поднялся, но плоский CONNECT работает, станет
/// `Http`. Это важно для пула: следующий коннект не будет снова тратить
/// время на TLS к прокси.
pub fn open_tunnel(
    sock: TcpStream,
    endpoint: &ProxyEndpoint,
    protocol: ProxyProtocol,
    target: &Target,
    deadline: Instant,
) -> Result<(Transport, ProxyProtocol), String> {
    match protocol {
        ProxyProtocol::Https => {
            // Сертификат прокси не проверяем по IP: цель проверяется вложенным TLS
            // с обычной конфигурацией. Иначе все IP-based HTTPS-прокси отсеются.
            match tls_handshake_proxy(sock, &endpoint.host, http_profile::tls_config_any_cert()) {
                Ok((sock, conn)) => {
                    let mut transport = Transport::tls(sock, conn);
                    http_connect(&mut transport, endpoint, target, deadline)
                        .map_err(|error| format!("https proxy CONNECT: {error}"))?;
                    Ok((transport, ProxyProtocol::Https))
                }
                Err((sock, error)) => {
                    // Список «https» часто содержит обычные HTTP-прокси.
                    // Не выбрасываем кандидата: пробуем CONNECT без TLS.
                    log::debug!(
                        "proxy: TLS to {} failed, trying plain CONNECT: {error}",
                        endpoint.authority()
                    );
                    let mut transport = Transport::plain(sock);
                    http_connect(&mut transport, endpoint, target, deadline)
                        .map_err(|error| format!("http fallback CONNECT: {error}"))?;
                    Ok((transport, ProxyProtocol::Http))
                }
            }
        }
        ProxyProtocol::Http => {
            let mut transport = Transport::plain(sock);
            http_connect(&mut transport, endpoint, target, deadline)
                .map_err(|error| format!("http proxy CONNECT: {error}"))?;
            Ok((transport, ProxyProtocol::Http))
        }
        ProxyProtocol::Socks5 => {
            let mut sock = sock;
            socks5_connect(&mut sock, endpoint, target, deadline)?;
            Ok((Transport::plain(sock), ProxyProtocol::Socks5))
        }
        ProxyProtocol::Socks4 => {
            let mut sock = sock;
            socks4_connect(&mut sock, endpoint, target)?;
            Ok((Transport::plain(sock), ProxyProtocol::Socks4))
        }
    }
}

/// `CONNECT` для HTTP/HTTPS-прокси.
fn http_connect(
    transport: &mut Transport,
    endpoint: &ProxyEndpoint,
    target: &Target,
    deadline: Instant,
) -> Result<(), String> {
    ensure_deadline(deadline)?;

    let mut request = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: {CHROME_USER_AGENT}\r\nProxy-Connection: keep-alive\r\n",
        authority = target.authority()
    );

    if let (Some(user), Some(password)) = (&endpoint.username, &endpoint.password) {
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        request.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    request.push_str("\r\n");

    transport
        .write_all(request.as_bytes())
        .map_err(|error| format!("CONNECT write: {error}"))?;
    transport
        .flush()
        .map_err(|error| format!("CONNECT flush: {error}"))?;

    let head = read_head(transport, 16 * 1024).map_err(|error| format!("CONNECT read: {error}"))?;
    let status = parse_status(&head)
        .ok_or_else(|| format!("bad CONNECT response: {}", truncate(&head, 120)))?;
    if !(200..300).contains(&status) {
        return Err(format!("CONNECT rejected with {status}"));
    }

    Ok(())
}

/// Прочитать HTTP-заголовок до `\r\n\r\n` включительно. Тело может попасть
/// в буфер — оно всё равно отбрасывается при проверке.
fn read_head<R: Read>(reader: &mut R, limit: usize) -> io::Result<String> {
    let mut data: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];

    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..read]);
        if let Some(position) = find_head_end(&data) {
            data.truncate(position);
            break;
        }
        if data.len() > limit {
            break;
        }
    }

    Ok(String::from_utf8_lossy(&data).into_owned())
}

fn find_head_end(data: &[u8]) -> Option<usize> {
    data.windows(4)
        .position(|window: &[u8]| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

fn parse_status(head: &str) -> Option<u16> {
    let first = head.lines().next()?;
    let mut parts = first.split_whitespace();
    let _protocol = parts.next()?;
    parts.next()?.parse::<u16>().ok()
}

/// SOCKS5: greeting, опциональная аутентификация, CONNECT.
///
/// Имя цели отправляется прокси (ATYP=domain): во-первых, это socks5h-семантика
/// без локального DNS, во-вторых, DPI не видит локальный резолв.
fn socks5_connect(
    sock: &mut TcpStream,
    endpoint: &ProxyEndpoint,
    target: &Target,
    deadline: Instant,
) -> Result<(), String> {
    ensure_deadline(deadline)?;

    let has_auth = endpoint.username.is_some();
    let methods: &[u8] = if has_auth { &[0x00, 0x02] } else { &[0x00] };

    let mut greeting = vec![0x05, methods.len() as u8];
    greeting.extend_from_slice(methods);
    sock.write_all(&greeting)
        .map_err(|error| format!("socks5 greeting: {error}"))?;

    let mut reply = [0u8; 2];
    sock.read_exact(&mut reply)
        .map_err(|error| format!("socks5 method reply: {error}"))?;
    if reply[0] != 0x05 {
        return Err(format!("socks5: bad version {}", reply[0]));
    }

    match reply[1] {
        0x00 => {}
        0x02 => {
            let user = endpoint.username.clone().unwrap_or_default();
            let password = endpoint.password.clone().unwrap_or_default();
            if user.len() > 255 || password.len() > 255 {
                return Err("socks5: credentials too long".to_string());
            }
            let mut auth = vec![0x01, user.len() as u8];
            auth.extend_from_slice(user.as_bytes());
            auth.push(password.len() as u8);
            auth.extend_from_slice(password.as_bytes());
            sock.write_all(&auth)
                .map_err(|error| format!("socks5 auth write: {error}"))?;

            let mut auth_reply = [0u8; 2];
            sock.read_exact(&mut auth_reply)
                .map_err(|error| format!("socks5 auth reply: {error}"))?;
            if auth_reply[1] != 0x00 {
                return Err(format!("socks5 auth rejected with {}", auth_reply[1]));
            }
        }
        0xff => return Err("socks5: no acceptable auth method".to_string()),
        method => return Err(format!("socks5: unsupported method {method}")),
    }

    let mut request = vec![0x05, 0x01, 0x00];
    match target.host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            request.push(0x01);
            request.extend_from_slice(&ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            request.push(0x04);
            request.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            let host = target.host.as_bytes();
            if host.len() > 255 {
                return Err("socks5: target host too long".to_string());
            }
            request.push(0x03);
            request.push(host.len() as u8);
            request.extend_from_slice(host);
        }
    }
    request.extend_from_slice(&target.port.to_be_bytes());

    sock.write_all(&request)
        .map_err(|error| format!("socks5 connect write: {error}"))?;

    let mut head = [0u8; 4];
    sock.read_exact(&mut head)
        .map_err(|error| format!("socks5 connect reply: {error}"))?;
    if head[0] != 0x05 {
        return Err(format!("socks5: bad reply version {}", head[0]));
    }
    if head[1] != 0x00 {
        return Err(format!("socks5 connect rejected with code {}", head[1]));
    }

    // Дочитать BND.ADDR+BND.PORT, иначе остаток попадёт в relay как мусор.
    let addr_len = match head[3] {
        0x01 => 4,
        0x04 => 16,
        0x03 => {
            let mut length = [0u8; 1];
            sock.read_exact(&mut length)
                .map_err(|error| format!("socks5 bound addr: {error}"))?;
            length[0] as usize
        }
        atyp => return Err(format!("socks5: unknown bound atyp {atyp}")),
    };
    let mut skip = vec![0u8; addr_len + 2];
    sock.read_exact(&mut skip)
        .map_err(|error| format!("socks5 bound port: {error}"))?;

    Ok(())
}

/// SOCKS4/SOCKS4a. Для домена используется 4a: IP-байты `0.0.0.1`, имя цели
/// уходит прокси. Для обычного IPv4-адреса — классический SOCKS4.
fn socks4_connect(
    sock: &mut TcpStream,
    endpoint: &ProxyEndpoint,
    target: &Target,
) -> Result<(), String> {
    let user = endpoint.username.clone().unwrap_or_default();
    if user.len() > 255 {
        return Err("socks4: user id too long".to_string());
    }

    let mut request = vec![0x04, 0x01];
    request.extend_from_slice(&target.port.to_be_bytes());

    match target.host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            request.extend_from_slice(&ip.octets());
            request.extend_from_slice(user.as_bytes());
            request.push(0x00);
        }
        Ok(IpAddr::V6(_)) => return Err("socks4: IPv6 target is not supported".to_string()),
        Err(_) => {
            request.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
            request.extend_from_slice(user.as_bytes());
            request.push(0x00);
            request.extend_from_slice(target.host.as_bytes());
            request.push(0x00);
        }
    }

    sock.write_all(&request)
        .map_err(|error| format!("socks4 connect write: {error}"))?;

    let mut reply = [0u8; 8];
    sock.read_exact(&mut reply)
        .map_err(|error| format!("socks4 connect reply: {error}"))?;
    if reply[1] != 90 {
        return Err(format!("socks4 rejected with code {}", reply[1]));
    }

    Ok(())
}

fn ensure_deadline(deadline: Instant) -> Result<(), String> {
    if deadline.saturating_duration_since(Instant::now()).is_zero() {
        return Err("deadline exceeded".to_string());
    }
    Ok(())
}

fn truncate(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

/// Проверка, что прокси действительно достаёт цель. Для порта 443 TLS-клиент
/// проверяет сертификат цели, то есть MITM-прокси будет отвергнут.
///
/// HTTP-коды, которые означают «туннель есть, но цели не достигли»:
/// фильтр/бан прокси, обязательная авторизация прокси или rate limit.
/// Такой прокси нельзя класть в пул как рабочий, иначе приложение будет
/// получать 403/429 вместо постера.
const BLOCKED_PROBE_STATUSES: [u16; 4] = [403, 407, 429, 451];
/// Сколько ждём HTTP-строку после успешного TLS-рукопожатия. Корень сайта
/// может отвечать медленно/висеть, хотя API и CDN работают; сам TLS-канал с
/// валидным сертификатом уже доказывает достижимость цели через прокси,
/// а быстрый 403/429 от забаненного прокси успевает прийти раньше и отсеяться.
const TLS_HTTP_HEAD_WAIT: Duration = Duration::from_millis(800);

/// Результат проверки цели без учёта того, как его использует вызывающий.
enum ProbeOutcome {
    /// Получен валидный HTTP-статус (не из забаненных).
    Http,
    /// Соединение (и TLS для 443) установлено, но HTTP-строка не пришла за
    /// короткое окно. Для прокси это доказывает достижимость цели, для
    /// политики домена — не доказывает ничего: реальный путь может как
    /// работать (API), так и висеть (CDN-картинки).
    NoHttpHead,
}

/// Прочитать HTTP-ответ и проверить, что статус не является баном прокси/цели.
fn validate_probe_head(head: &str, target: &Target) -> Result<ProbeOutcome, String> {
    if head.is_empty() && target.port == 443 {
        return Err("target tls closed before response".to_string());
    }
    let status = parse_status(head)
        .ok_or_else(|| format!("bad target response: {}", truncate(head, 120)))?;
    if !(100..600).contains(&status) {
        return Err(format!("target responded with {status}"));
    }
    if BLOCKED_PROBE_STATUSES.contains(&status) {
        return Err(format!("target blocked proxy with {status}"));
    }
    Ok(ProbeOutcome::Http)
}

fn probe_target(
    transport: Transport,
    target: &Target,
    deadline: Instant,
    tls_config: Arc<ClientConfig>,
    head_wait: Option<Duration>,
) -> Result<ProbeOutcome, String> {
    ensure_deadline(deadline)?;

    let request = format!(
        "GET / HTTP/1.1\r\nHost: {}\r\nUser-Agent: {CHROME_USER_AGENT}\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        target.authority()
    );

    if target.port == 443 {
        let server_name = ServerName::try_from(target.host.clone())
            .map_err(|error| format!("target server name: {error}"))?;
        let mut conn = ClientConnection::new(tls_config, server_name)
            .map_err(|error| format!("target tls client: {error}"))?;
        let mut transport = transport;
        while conn.is_handshaking() {
            ensure_deadline(deadline)?;
            conn.complete_io(&mut transport)
                .map_err(|error| format!("target tls handshake: {error}"))?;
        }
        let mut stream = rustls::StreamOwned::new(conn, transport);
        stream
            .write_all(request.as_bytes())
            .map_err(|error| format!("target tls request: {error}"))?;
        stream
            .flush()
            .map_err(|error| format!("target tls flush: {error}"))?;

        // Таймаут ставим на сокет, а не на poll: rustls сам вычитывает
        // post-handshake TLS-записи (NewSessionTicket) и уже расшифрованные
        // байты, поэтому poll по сырому fd мог бы пропустить быстрый 403.
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("deadline exceeded".to_string());
        }
        let wait = match head_wait {
            Some(limit) => remaining.min(limit),
            None => remaining,
        };
        stream.sock.set_read_timeout(wait);
        return match read_head(&mut stream, 16 * 1024) {
            Ok(head) => validate_probe_head(&head, target),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(ProbeOutcome::NoHttpHead)
            }
            Err(error) => Err(format!("target tls response: {error}")),
        };
    }

    let mut stream = transport;
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("target request: {error}"))?;
    stream
        .flush()
        .map_err(|error| format!("target flush: {error}"))?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("deadline exceeded".to_string());
    }
    let wait = match head_wait {
        Some(limit) => remaining.min(limit),
        None => remaining,
    };
    stream.set_read_timeout(wait);
    match read_head(&mut stream, 16 * 1024) {
        Ok(head) => validate_probe_head(&head, target),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            Ok(ProbeOutcome::NoHttpHead)
        }
        Err(error) => Err(format!("target response: {error}")),
    }
}

pub fn verify_target(
    transport: Transport,
    target: &Target,
    deadline: Instant,
    tls_config: Arc<ClientConfig>,
) -> Result<(), String> {
    let head_wait = (target.port == 443).then_some(TLS_HTTP_HEAD_WAIT);
    match probe_target(transport, target, deadline, tls_config, head_wait)? {
        ProbeOutcome::Http => Ok(()),
        // Для 443 валидное TLS-рукопожатие уже доказало достижимость цели
        // через прокси; молчащий корень сайта не повод выбрасывать точку.
        ProbeOutcome::NoHttpHead if target.port == 443 => Ok(()),
        ProbeOutcome::NoHttpHead => Err("target sent no HTTP response".to_string()),
    }
}

/// Итог проверки прямого доступа к домену.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectCheck {
    /// Прямой запрос реально получил HTTP-ответ — домен можно вносить в direct.
    Direct,
    /// Соединение/TLS прошли, но HTTP-ответ не пришёл. Политику не трогаем:
    /// корень может висеть при работающем API, а CDN-путь — наоборот.
    /// Классификацию решает реальный запрос приложения (успех или ошибка).
    Inconclusive,
    /// DNS/TCP/TLS/статус доказали, что напрямую цель недоступна.
    Blocked,
}

/// Проверка прямого доступа к цели без прокси: тот же TLS-контроль и запрос.
/// Нужна для решения «ПК может сам» на уровне домена.
pub fn check_direct(target: &Target, timeout: Duration, tls_config: Arc<ClientConfig>) -> DirectCheck {
    let deadline = Instant::now() + timeout;
    let Ok(addresses) = resolve_host(&target.host, target.port, deadline) else {
        return DirectCheck::Blocked;
    };
    let mut inconclusive = false;
    for address in &addresses {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let Ok(sock) = TcpStream::connect_timeout(address, remaining) else {
            continue;
        };
        let _ = sock.set_nodelay(true);
        // После connect остаётся TLS-рукопожатие: без таймаутов оно может
        // висеть дольше дедлайна фоновой проверки.
        let _ = sock.set_read_timeout(Some(remaining));
        let _ = sock.set_write_timeout(Some(remaining));
        let transport = Transport::plain(sock);
        match probe_target(
            transport,
            target,
            deadline,
            tls_config.clone(),
            Some(TLS_HTTP_HEAD_WAIT),
        ) {
            Ok(ProbeOutcome::Http) => return DirectCheck::Direct,
            Ok(ProbeOutcome::NoHttpHead) => inconclusive = true,
            Err(_) => {}
        }
    }
    if inconclusive {
        DirectCheck::Inconclusive
    } else {
        DirectCheck::Blocked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn one_shot_http(status: u16) -> (Target, thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let response = format!("HTTP/1.1 {status} Test\r\nContent-Length: 0\r\n\r\n");
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });
        (Target::new("127.0.0.1".to_string(), port), handle)
    }

    #[test]
    fn resolve_host_rejects_expired_deadline_for_name() {
        let deadline = Instant::now() - Duration::from_secs(1);
        let error = resolve_host("example.com", 80, deadline).expect_err("deadline must fail");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn resolve_ip_is_immediate_without_dns() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let addresses = resolve_host("1.2.3.4", 8080, deadline).expect("ip resolve");
        assert_eq!(addresses.len(), 1);
        assert_eq!(addresses[0].to_string(), "1.2.3.4:8080");
    }

    #[test]
    fn verify_target_rejects_blocked_status() {
        let (target, server) = one_shot_http(403);
        let transport =
            Transport::plain(TcpStream::connect(("127.0.0.1", target.port)).expect("connect"));
        let result = verify_target(
            transport,
            &target,
            Instant::now() + Duration::from_secs(2),
            http_profile::tls_config(),
        );
        server.join().expect("server");
        assert!(result.is_err());
    }

    #[test]
    fn verify_target_accepts_normal_status() {
        let (target, server) = one_shot_http(200);
        let transport =
            Transport::plain(TcpStream::connect(("127.0.0.1", target.port)).expect("connect"));
        let result = verify_target(
            transport,
            &target,
            Instant::now() + Duration::from_secs(2),
            http_profile::tls_config(),
        );
        server.join().expect("server");
        assert!(result.is_ok());
    }

    /// Соединение есть, но HTTP-ответ не пришёл: прямой доступ не доказан
    /// и не должен вносить домен в direct (симптом зависшего cdn2).
    #[test]
    fn check_direct_silent_http_is_inconclusive() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            thread::sleep(Duration::from_millis(400));
        });
        let target = Target::new("127.0.0.1".to_string(), port);

        let result = check_direct(
            &target,
            Duration::from_millis(150),
            http_profile::tls_config(),
        );
        assert_eq!(result, DirectCheck::Inconclusive);
        server.join().expect("server");
    }

    #[test]
    fn check_direct_answered_http_is_direct() {
        let (target, server) = one_shot_http(200);
        let result = check_direct(
            &target,
            Duration::from_secs(1),
            http_profile::tls_config(),
        );
        server.join().expect("server");
        assert_eq!(result, DirectCheck::Direct);
    }
}
