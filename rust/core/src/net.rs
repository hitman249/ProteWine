//! HTTP без Node API: fetch, download с прогрессом и md5, upload.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use http_profile::{ChromeRequestKind, agent_builder, apply_chrome_headers, throttle_url};
use md5::Digest as _;
use ureq::{Agent, Proxy};

use crate::progress::Progress;
use crate::proxy::{self, Route, classify_transport_error, is_suspicious_status};

#[derive(Debug, Clone, Default)]
pub struct FetchOptions {
    pub method: String,
    pub headers: HashMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub ignore_cert: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: String,
}

static DOWNLOAD_LIMIT: AtomicU64 = AtomicU64::new(0);

/// Таймаут установки соединения. Это граница ожидания сети, не логики:
/// зависший DNS/TCP обязан завершиться ошибкой.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Таймаут простоя чтения. Важно: в ureq 2 это таймаут **одного** `read`,
/// а не всего тела ответа. Медленная закачка большого файла с постоянным
/// притоком байтов им не обрывается; обрывается только реально мёртвый поток.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Потолок одного `fetch`. API-ответы маленькие; если соединение принято, но
/// сервер молчит, запрос обязан завершиться ошибкой, а не ждать минутами.
const FETCH_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(30);
/// Общий бюджет `fetch` вместе с поиском прокси и повтором через него.
const FETCH_BUDGET: Duration = Duration::from_secs(60);
/// Сколько попыток без единого прочитанного байта допускается подряд.
/// Как только байты снова пошли, счётчик сбрасывается: обрыв на середине
/// возобновляется с текущего смещения, а не с нуля.
const DOWNLOAD_ATTEMPTS: u32 = 4;
/// Прирост байтов между обрывами, который считаем нормальной докачкой, а не
/// зависшим фильтром. Провайдерский фильтр рвёт соединение почти сразу
/// (журнал целевого ПК: ~6 КБ за 30 s), поэтому два таких обрыва подряд —
/// достаточный сигнал перевести домен в чёрный список и повторить через прокси.
const MIN_RESUME_PROGRESS: u64 = 64 * 1024;
/// Сколько подряд малопрогрессивных обрывов допускаем на один проход.
const MAX_STALLED_RESUMES: u32 = 2;
/// Маркер ошибки, которую `download_stream` возвращает после исчерпания
/// ResumeBudget; `download()` обязан считать её сигналом блокировки даже
/// когда первичная ошибка — короткое тело (`body ended at`).
const DOWNLOAD_STALL_MARKER: &str = "download stalled (connection closed)";
const REPORT_INTERVAL: Duration = Duration::from_millis(120);
const BUFFER_SIZE: usize = 256 * 1024;

/// Счётчик обрывов докачки, которые дали слишком мало новых байтов.
/// Обычный нестабильный канал с крупными кусками между обрывами сбрасывает
/// счётчик, а провайдерский фильтр с обрывом раз в 30 s на ~6 КБ — нет.
struct ResumeBudget {
    stalled: u32,
    last_offset: u64,
}

impl ResumeBudget {
    fn new() -> Self {
        Self {
            stalled: 0,
            last_offset: 0,
        }
    }

    /// `true` — лимит исчерпан, докачку пора прекратить и отдать ошибку наружу.
    fn note_interruption(&mut self, offset: u64, max_stalled: u32) -> bool {
        let progressed = offset.saturating_sub(self.last_offset);
        self.last_offset = offset;
        if progressed >= MIN_RESUME_PROGRESS {
            self.stalled = 0;
        }
        self.stalled = self.stalled.saturating_add(1);
        self.stalled >= max_stalled
    }
}

/// Проверка сети без DNS-сервиса: TCP-коннект к нескольким публичным
/// адресам. Провайдер может резать один из них (например, DNS на 53), но
/// не все — тогда сеть считается живой.
pub fn is_connected() -> bool {
    use std::net::{TcpStream, ToSocketAddrs};

    const ENDPOINTS: [&str; 3] = ["8.8.8.8:53", "1.1.1.1:443", "9.9.9.9:53"];
    ENDPOINTS.iter().any(|endpoint: &&str| {
        let Ok(mut addresses) = endpoint.to_socket_addrs() else {
            return false;
        };
        addresses
            .any(|address| TcpStream::connect_timeout(&address, Duration::from_secs(2)).is_ok())
    })
}

/// Сколько ждём готовности прокси перед повтором запроса. Поиск идёт
/// фоном, поэтому первый сбой домена может стоить нескольких десятков
/// секунд — это цена работы в сети с провайдерским фильтром.
const PROXY_RETRY_WAIT: Duration = Duration::from_secs(12);
/// HTTP-коды, при которых скачивание уходит через прокси.
const BLOCKED_HTTP_MARKERS: [&str; 2] = ["HTTP 403", "HTTP 451"];

pub fn set_download_limit(bytes_per_second: u64) {
    DOWNLOAD_LIMIT.store(bytes_per_second, Ordering::Release);
}

/// Агент с маршрутом: напрямую или через локальный SOCKS5.
///
/// Через локальный сервер ходим только для проблемных доменов и
/// пользовательского прокси. Прямой путь не тратит лишний хоп и остаётся
/// быстрым для GitHub/CDN, которые не фильтруются.
fn agent_for(ignore_cert: bool, route: Route, overall: Option<Duration>) -> Agent {
    // rustls в ureq проверяет сертификаты; ignore_cert принимается API,
    // но не отключает проверку — это осознанное ограничение первой версии.
    if ignore_cert {
        log::warn!("net: ignoreCert is not supported by the rustls transport, verifying anyway");
    }

    // `timeout` у ureq покрывает весь запрос, включая чтение тела, но не DNS:
    // DNS ограничен резолвером http-profile. Для fetch бюджет ограничивает и
    // одиночный запрос; для download общий таймаут недопустим — большой файл
    // качается дольше, там важны connect/read.
    let (connect, read) = match overall {
        Some(budget) => (
            CONNECT_TIMEOUT.min(budget).max(Duration::from_millis(1)),
            READ_TIMEOUT.min(budget).max(Duration::from_millis(1)),
        ),
        None => (CONNECT_TIMEOUT, READ_TIMEOUT),
    };
    let builder = agent_builder()
        .timeout_connect(connect)
        .timeout_read(read);
    let builder = match overall {
        Some(budget) => builder.timeout(budget.max(Duration::from_millis(1))),
        None => builder,
    };

    if route == Route::Proxy
        && let Some(local) = proxy::local_socks_url()
    {
        match Proxy::new(&local) {
            Ok(proxy) => return builder.proxy(proxy).build(),
            Err(error) => log::warn!("net: bad local proxy url {local}: {error}"),
        }
    }

    builder.build()
}

fn agent(ignore_cert: bool) -> Agent {
    agent_for(ignore_cert, Route::Direct, None)
}

pub fn fetch(url: &str, options: &FetchOptions) -> anyhow::Result<FetchResponse> {
    let mut route = proxy::route_for_url(url);
    let mut wait_done = false;
    let mut direct_failed = false;
    let deadline = Instant::now() + FETCH_BUDGET;

    for attempt in 1..=3 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(anyhow::anyhow!("fetch {url}: deadline exceeded"));
        }

        match fetch_once(url, options, route, remaining.min(FETCH_ATTEMPT_TIMEOUT)) {
            Ok(response) => {
                if route == Route::Proxy && direct_failed && !is_suspicious_status(response.status)
                {
                    // Прямой запрос до этого упал — прокси доказал фильтр.
                    proxy::confirm_blocked(url);
                } else if route == Route::Direct && !is_suspicious_status(response.status) {
                    proxy::confirm_direct(url);
                }

                // 403/451 напрямую часто означают провайдерский фильтр.
                // Один повтор через прокси отличает фильтр от честного 403.
                if route == Route::Direct && is_suspicious_status(response.status) && attempt < 3 {
                    let message = format!("HTTP {}", response.status);
                    if proxy::report_url_failure(url, &message) {
                        route = Route::Proxy;
                        direct_failed = true;
                        if !wait_done {
                            proxy::wait_for_url(
                                url,
                                PROXY_RETRY_WAIT.min(deadline.saturating_duration_since(Instant::now())),
                            );
                            wait_done = true;
                        }
                        continue;
                    }
                }

                return Ok(response);
            }
            Err(error) => {
                if attempt >= 3 || deadline.saturating_duration_since(Instant::now()).is_zero() {
                    return Err(error);
                }

                let message = format!("{error:#}");
                // Обрыв уже после первых байтов — это качество канала, а не
                // фильтр домена: не запускаем поиск прокси по такому сбою.
                let transport_blocked = classify_transport_error(&message)
                    && !message.contains("interrupted at")
                    && !message.contains("body ended at");
                if route == Route::Direct
                    && transport_blocked
                    && proxy::report_url_failure(url, &message)
                {
                    log::warn!(
                        "net: fetch {url} blocked directly, retrying through proxy: {message}"
                    );
                    route = Route::Proxy;
                    direct_failed = true;
                    if !wait_done {
                        proxy::wait_for_url(
                            url,
                            PROXY_RETRY_WAIT.min(deadline.saturating_duration_since(Instant::now())),
                        );
                        wait_done = true;
                    }
                    continue;
                }

                if route == Route::Proxy {
                    // Локальный сервер выберет другой upstream на новом соединении.
                    continue;
                }

                return Err(error);
            }
        }
    }

    Err(anyhow::anyhow!("fetch {url}: retries exhausted"))
}

fn fetch_once(
    url: &str,
    options: &FetchOptions,
    route: Route,
    budget: Duration,
) -> anyhow::Result<FetchResponse> {
    let agent = agent_for(options.ignore_cert, route, Some(budget));
    let method = if options.method.is_empty() {
        "GET".to_string()
    } else {
        options.method.to_ascii_uppercase()
    };
    let request = match method.as_str() {
        "POST" => agent.post(url),
        "PUT" => agent.put(url),
        "DELETE" => agent.delete(url),
        "PATCH" => agent.patch(url),
        _ => agent.get(url),
    };
    // Профильные заголовки ставим до пользовательских: `set` заменяет
    // одноимённый не-`x-` заголовок, поэтому явный `Accept` вызывающего
    // переопределяет браузерный.
    let mut request = apply_chrome_headers(request, ChromeRequestKind::Fetch);
    for (name, value) in &options.headers {
        request = request.set(name, value);
    }
    // Единый лимит по домену: пачка запросов (галерея, иконки, API)
    // выглядит для анти-бота спамом и приводит к блокировке.
    throttle_url(url);
    let response = if let Some(body) = &options.body {
        request.send_bytes(body)
    } else {
        request.call()
    };
    let response = match response {
        Ok(response) => response,
        // ureq возвращает статус как ошибку только в 4xx/5xx; тело всё равно нужно.
        Err(ureq::Error::Status(_, response)) => response,
        Err(error) => return Err(anyhow::anyhow!("{error}")),
    };
    let status = response.status();
    let mut headers = HashMap::new();
    for name in response.headers_names() {
        if let Some(value) = response.header(&name) {
            headers.insert(name, value.to_string());
        }
    }
    let body = response.into_string()?;
    Ok(FetchResponse {
        status,
        headers,
        body,
    })
}

/// Скачать файл с докачкой.
///
/// Большие архивы (Wine/Proton) на плохом канале рвутся посреди тела ответа.
/// Уже прочитанные байты остаются на диске, а повторная попытка просит
/// остаток через `Range: bytes=<offset>-`. Если сервер Range не поддерживает,
/// файл начинается заново. MD5 считается по всем байтам, попавшим в файл,
/// поэтому докачка не ломает проверку контрольной суммы.
pub fn download(
    url: &str,
    dest: &str,
    expected_md5: Option<&str>,
    ignore_cert: bool,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    let mut route = proxy::route_for_url(url);
    let mut direct_failed = false;

    for attempt in 1..=3 {
        match download_stream(url, dest, expected_md5, ignore_cert, route, progress) {
            Ok(()) => {
                if route == Route::Proxy && direct_failed {
                    proxy::confirm_blocked(url);
                } else if route == Route::Direct {
                    proxy::confirm_direct(url);
                }
                return Ok(());
            }
            Err(error) => {
                let message = format!("{error:#}");
                if attempt >= 3 {
                    // Файл мог остаться пустым/частичным после HTTP-кода:
                    // готовым он не должен считаться.
                    let _ = crate::fs::rm(dest);
                    return Err(error);
                }

                // Серия малопрогрессивных обрывов (см. ResumeBudget) — тоже
                // сигнал фильтра: зависший direct обязан уйти через прокси.
                // 403/451 на скачивании — тот же повод: провайдер может
                // резать не только TLS, но и отдавать код.
                let blocked = is_download_block_signal(&message);

                if route == Route::Direct && blocked && proxy::report_url_failure(url, &message) {
                    log::warn!("net: download {url} blocked directly, retrying through proxy");
                    let _ = crate::fs::rm(dest);
                    route = Route::Proxy;
                    direct_failed = true;
                    proxy::wait_for_url(url, PROXY_RETRY_WAIT);
                    continue;
                }

                if route == Route::Proxy {
                    // Повтор через локальный сервер попадает на другой upstream.
                    let _ = crate::fs::rm(dest);
                    continue;
                }

                let _ = crate::fs::rm(dest);
                return Err(error);
            }
        }
    }

    let _ = crate::fs::rm(dest);
    Err(anyhow::anyhow!("download {url}: retries exhausted"))
}

fn download_stream(
    url: &str,
    dest: &str,
    expected_md5: Option<&str>,
    ignore_cert: bool,
    route: Route,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    let agent = agent_for(ignore_cert, route, None);

    if let Some(parent) = Path::new(dest).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = Path::new(dest)
        .file_name()
        .map(|file_name| file_name.to_string_lossy().into_owned());

    let mut writer = std::fs::File::create(dest)?;
    let mut hasher = md5::Md5::new();

    let mut buffer = vec![0u8; BUFFER_SIZE];
    let mut transferred: u64 = 0;
    let mut total: u64 = 0;
    let mut failures: u32 = 0;
    let mut attempts: u32 = 0;
    let mut resume_budget = ResumeBudget::new();
    // Через прокси канал может быть нестабильнее; даём ему чуть больше
    // попыток докачки, чем прямому пути, который проверяем на фильтр.
    let max_stalled = if route == Route::Proxy {
        MAX_STALLED_RESUMES + 2
    } else {
        MAX_STALLED_RESUMES
    };

    let started = Instant::now();
    let mut last_report = Instant::now();

    loop {
        attempts += 1;
        let offset: u64 = transferred;
        throttle_url(url);
        // Скачивание — навигация Chrome: профильные заголовки, затем Range.
        let request = apply_chrome_headers(agent.get(url), ChromeRequestKind::Document);
        let request = if offset > 0 {
            request.set("Range", &format!("bytes={offset}-"))
        } else {
            request
        };

        let response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::Status(code, response)) => {
                if code >= 400 && code != 416 {
                    return Err(anyhow::anyhow!("download: HTTP {code} for {url}"));
                }
                response
            }
            Err(error) => {
                failures += 1;

                if failures >= DOWNLOAD_ATTEMPTS {
                    // Частичный файл после исчерпания попыток не оставляем:
                    // иначе следующий запуск принял бы его за готовый.
                    crate::fs::rm(dest)?;
                    return Err(anyhow::anyhow!("{error}"));
                }

                log::warn!("net: download attempt {attempts} failed for {url}: {error}");
                continue;
            }
        };

        let status: u16 = response.status();

        if offset > 0 && 416 == status {
            // Диапазон отвергнут: тело ответа — описание ошибки, а не файл.
            // Перезапускаем скачивание с нуля отдельной попыткой без Range.
            restart(&mut writer, &mut hasher, &mut transferred)?;
            continue;
        }

        if offset > 0 && 206 != status {
            // Сервер не поддержал Range (200): тело начинается с нуля,
            // старое содержимое файла недействительно.
            restart(&mut writer, &mut hasher, &mut transferred)?;
        }

        writer.seek(SeekFrom::Start(transferred))?;

        total = response
            .header("content-range")
            .and_then(content_range_total)
            .or_else(|| {
                response
                    .header("content-length")
                    .and_then(|value| value.parse::<u64>().ok())
                    .map(|length| transferred + length)
            })
            .unwrap_or(total);

        let mut reader = response.into_reader();
        let mut failed: Option<std::io::Error> = None;

        loop {
            match reader.read(&mut buffer) {
                Ok(0) => {
                    // Короткое тело при известном размере — не успех: сервер
                    // закрыл поток раньше Content-Length/Content-Range. Иначе
                    // докачка могла бы отчитаться об успехе с обрезанным файлом.
                    if total > transferred {
                        failed = Some(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            format!("download: body ended at {transferred} of {total} bytes"),
                        ));
                    }

                    break;
                }
                Ok(read) => {
                    writer.write_all(&buffer[..read])?;
                    hasher.update(&buffer[..read]);
                    transferred += read as u64;

                    // Байты пошли — значит соединение живо, счётчик обрывов
                    // подряд сбрасывается; докачка продолжится с этого места.
                    failures = 0;

                    throttle(transferred, started.elapsed());

                    if last_report.elapsed() >= REPORT_INTERVAL {
                        last_report = Instant::now();
                        let mut payload = Progress::new("download").with_bytes(total, transferred);
                        payload.path = Some(dest.to_string());
                        payload.name = name.clone();
                        payload.items_count = Some(1);
                        payload.items_complete = Some(1);
                        progress(payload);
                    }
                }
                Err(error) => {
                    failed = Some(error);
                    break;
                }
            }
        }

        match failed {
            None => break,
            Some(error) => {
                failures += 1;
                let stalled = resume_budget.note_interruption(transferred, max_stalled);

                // Оборванное тело с крошечным приростом не должно крутить
                // бесконечный цикл Range-докачки: возвращаем ошибку наружу,
                // чтобы `download()` пометил домен blocked и ушёл через прокси.
                if failures >= DOWNLOAD_ATTEMPTS || stalled {
                    crate::fs::rm(dest)?;
                    if stalled {
                        return Err(anyhow::anyhow!(
                            "{DOWNLOAD_STALL_MARKER} after {transferred} bytes for {url}: {error}"
                        ));
                    }
                    return Err(anyhow::anyhow!("download: {error} for {url}"));
                }

                log::warn!(
                    "net: download interrupted at {transferred} bytes for {url}, resuming: {error}"
                );
            }
        }
    }

    writer.flush()?;
    drop(writer);

    let mut payload = Progress::new("download").with_bytes(total, transferred);
    payload.success = true;
    payload.progress = 100.0;
    payload.path = Some(dest.to_string());
    payload.name = name;
    progress(payload);

    if let Some(expected) = expected_md5 {
        let actual = format!("{:x}", hasher.finalize());
        if actual != expected.trim().to_ascii_lowercase() {
            crate::fs::rm(dest)?;
            return Err(anyhow::anyhow!(
                "download: md5 mismatch for {url}: expected {expected}, got {actual}"
            ));
        }
    }
    Ok(())
}

/// Сброс файла и хешера перед скачиванием с нуля.
fn restart(
    writer: &mut std::fs::File,
    hasher: &mut md5::Md5,
    transferred: &mut u64,
) -> anyhow::Result<()> {
    writer.set_len(0)?;
    writer.seek(SeekFrom::Start(0))?;
    *hasher = md5::Md5::new();
    *transferred = 0;
    Ok(())
}

/// `Content-Range: bytes 100-199/12345` → 12345. Без общего размера (`*`)
/// вернуть нечего: прогресс тогда считается по content-length остатка.
fn content_range_total(value: &str) -> Option<u64> {
    value.rsplit('/').next()?.trim().parse::<u64>().ok()
}

/// Ограничение скорости сети: спит ровно столько, сколько нужно для лимита.
fn throttle(transferred: u64, elapsed: Duration) {
    let limit = DOWNLOAD_LIMIT.load(Ordering::Acquire);
    if limit == 0 {
        return;
    }
    let expected = Duration::from_secs_f64(transferred as f64 / limit as f64);
    if expected > elapsed {
        std::thread::sleep(expected - elapsed);
    }
}

fn is_download_block_signal(message: &str) -> bool {
    message.contains(DOWNLOAD_STALL_MARKER)
        || (classify_transport_error(message)
            && !message.contains("interrupted at")
            && !message.contains("body ended at")
            && !message.contains("md5 mismatch"))
        || BLOCKED_HTTP_MARKERS
            .iter()
            .any(|marker: &&str| message.contains(*marker))
}

pub fn upload(
    url: &str,
    field: &str,
    path: &str,
    content_type: &str,
    ignore_cert: bool,
) -> anyhow::Result<bool> {
    let bytes = std::fs::read(path)?;
    let boundary = format!("protewine-{}", std::process::id());
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{field}\"; filename=\"{}\"\r\n",
            Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        )
        .as_bytes(),
    );
    body.extend_from_slice(format!("Content-Type: {content_type}\r\n\r\n").as_bytes());
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let agent = agent(ignore_cert);
    let request = apply_chrome_headers(agent.post(url), ChromeRequestKind::Fetch).set(
        "Content-Type",
        &format!("multipart/form-data; boundary={boundary}"),
    );
    throttle_url(url);
    let response = request.send_bytes(&body);
    match response {
        Ok(response) => Ok(response.status() < 400),
        Err(ureq::Error::Status(code, _)) => Ok(code < 400),
        Err(_) => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Симптом целевого ПК: соединение отдаёт ~6 КБ за 30 s и обрывается.
    /// Второй такой обрыв обязан прекратить бесконечную докачку.
    #[test]
    fn stalled_partial_resumes_are_bounded() {
        let mut budget = ResumeBudget::new();
        assert!(!budget.note_interruption(6_091, MAX_STALLED_RESUMES));
        assert!(budget.note_interruption(12_936, MAX_STALLED_RESUMES));
    }

    #[test]
    fn large_progress_resets_stall_budget() {
        let mut budget = ResumeBudget::new();
        assert!(!budget.note_interruption(8 * 1024 * 1024, MAX_STALLED_RESUMES));
        assert!(!budget.note_interruption(17 * 1024 * 1024, MAX_STALLED_RESUMES));
        assert!(!budget.note_interruption(26 * 1024 * 1024, MAX_STALLED_RESUMES));
    }

    #[test]
    fn download_timeout_is_a_block_signal() {
        assert!(is_download_block_signal(
            "download: timed out reading response for https://cdn2.steamgriddb.com/a.jpg"
        ));
        assert!(is_download_block_signal(
            "download: HTTP 451 for https://cdn2.steamgriddb.com/a.jpg"
        ));
        assert!(classify_transport_error(DOWNLOAD_STALL_MARKER));
        assert!(is_download_block_signal(
            "download stalled (connection closed) after 12936 bytes for https://cdn2.steamgriddb.com/a.jpg: body ended at 12936 of 100000 bytes"
        ));
        assert!(!is_download_block_signal(
            "download: md5 mismatch for https://cdn2.steamgriddb.com/a.jpg"
        ));
    }
}
