use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{Result, ensure};
use chrono::Utc;
use reqwest::{Client, redirect::Policy};
use tokio::{sync::Mutex, time::Instant};
use url::Url;
use uuid::Uuid;

use crate::{
    config::{HttpSettings, validate_url},
    model::RawResponse,
    normalize::sha256,
    policy::{DnsResolver, SystemDns, resolve_public},
};

#[derive(Default)]
struct OriginState {
    last_request: Option<Instant>,
    interval: Duration,
    cooldown: Option<Instant>,
    blocked: bool,
}

#[derive(Clone)]
pub struct HttpCollector {
    user_agent: String,
    resolver: Arc<dyn DnsResolver>,
    pub settings: HttpSettings,
    origins: Arc<Mutex<HashMap<String, OriginState>>>,
}

impl HttpCollector {
    pub fn new(user_agent: &str, settings: HttpSettings) -> Result<Self> {
        settings.validate()?;
        ensure!(
            user_agent.starts_with("OIE/"),
            "user agent must identify OIE"
        );
        Self::client_builder(user_agent, &settings).build()?;
        Ok(Self {
            user_agent: user_agent.to_owned(),
            resolver: Arc::new(SystemDns),
            settings,
            origins: Arc::default(),
        })
    }

    fn client_builder(user_agent: &str, settings: &HttpSettings) -> reqwest::ClientBuilder {
        Client::builder()
            .user_agent(user_agent)
            .timeout(Duration::from_millis(settings.timeout_ms))
            .connect_timeout(Duration::from_millis(settings.timeout_ms.min(5000)))
            .redirect(Policy::none())
            .no_proxy()
            .retry(reqwest::retry::never())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
    }

    pub fn with_dns_resolver(mut self, resolver: Arc<dyn DnsResolver>) -> Self {
        self.resolver = resolver;
        self
    }

    async fn pace(&self, url: &Url, interval: Duration) -> Result<(), &'static str> {
        let mut origins = self.origins.lock().await;
        let state = origins
            .entry(url.origin().ascii_serialization())
            .or_default();
        if state.blocked {
            return Err("origin_blocked");
        }
        state.interval = state.interval.max(interval);
        let mut next = state
            .last_request
            .and_then(|last| last.checked_add(state.interval));
        if let Some(cooldown) = state.cooldown {
            next = Some(next.map_or(cooldown, |t| t.max(cooldown)));
        }
        if let Some(next) = next {
            tokio::time::sleep_until(next).await;
        }
        state.last_request = Some(Instant::now());
        Ok(())
    }

    pub async fn defer(&self, url: &Url, wait: Duration) {
        let mut origins = self.origins.lock().await;
        let state = origins
            .entry(url.origin().ascii_serialization())
            .or_default();
        match Instant::now().checked_add(wait) {
            Some(next) => state.cooldown = Some(state.cooldown.map_or(next, |old| old.max(next))),
            None => state.blocked = true,
        }
    }

    pub async fn block(&self, url: &Url) {
        self.origins
            .lock()
            .await
            .entry(url.origin().ascii_serialization())
            .or_default()
            .blocked = true;
    }

    pub async fn request(
        &self,
        url: &Url,
        interval: Duration,
        accept: &str,
    ) -> Result<RawResponse, &'static str> {
        self.pace(url, interval).await?;
        let mut raw = RawResponse {
            id: Uuid::new_v4(),
            url: url.to_string(),
            requested_at: Utc::now(),
            received_at: Utc::now(),
            status: None,
            headers: BTreeMap::new(),
            body: Vec::new(),
            body_sha256: String::new(),
            body_complete: false,
            error_code: None,
            remote_addr: None,
        };
        let started = Instant::now();
        let result = if validate_url(url).is_err() {
            Err("ssrf_blocked")
        } else {
            resolve_public(
                url,
                &self.resolver,
                self.settings.allow_loopback_fixtures,
                Duration::from_millis(self.settings.timeout_ms),
            )
            .await
        };
        let client = match result {
            Ok(addresses) => {
                let Some(remaining) =
                    Duration::from_millis(self.settings.timeout_ms).checked_sub(started.elapsed())
                else {
                    raw.error_code = Some("timeout");
                    raw.body_sha256 = sha256(b"");
                    raw.received_at = Utc::now();
                    return Ok(raw);
                };
                Self::client_builder(&self.user_agent, &self.settings)
                    .resolve_to_addrs(url.host_str().ok_or("ssrf_blocked")?, &addresses)
                    .timeout(remaining)
                    .build()
                    .map_err(|_| "client_configuration")?
            }
            Err(code) => {
                raw.error_code = Some(code);
                raw.body_sha256 = sha256(b"");
                raw.received_at = Utc::now();
                return Ok(raw);
            }
        };
        match client
            .get(url.clone())
            .header("Accept", accept)
            .header("Accept-Encoding", "identity")
            .send()
            .await
        {
            Err(error) => {
                raw.error_code = Some(if error.is_timeout() {
                    "timeout"
                } else if error.is_connect() {
                    "connection_error"
                } else {
                    "transport_error"
                })
            }
            Ok(mut response) => {
                raw.status = Some(response.status().as_u16());
                raw.remote_addr = response.remote_addr().map(|address| address.to_string());
                let invalid_retry_header = response.headers().get_all("retry-after").iter().count()
                    > 1
                    || response
                        .headers()
                        .get("retry-after")
                        .is_some_and(|v| v.to_str().is_err());
                for key in [
                    "content-type",
                    "content-length",
                    "content-encoding",
                    "date",
                    "etag",
                    "last-modified",
                    "retry-after",
                ] {
                    if let Some(value) = response.headers().get(key).and_then(|h| h.to_str().ok()) {
                        raw.headers.insert(key.to_owned(), value.to_owned());
                    }
                }
                loop {
                    match response.chunk().await {
                        Ok(Some(chunk)) => {
                            let remaining = self.settings.max_response_bytes - raw.body.len();
                            raw.body
                                .extend_from_slice(&chunk[..chunk.len().min(remaining)]);
                            if chunk.len() > remaining {
                                raw.error_code = Some("response_too_large");
                                break;
                            }
                        }
                        Ok(None) => {
                            raw.body_complete = true;
                            break;
                        }
                        Err(error) => {
                            raw.error_code = Some(if error.is_timeout() {
                                "timeout"
                            } else {
                                "body_read_error"
                            });
                            break;
                        }
                    }
                }
                if raw.body_complete
                    && raw
                        .headers
                        .get("content-encoding")
                        .is_some_and(|encoding| !encoding.trim().eq_ignore_ascii_case("identity"))
                {
                    raw.error_code = Some("unsupported_content_encoding");
                }
                if invalid_retry_header {
                    raw.error_code = Some("invalid_retry_after");
                }
            }
        }
        raw.received_at = Utc::now();
        raw.body_sha256 = sha256(&raw.body);
        Ok(raw)
    }
}

pub fn retry_after(value: &str, now: SystemTime) -> Result<Duration> {
    if let Ok(seconds) = value.trim().parse::<u64>() {
        return Ok(Duration::from_secs(seconds));
    }
    Ok(httpdate::parse_http_date(value)?
        .duration_since(now)
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn rate_limit_is_shared_by_origin_and_honors_cooldown() {
        let http = HttpCollector::new("OIE/0.1", HttpSettings::default()).unwrap();
        let first = Url::parse("https://example.org/rss").unwrap();
        let second = Url::parse("https://example.org/json").unwrap();
        let start = Instant::now();
        http.pace(&first, Duration::from_secs(2)).await.unwrap();
        http.pace(&second, Duration::from_millis(1)).await.unwrap();
        assert_eq!(start.elapsed(), Duration::from_secs(2));
        http.defer(&first, Duration::from_secs(4)).await;
        http.pace(&second, Duration::from_secs(2)).await.unwrap();
        assert_eq!(start.elapsed(), Duration::from_secs(6));
        http.block(&first).await;
        assert!(http.pace(&second, Duration::ZERO).await.is_err());
    }

    #[test]
    fn retry_after_supports_delta_and_dates_without_shortening_waits() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        assert_eq!(retry_after("120", now).unwrap(), Duration::from_secs(120));
        let date = httpdate::fmt_http_date(now + Duration::from_secs(15));
        assert_eq!(retry_after(&date, now).unwrap(), Duration::from_secs(15));
        assert_eq!(
            retry_after(&httpdate::fmt_http_date(now - Duration::from_secs(1)), now).unwrap(),
            Duration::ZERO
        );
        assert!(retry_after("invalid", now).is_err());
    }
}
