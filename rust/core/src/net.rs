//! HTTP без Node API: fetch, download с прогрессом и md5, upload.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ureq::Agent;

use crate::progress::Progress;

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

/// Проверка сети без DNS-сервиса: TCP-коннект к 8.8.8.8:53.
pub fn is_connected() -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let Ok(mut addresses) = "8.8.8.8:53".to_socket_addrs() else {
        return false;
    };
    addresses.any(|address| TcpStream::connect_timeout(&address, Duration::from_secs(3)).is_ok())
}

pub fn set_download_limit(bytes_per_second: u64) {
    DOWNLOAD_LIMIT.store(bytes_per_second, Ordering::Release);
}

fn agent(ignore_cert: bool) -> Agent {
    // rustls в ureq проверяет сертификаты; ignore_cert принимается API,
    // но не отключает проверку — это осознанное ограничение первой версии.
    if ignore_cert {
        log::warn!("net: ignoreCert is not supported by the rustls transport, verifying anyway");
    }
    ureq::AgentBuilder::new().timeout(Duration::from_secs(60)).build()
}

pub fn fetch(url: &str, options: &FetchOptions) -> anyhow::Result<FetchResponse> {
    let agent = agent(options.ignore_cert);
    let method = if options.method.is_empty() {
        "GET".to_string()
    } else {
        options.method.to_ascii_uppercase()
    };
    let mut request = match method.as_str() {
        "POST" => agent.post(url),
        "PUT" => agent.put(url),
        "DELETE" => agent.delete(url),
        "PATCH" => agent.patch(url),
        _ => agent.get(url),
    };
    for (name, value) in &options.headers {
        request = request.set(name, value);
    }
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

pub fn download(
    url: &str,
    dest: &str,
    expected_md5: Option<&str>,
    ignore_cert: bool,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    let agent = agent(ignore_cert);
    let response = match agent.get(url).call() {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            if code >= 400 {
                return Err(anyhow::anyhow!("download: HTTP {code} for {url}"));
            }
            response
        }
        Err(error) => return Err(anyhow::anyhow!("{error}")),
    };

    let total = response
        .header("content-length")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let name = Path::new(dest)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());

    if let Some(parent) = Path::new(dest).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut writer = std::fs::File::create(dest)?;
    let mut reader = response.into_reader();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut transferred = 0u64;
    let mut hasher = md5::Md5::new();
    use md5::Digest as _;

    let started = Instant::now();
    let mut last_report = Instant::now();
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        writer.write_all(&buffer[..read])?;
        hasher.update(&buffer[..read]);
        transferred += read as u64;

        throttle(transferred, started.elapsed(), &mut last_report);
        if last_report.elapsed() >= Duration::from_millis(120) || total == 0 {
            last_report = Instant::now();
            let mut payload = Progress::new("download").with_bytes(total, transferred);
            payload.path = Some(dest.to_string());
            payload.name = name.clone();
            payload.items_count = Some(1);
            payload.items_complete = Some(1);
            progress(payload);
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

/// Ограничение скорости сети: спит ровно столько, сколько нужно для лимита.
fn throttle(transferred: u64, elapsed: Duration, last_report: &mut Instant) {
    let limit = DOWNLOAD_LIMIT.load(Ordering::Acquire);
    if limit == 0 {
        return;
    }
    let expected = Duration::from_secs_f64(transferred as f64 / limit as f64);
    if expected > elapsed {
        std::thread::sleep(expected - elapsed);
    }
    let _ = last_report;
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
    let response = agent
        .post(url)
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .send_bytes(&body);
    match response {
        Ok(response) => Ok(response.status() < 400),
        Err(ureq::Error::Status(code, _)) => Ok(code < 400),
        Err(_) => Ok(false),
    }
}
