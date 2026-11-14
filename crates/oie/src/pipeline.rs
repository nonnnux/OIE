use std::time::{Duration, SystemTime};

use anyhow::{Result, bail, ensure};
use url::Url;
use uuid::Uuid;

use crate::{
    collector::{HttpCollector, retry_after},
    config::{CollectorConfig, Source},
    coordination::backoff_ms,
    model::{IngestStats, RawResponse, RequestSlot},
    normalize::{failure_code, normalize},
    storage::Repository,
};

fn storage_failure(error: anyhow::Error) -> &'static str {
    let sqlstate = error
        .downcast_ref::<sqlx::Error>()
        .and_then(sqlx::Error::as_database_error)
        .and_then(|error| error.code());
    tracing::error!(
        error_code = "storage_failed",
        sqlstate = sqlstate.as_deref().unwrap_or("unavailable"),
        "storage operation failed"
    );
    "storage_failed"
}

fn retryable(status: Option<u16>, error: Option<&str>) -> bool {
    let transient_status = status
        .is_none_or(|s| (200..300).contains(&s) || s == 408 || s == 429 || (500..600).contains(&s));
    transient_status
        && (matches!(
            error,
            Some(
                "timeout"
                    | "transport_error"
                    | "body_read_error"
                    | "dns_error"
                    | "connection_error"
            )
        ) || (error.is_none()
            && status.is_some_and(|s| s == 408 || s == 429 || (500..600).contains(&s))))
}

async fn fetch(
    repository: &dyn Repository,
    http: &HttpCollector,
    run_id: Uuid,
    url: &Url,
    purpose: &str,
    interval: Duration,
    accept: &str,
) -> Result<RawResponse, &'static str> {
    for attempt in 1..=http.settings.max_attempts {
        let started = tokio::time::Instant::now();
        let wait_budget = Duration::from_millis(http.settings.max_rate_wait_ms);
        let slot = loop {
            if started.elapsed() >= wait_budget {
                return Err("rate_wait_exceeded");
            }
            let slot = tokio::time::timeout(
                wait_budget - started.elapsed(),
                repository.reserve_request(
                    run_id,
                    url,
                    purpose,
                    interval.as_millis() as u64,
                    http.settings.timeout_ms,
                ),
            )
            .await
            .map_err(|_| "rate_wait_exceeded")?
            .map_err(storage_failure)?;
            match slot {
                RequestSlot::Ready(id) => break id,
                RequestSlot::Blocked => return Err("origin_blocked"),
                RequestSlot::Wait(wait) => {
                    let remaining = wait_budget.saturating_sub(started.elapsed());
                    if wait > remaining {
                        return Err("rate_wait_exceeded");
                    }
                    tokio::time::sleep(wait).await;
                }
            }
        };
        let mut raw = http.request(url, Duration::ZERO, accept).await?;
        raw.id = slot;
        let mut server_wait = Duration::ZERO;
        let mut invalid_retry_header = raw.error_code == Some("invalid_retry_after");
        if let Some(header) = raw.headers.get("retry-after") {
            match retry_after(header, SystemTime::now()) {
                Ok(wait) => {
                    http.defer(url, wait).await;
                    server_wait = wait;
                }
                Err(_) => {
                    http.block(url).await;
                    invalid_retry_header = true;
                }
            }
        }
        repository
            .complete_request(run_id, purpose, &raw, server_wait, invalid_retry_header)
            .await
            .map_err(storage_failure)?;
        if invalid_retry_header {
            return Err("invalid_retry_after");
        }
        if raw.error_code.is_none()
            && raw.status.is_some_and(|status| {
                (200..300).contains(&status) || (purpose == "robots" && matches!(status, 404 | 410))
            })
        {
            return Ok(raw);
        }
        let code = raw.error_code.unwrap_or("http_status");
        if !retryable(raw.status, raw.error_code) || attempt == http.settings.max_attempts {
            return Err(code);
        }
        let backoff = Duration::from_millis(backoff_ms(
            http.settings.retry_base_ms,
            attempt,
            raw.id.as_u128(),
        ));
        let wait = backoff.max(server_wait);
        if wait > Duration::from_secs(http.settings.max_retry_wait_secs) {
            return Err("retry_budget_exceeded");
        }
        http.defer(url, wait).await;
        tokio::time::sleep(wait).await;
        tracing::warn!(%run_id, attempt, purpose, error_code = code, retry_wait_ms = wait.as_millis() as u64, "collection retry");
    }
    Err("attempts_exhausted")
}

async fn run(
    repository: &dyn Repository,
    http: &HttpCollector,
    source: &Source,
    run_id: Uuid,
) -> Result<IngestStats, &'static str> {
    let mut robots_url = source.url.clone();
    robots_url.set_path("/robots.txt");
    robots_url.set_query(None);
    let mut interval = Duration::from_millis(source.min_interval_ms);
    let robots = fetch(
        repository,
        http,
        run_id,
        &robots_url,
        "robots",
        interval,
        "text/plain",
    )
    .await?;
    if robots
        .status
        .is_some_and(|status| (200..300).contains(&status))
    {
        let text = std::str::from_utf8(&robots.body).map_err(|_| "invalid_robots")?;
        if text.trim_start().starts_with('<')
            || robots
                .headers
                .get("content-type")
                .is_some_and(|t| t.contains("text/html"))
        {
            return Err("invalid_robots");
        }
        let rules = robotxt::Robots::parse(robots.body.as_slice(), "OIE");
        let mut path = source.url.path().to_owned();
        if let Some(query) = source.url.query() {
            path.push('?');
            path.push_str(query);
        }
        if !rules.is_allowed(&path) {
            return Err("robots_denied");
        }
        if let Some(delay) = rules.crawl_delay() {
            interval = interval.max(delay);
        }
    }
    let accept = match source.collector {
        CollectorConfig::Rss => "application/rss+xml, application/xml, text/xml",
        CollectorConfig::Json { .. } => "application/json",
    };
    let raw = fetch(
        repository,
        http,
        run_id,
        &source.url,
        "content",
        interval,
        accept,
    )
    .await?;
    let documents = normalize(source, &raw.body).map_err(|error| failure_code(&error))?;
    repository
        .commit_run(run_id, &raw, &documents)
        .await
        .map_err(storage_failure)
}

pub async fn ingest(
    repository: &dyn Repository,
    http: &HttpCollector,
    source: &Source,
) -> Result<IngestStats> {
    source.validate()?;
    ensure!(source.enabled, "source is disabled");
    let run_id = repository.begin_run(source).await.map_err(|error| {
        storage_failure(error);
        anyhow::anyhow!("source {}: begin_run_failed", source.id)
    })?;
    let (_sender, shutdown) = tokio::sync::watch::channel(false);
    execute_claimed(repository, http, source, run_id, shutdown).await
}

pub async fn execute_claimed(
    repository: &dyn Repository,
    http: &HttpCollector,
    source: &Source,
    run_id: Uuid,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<IngestStats> {
    tracing::info!(%run_id, source_id = %source.id, "collection started");
    let policy = source.schedule.clone().unwrap_or_default();
    let result = {
        let heartbeat = async {
            let cadence = Duration::from_millis(policy.lease_secs * 1000 / 3);
            let mut ticks = tokio::time::interval(cadence);
            ticks.tick().await;
            loop {
                ticks.tick().await;
                if !matches!(
                    tokio::time::timeout(
                        cadence,
                        repository.renew_lease(run_id, policy.lease_secs)
                    )
                    .await,
                    Ok(Ok(true))
                ) {
                    return "lease_lost";
                }
            }
        };
        let collection = run(repository, http, source, run_id);
        tokio::pin!(collection, heartbeat);
        if *shutdown.borrow() {
            Err("cancelled")
        } else {
            tokio::select! {
                biased;
                _=shutdown.changed()=>Err("cancelled"),
                _=tokio::time::sleep(Duration::from_secs(policy.run_timeout_secs))=>Err("run_timeout"),
                result=&mut collection=>result,
                code=&mut heartbeat=>Err(code),
            }
        }
    };
    match result {
        Ok(stats) => {
            tracing::info!(%run_id, source_id = %source.id, seen = stats.seen, inserted = stats.inserted, duplicates = stats.duplicates, "collection succeeded");
            Ok(stats)
        }
        Err(code) => {
            if !matches!(
                tokio::time::timeout(Duration::from_secs(5), repository.fail_run(run_id, code))
                    .await,
                Ok(Ok(()))
            ) {
                tracing::error!(%run_id, source_id = %source.id, error_code = "failure_audit_unavailable", "could not finalize failed run");
            }
            tracing::error!(%run_id, source_id = %source.id, error_code = code, "collection failed");
            bail!("source {} run {run_id}: {code}", source.id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_denials_do_not_retry_even_if_their_body_times_out() {
        for status in [301, 302, 400, 401, 403, 404] {
            assert!(!retryable(Some(status), None));
            assert!(!retryable(Some(status), Some("timeout")));
        }
        for status in [408, 429, 500, 503] {
            assert!(retryable(Some(status), None));
        }
        assert!(retryable(None, Some("transport_error")));
        assert!(retryable(Some(200), Some("timeout")));
        assert!(!retryable(Some(200), Some("response_too_large")));
    }
}
