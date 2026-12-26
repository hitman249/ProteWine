//! HTTP-транспорт для GPUI-ассетов.
//!
//! `gpui_platform::application()` по умолчанию ставит `NullHttpClient`, поэтому
//! любой `img` с `https://…` в `src` падает в `with_fallback` («img: load
//! failed»). Здесь клиент поверх `ureq` (тот же транспорт, что в Rust-core):
//! без Node API и дополнительных сетевых рантаймов.
//!
//! `HttpClient::send` обязан вернуть будущее, а `ureq` блокирующий. Запрос
//! выполняется на отдельном короткоживущем потоке, результат приходит через
//! `oneshot`; UI-поток и потоки GPUI-исполнителя при этом не блокируются.

use std::io::Read;
use std::time::Duration;

use anyhow::{Context as _, anyhow};
use futures::FutureExt as _;
use futures::channel::oneshot;
use gpui::http_client::{AsyncBody, HttpClient, RedirectPolicy, Response, Url, http};
use http_profile::{ChromeRequestKind, CHROME_USER_AGENT, throttle_url};
use ureq::Agent;

/// Без таймаута оборванный ответ держал бы строку списка в заглушке вечно.
/// DNS ограничен резолвером http-profile, поэтому общий таймаут реально
/// покрывает весь запрос, включая ожидание имени.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Предел переходов по умолчанию: у CDN картинок их обычно не больше двух.
const DEFAULT_REDIRECT_LIMIT: u32 = 5;
/// Chrome-профиль: те же заголовки и рукопожатие, что у core.net.
const USER_AGENT: &str = CHROME_USER_AGENT;

pub struct UreqHttpClient {
    user_agent: http::HeaderValue,
    agent: Agent,
}

impl UreqHttpClient {
    pub fn new() -> Self {
        Self {
            user_agent: http::HeaderValue::from_static(USER_AGENT),
            // `asset_agent_builder` добавляет локальный SOCKS5 из прокси-
            // подсистемы: иначе CDN картинок галереи ходит напрямую и висит.
            agent: http_profile::asset_agent_builder()
                .timeout(REQUEST_TIMEOUT)
                .redirects(DEFAULT_REDIRECT_LIMIT)
                .build(),
        }
    }
}

impl Default for UreqHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpClient for UreqHttpClient {
    fn user_agent(&self) -> Option<&http::HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        req: http::Request<AsyncBody>,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let (sender, receiver) = oneshot::channel();
        let agent = self.agent.clone();
        let user_agent = self.user_agent.clone();

        // Запросы картинок живут дольше одного кадра: блокирующий `ureq`
        // не должен занимать поток GPUI-исполнителя.
        let worker = std::thread::Builder::new()
            .name("protewine-http".to_string())
            .spawn(move || {
                let result = fetch(&agent, user_agent, req);
                // Получатель может быть уже уничтожен вместе с ассетом;
                // падение `oneshot` в этом случае не ошибка.
                sender.send(result).ok();
            });

        if let Err(error) = worker {
            return async move { Err(anyhow!("http worker: {error}")) }.boxed();
        }

        async move {
            receiver
                .await
                .map_err(|error| anyhow!("http worker cancelled: {error}"))?
        }
        .boxed()
    }
}

fn fetch(
    agent: &Agent,
    user_agent: http::HeaderValue,
    req: http::Request<AsyncBody>,
) -> anyhow::Result<Response<AsyncBody>> {
    let url = req.uri().to_string();
    let result = fetch_inner(agent, user_agent, req);

    match &result {
        Ok(response) => {
            let status = response.status().as_u16();
            if status == 403 || status == 451 {
                let message = format!("HTTP {status}");
                if http_profile::report_asset_failure(&url, &message) {
                    log::warn!("proxy: asset {url} blocked directly with {status}, switching domain to proxy");
                }
            } else {
                http_profile::report_asset_success(&url);
            }
        }
        Err(error) => {
            let message = format!("{error:#}");
            if http_profile::report_asset_failure(&url, &message) {
                log::warn!(
                    "proxy: asset {url} failed directly, switching domain to proxy: {message}"
                );
            }
        }
    }

    result
}

fn fetch_inner(
    agent: &Agent,
    user_agent: http::HeaderValue,
    req: http::Request<AsyncBody>,
) -> anyhow::Result<Response<AsyncBody>> {
    let (parts, body) = req.into_parts();
    let body_bytes = futures::executor::block_on(read_body(body))?;
    let url = parts.uri.to_string();
    let redirect_limit = redirect_limit(&parts.extensions);

    // `Agent` хранит пул соединений; для `NoFollow` и явного лимита строим
    // отдельный агент, иначе политика запроса была бы проигнорирована.
    let agent = if redirect_limit == DEFAULT_REDIRECT_LIMIT {
        agent.clone()
    } else {
        http_profile::asset_agent_builder()
            .timeout(REQUEST_TIMEOUT)
            .redirects(redirect_limit)
            .build()
    };

    // Профиль картинки: `Accept: image/...`, `Sec-Fetch-Dest: image`. Явные
    // заголовки GPUI ставятся после и переопределяют профильные.
    let mut request = http_profile::apply_chrome_headers(
        agent.request(parts.method.as_str(), &url),
        ChromeRequestKind::Image,
    );
    for (name, value) in &parts.headers {
        if name == http::header::USER_AGENT {
            continue;
        }

        let value = value
            .to_str()
            .with_context(|| format!("http request header {name} is not ASCII"))?;
        request = request.set(name.as_str(), value);
    }
    request = request.set(http::header::USER_AGENT.as_str(), user_agent.to_str()?);

    // Картинки списка грузятся пачкой с одного CDN: выдерживаем интервал
    // между стартами запросов к домену, иначе CDN блокирует за спам.
    throttle_url(&url);
    let response = if body_bytes.is_empty() {
        request.call()
    } else {
        request.send_bytes(&body_bytes)
    };
    // `ureq` отдаёт 4xx/5xx как `Error::Status`; статус и тело нужны вызывающему,
    // чтобы GPUI мог решить, показывать ли заглушку.
    let response = match response {
        Ok(response) => response,
        Err(ureq::Error::Status(_, response)) => response,
        Err(error) => return Err(anyhow!("http request to {url}: {error}")),
    };

    let status = http::StatusCode::from_u16(response.status())
        .with_context(|| format!("http response has invalid status {}", response.status()))?;

    let mut headers = http::HeaderMap::new();
    for name in response.headers_names() {
        let (Ok(name), Some(value)) = (
            http::HeaderName::from_bytes(name.as_bytes()),
            response.header(&name),
        ) else {
            continue;
        };

        if let Ok(value) = http::HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    }

    let mut bytes = Vec::new();
    response
        .into_reader()
        .read_to_end(&mut bytes)
        .with_context(|| format!("http response body from {url}"))?;

    let mut response = http::Response::builder()
        .status(status)
        .body(AsyncBody::from_bytes(bytes.into()))?;
    *response.headers_mut() = headers;
    Ok(response)
}

async fn read_body(body: AsyncBody) -> anyhow::Result<Vec<u8>> {
    let mut body = body;
    let mut bytes = Vec::new();
    futures::AsyncReadExt::read_to_end(&mut body, &mut bytes).await?;
    Ok(bytes)
}

fn redirect_limit(extensions: &http::Extensions) -> u32 {
    match extensions.get::<RedirectPolicy>() {
        Some(&RedirectPolicy::NoFollow) => 0,
        Some(&RedirectPolicy::FollowLimit(limit)) => limit,
        Some(&RedirectPolicy::FollowAll) | None => DEFAULT_REDIRECT_LIMIT,
    }
}
