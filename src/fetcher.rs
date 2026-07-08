use crate::error::AppError;
use dashmap::DashMap;
use futures_util::StreamExt;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use url::Url;

pub(crate) const DEFINITIONS_LIMIT: usize = 1024 * 1024;
pub(crate) const TEMPLATE_LIMIT: usize = 256 * 1024;
pub(crate) const SNIPPET_LIMIT: usize = 256 * 1024;

#[derive(Clone)]
pub(crate) struct PublicFetcher {
    definitions_cache: Arc<DashMap<String, CachedDefinition>>,
    definitions_cache_ttl: Duration,
    connect_timeout: Duration,
    request_timeout: Duration,
}

#[derive(Clone)]
struct CachedDefinition {
    source: String,
    fetched_at: Instant,
}

impl PublicFetcher {
    pub(crate) fn new(
        definitions_cache_ttl: Duration,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Self {
        Self {
            definitions_cache: Arc::new(DashMap::new()),
            definitions_cache_ttl,
            connect_timeout,
            request_timeout,
        }
    }

    pub(crate) fn parse_https_url(&self, raw: &str, label: &str) -> Result<Url, AppError> {
        let url = Url::parse(raw.trim()).map_err(|error| {
            AppError::bad_request(format!("{label} URL is not a valid URL: {error}"))
        })?;

        if url.scheme() != "https" {
            return Err(AppError::bad_request(format!("{label} URL must use HTTPS")));
        }

        if url.host_str().is_none() {
            return Err(AppError::bad_request(format!(
                "{label} URL must include a hostname"
            )));
        }

        if !url.username().is_empty() || url.password().is_some() {
            return Err(AppError::bad_request(format!(
                "{label} URL must not include credentials"
            )));
        }

        Ok(url)
    }

    pub(crate) async fn fetch_definitions(&self, url: &Url) -> Result<String, AppError> {
        let cache_key = url.as_str().to_string();

        if let Some(cached) = self.definitions_cache.get(&cache_key) {
            if cached.fetched_at.elapsed() < self.definitions_cache_ttl {
                return Ok(cached.source.clone());
            }
        }

        let source = self
            .fetch_lua_source(url, DEFINITIONS_LIMIT, "definitions")
            .await?;
        validate_lua_source(&source, "definitions")?;

        self.definitions_cache.insert(
            cache_key,
            CachedDefinition {
                source: source.clone(),
                fetched_at: Instant::now(),
            },
        );

        Ok(source)
    }

    pub(crate) async fn fetch_template(&self, url: &Url) -> Result<String, AppError> {
        let source = self
            .fetch_lua_source(url, TEMPLATE_LIMIT, "template")
            .await?;
        validate_lua_source(&source, "template")?;
        Ok(source)
    }

    async fn fetch_lua_source(
        &self,
        url: &Url,
        limit: usize,
        label: &str,
    ) -> Result<String, AppError> {
        let host = url
            .host_str()
            .ok_or_else(|| AppError::bad_request(format!("{label} URL must include a hostname")))?;
        let port = url.port_or_known_default().unwrap_or(443);

        let addrs = resolve_public_addrs(host, port, label).await?;
        let client = reqwest::Client::builder()
            .connect_timeout(self.connect_timeout)
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(host, &addrs)
            .timeout(self.request_timeout)
            .user_agent("mooncode/0.1")
            .build()
            .map_err(|error| AppError::internal(format!("failed to build HTTP client: {error}")))?;

        let response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|error| AppError::upstream(format!("failed to fetch {label}: {error}")))?;

        let status = response.status();
        if !status.is_success() {
            return Err(AppError::upstream(format!(
                "{label} URL returned HTTP {status}"
            )));
        }

        if let Some(content_length) = response.content_length() {
            if content_length > limit as u64 {
                return Err(AppError::payload_too_large(format!(
                    "{label} exceeds the {} byte limit",
                    limit
                )));
            }
        }

        let mut body = Vec::new();
        let mut stream = response.bytes_stream();

        while let Some(chunk) = stream.next().await {
            let chunk = chunk
                .map_err(|error| AppError::upstream(format!("failed to read {label}: {error}")))?;

            if body.len() + chunk.len() > limit {
                return Err(AppError::payload_too_large(format!(
                    "{label} exceeds the {} byte limit",
                    limit
                )));
            }

            body.extend_from_slice(&chunk);
        }

        String::from_utf8(body)
            .map_err(|_| AppError::bad_request(format!("{label} must be valid UTF-8")))
    }
}

pub(crate) fn validate_lua_source(source: &str, label: &str) -> Result<(), AppError> {
    full_moon::parse(source).map_err(|error| {
        AppError::bad_request(format!("{label} is not valid Lua syntax: {error:?}"))
    })?;

    Ok(())
}

async fn resolve_public_addrs(
    host: &str,
    port: u16,
    label: &str,
) -> Result<Vec<SocketAddr>, AppError> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| AppError::upstream(format!("failed to resolve {label} URL: {error}")))?
        .collect();

    if addrs.is_empty() {
        return Err(AppError::upstream(format!(
            "{label} URL hostname did not resolve"
        )));
    }

    for addr in &addrs {
        if !is_public_ip(addr.ip()) {
            return Err(AppError::bad_request(format!(
                "{label} URL resolves to a non-public address"
            )));
        }
    }

    Ok(addrs)
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_ipv4(ip),
        IpAddr::V6(ip) => is_public_ipv6(ip),
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, d] = ip.octets();

    if a == 0 || a == 10 || a == 127 || a >= 224 || (a == 169 && b == 254) {
        return false;
    }

    if a == 172 && (16..=31).contains(&b) {
        return false;
    }

    if a == 192 && b == 168 {
        return false;
    }

    if a == 100 && (64..=127).contains(&b) {
        return false;
    }

    if a == 192 && b == 0 && c == 0 {
        return false;
    }

    if a == 192 && b == 0 && c == 2 {
        return false;
    }

    if a == 198 && (b == 18 || b == 19) {
        return false;
    }

    if a == 198 && b == 51 && c == 100 {
        return false;
    }

    if a == 203 && b == 0 && c == 113 {
        return false;
    }

    !(a == 255 && b == 255 && c == 255 && d == 255)
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return false;
    }

    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_public_ipv4(mapped);
    }

    let segments = ip.segments();

    if segments[..6].iter().all(|segment| *segment == 0) {
        return false;
    }

    if (segments[0] & 0xffc0) == 0xfe80 {
        return false;
    }

    if (segments[0] & 0xfe00) == 0xfc00 {
        return false;
    }

    if segments[0] == 0x0100 && segments[1] == 0 {
        return false;
    }

    if segments[0] == 0x2001 && segments[1] == 0x0db8 {
        return false;
    }

    if segments[0] == 0x2001 && segments[1] == 0x0002 {
        return false;
    }

    if segments[0] == 0x2001 && (segments[1] & 0xfff0) == 0x0020 {
        return false;
    }

    (segments[0] & 0xe000) == 0x2000
}
