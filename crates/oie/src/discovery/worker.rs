use super::{parse, store};
use crate::{
    collector::{HttpCollector, retry_after},
    model::{RawResponse, RequestSlot},
};
use anyhow::Result;
use sqlx::PgPool;
use std::time::{Duration, SystemTime};
use url::Url;

async fn fetch(
    pool: &PgPool,
    http: &HttpCollector,
    job: &store::Lease,
    url: &Url,
    purpose: &str,
    interval: u64,
) -> Result<RawResponse, &'static str> {
    for attempt in 0..http.settings.max_attempts {
        if !store::renew(pool, job)
            .await
            .map_err(|_| "storage_failed")?
        {
            return Err("discovery_lease_lost");
        }
        let start = tokio::time::Instant::now();
        let budget = Duration::from_millis(http.settings.max_rate_wait_ms);
        let id = loop {
            if start.elapsed() >= budget {
                return Err("rate_wait_exceeded");
            }
            let slot = store::reserve(pool, job, url, purpose, http.settings.timeout_ms, interval)
                .await
                .map_err(|_| "reservation_refused")?;
            match slot {
                RequestSlot::Ready(id) => break id,
                RequestSlot::Blocked => return Err("origin_blocked"),
                RequestSlot::Wait(wait) => {
                    tokio::time::sleep(
                        wait.min(Duration::from_millis(250))
                            .min(budget.saturating_sub(start.elapsed())),
                    )
                    .await;
                }
            }
        };
        if !store::renew(pool, job)
            .await
            .map_err(|_| "storage_failed")?
        {
            return Err("discovery_lease_lost");
        }
        let mut raw=http.request(url,Duration::ZERO,"application/rss+xml, application/atom+xml, application/json, application/xml, text/html, text/plain").await?;
        raw.id = id;
        let mut cooldown = Duration::ZERO;
        let mut blocked = raw.error_code == Some("invalid_retry_after");
        if let Some(header) = raw.headers.get("retry-after") {
            match retry_after(header, SystemTime::now()) {
                Ok(wait) => cooldown = wait,
                Err(_) => blocked = true,
            }
        }
        store::complete(pool, job, &raw, cooldown, blocked)
            .await
            .map_err(|_| "storage_failed")?;
        if blocked {
            return Err("invalid_retry_after");
        }
        if raw.error_code.is_none()
            && raw.status.is_some_and(|s| {
                (200..300).contains(&s) || (purpose == "robots" && matches!(s, 404 | 410))
            })
        {
            return Ok(raw);
        }
        let retry = raw.status.is_none_or(|s| {
            s == 408
                || s == 429
                || (500..600).contains(&s)
                || ((200..300).contains(&s) && raw.error_code == Some("timeout"))
        });
        if !retry || attempt + 1 == http.settings.max_attempts {
            return Err(raw.error_code.unwrap_or("http_status"));
        }
        if cooldown > Duration::from_secs(http.settings.max_retry_wait_secs) {
            return Err("retry_budget_exceeded");
        }
        tokio::time::sleep(cooldown.max(Duration::from_millis(20 * (1 << attempt)))).await;
    }
    Err("attempts_exhausted")
}
pub async fn once(pool: &PgPool, http: &HttpCollector) -> Result<bool> {
    let Some(job) = store::claim(pool).await? else {
        return Ok(false);
    };
    let result = run(pool, http, &job).await;
    match result {
        Ok((raw, inspection)) => {
            store::finish(pool, &job, Some(&raw), Some(&inspection), None).await?
        }
        Err(code) => store::finish(pool, &job, None, None, Some(code)).await?,
    }
    Ok(true)
}
async fn run(
    pool: &PgPool,
    http: &HttpCollector,
    job: &store::Lease,
) -> Result<(RawResponse, parse::Inspection), &'static str> {
    if http.settings.allow_loopback_fixtures != job.policy.fixture {
        return Err("fixture_policy_mismatch");
    }
    let mut robots = job.url.clone();
    robots.set_path("/robots.txt");
    robots.set_query(None);
    let robots = fetch(
        pool,
        http,
        job,
        &robots,
        "robots",
        job.policy.min_interval_ms,
    )
    .await?;
    let mut interval = job.policy.min_interval_ms;
    let mut sitemaps = vec![];
    if robots.status.is_some_and(|s| (200..300).contains(&s)) {
        let text = std::str::from_utf8(&robots.body).map_err(|_| "invalid_robots")?;
        if text.trim_start().starts_with('<')
            || robots
                .headers
                .get("content-type")
                .is_some_and(|t| t.contains("html"))
        {
            return Err("invalid_robots");
        }
        let rules = robotxt::Robots::parse(&robots.body, "OIE");
        let mut path = job.url.path().to_string();
        if let Some(q) = job.url.query() {
            path.push('?');
            path.push_str(q);
        }
        if !rules.is_allowed(&path) {
            return Err("robots_denied");
        }
        if let Some(delay) = rules.crawl_delay() {
            interval = interval.max(delay.as_millis().min(u64::MAX as u128) as u64);
        }
        for line in text.lines().take(10000) {
            if let Some((key, url)) = line.split_once(':')
                && key.eq_ignore_ascii_case("sitemap")
                && let Ok(url) = super::canonical(url.trim(), job.policy.fixture)
            {
                sitemaps.push(parse::Reference {
                    url,
                    relation: "sitemap_reference".into(),
                    documented_json: false,
                });
            }
        }
    }
    let raw = fetch(pool, http, job, &job.url, "content", interval).await?;
    let mut inspection = parse::inspect(
        &job.url,
        &raw.body,
        raw.headers
            .get("content-type")
            .map(String::as_str)
            .unwrap_or(""),
        job.documented_json,
        job.policy.fixture,
        job.policy.directory_sitemap_only,
    )
    .map_err(|_| "invalid_discovery_metadata")?;
    for r in sitemaps.into_iter().take(8) {
        if !inspection.references.iter().any(|a| a.url == r.url)
            && inspection.references.len() < 256
        {
            inspection.references.push(r);
        }
    }
    Ok((raw, inspection))
}
