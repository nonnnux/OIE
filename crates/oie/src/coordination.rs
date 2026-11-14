use std::time::Duration;

use anyhow::{Result, ensure};
use sqlx::{PgConnection, Postgres, Transaction};
use url::Url;
use uuid::Uuid;

use crate::{
    config::Source,
    model::{LeasedRun, RawResponse, RequestSlot},
    normalize::sha256,
    storage::PgRepository,
};

/// Equal jitter, bounded at one hour; entropy is supplied so tests are reproducible.
pub fn backoff_ms(base_ms: u64, attempt: u32, entropy: u128) -> u64 {
    let ceiling = base_ms
        .saturating_mul(1_u64 << attempt.saturating_sub(1).min(16))
        .min(3_600_000);
    let floor = ceiling / 2;
    floor + (entropy % u128::from(ceiling - floor + 1)) as u64
}

pub(crate) async fn write_fetch(
    connection: &mut PgConnection,
    run_id: Uuid,
    purpose: &str,
    raw: &RawResponse,
) -> Result<()> {
    let result = sqlx::query("INSERT INTO fetches(id,run_id,purpose,requested_url,requested_at,received_at,status,response_headers,body,body_sha256,body_complete,error_code,remote_addr) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) ON CONFLICT(id) DO UPDATE SET requested_at=EXCLUDED.requested_at, received_at=EXCLUDED.received_at, status=EXCLUDED.status,response_headers=EXCLUDED.response_headers,body=EXCLUDED.body,body_sha256=EXCLUDED.body_sha256,body_complete=EXCLUDED.body_complete,error_code=EXCLUDED.error_code,remote_addr=EXCLUDED.remote_addr WHERE fetches.error_code='response_unobserved' AND fetches.run_id=EXCLUDED.run_id AND fetches.purpose=EXCLUDED.purpose")
        .bind(raw.id).bind(run_id).bind(purpose).bind(&raw.url).bind(raw.requested_at).bind(raw.received_at)
        .bind(raw.status.map(i32::from)).bind(serde_json::to_value(&raw.headers)?).bind(&raw.body)
        .bind(&raw.body_sha256).bind(raw.body_complete).bind(raw.error_code).bind(&raw.remote_addr).execute(connection).await?;
    ensure!(result.rows_affected() == 1, "fetch is already finalized");
    Ok(())
}

pub(crate) async fn finish_state(
    transaction: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    error: Option<&str>,
) -> Result<()> {
    let row: Option<(serde_json::Value,)> = sqlx::query_as(
        "SELECT source_snapshot FROM ingestion_runs WHERE id=$1 AND state='running' FOR UPDATE",
    )
    .bind(run_id)
    .fetch_optional(&mut **transaction)
    .await?;
    let Some((snapshot,)) = row else {
        return Ok(());
    };
    let source: Source = serde_json::from_value(snapshot)?;
    let policy = source.schedule.clone().unwrap_or_default();
    let attempt: Option<i32> =
        sqlx::query_scalar("SELECT retry_attempt FROM source_state WHERE active_run_id=$1")
            .bind(run_id)
            .fetch_optional(&mut **transaction)
            .await?;
    sqlx::query("UPDATE ingestion_runs SET state=$2,error_code=$3,finished_at=clock_timestamp() WHERE id=$1 AND state='running'")
        .bind(run_id).bind(if error.is_some(){"failed"}else{"succeeded"}).bind(error).execute(&mut **transaction).await?;
    if let Some(attempt) = attempt {
        let retry = if error.is_some() {
            attempt as u32 + 1
        } else {
            0
        };
        let regular = error.is_none() || retry >= policy.max_attempts;
        let delay = if regular {
            policy.interval_secs * 1000
        } else {
            backoff_ms(policy.retry_base_secs * 1000, retry, run_id.as_u128())
        };
        sqlx::query("UPDATE source_state SET active_run_id=NULL,lease_until=NULL,retry_attempt=$2,failure_streak=CASE WHEN $3 THEN failure_streak+1 ELSE 0 END,next_due_at=CASE WHEN enabled AND scheduled AND interval_secs IS NOT NULL THEN clock_timestamp()+($4::bigint*interval '1 millisecond') END WHERE active_run_id=$1")
            .bind(run_id).bind(if regular {0}else{retry as i32}).bind(error.is_some()).bind(delay as i64).execute(&mut **transaction).await?;
    }
    Ok(())
}

async fn start_locked(
    transaction: &mut Transaction<'_, Postgres>,
    source_id: &str,
    trigger: &str,
) -> Result<LeasedRun> {
    let (config, revision): (serde_json::Value, Uuid) =
        sqlx::query_as("SELECT config,revision_id FROM sources WHERE id=$1")
            .bind(source_id)
            .fetch_one(&mut **transaction)
            .await?;
    let source: Source = serde_json::from_value(config.clone())?;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO ingestion_runs(id,source_id,source_snapshot,source_revision_id,trigger) VALUES($1,$2,$3,$4,$5)")
        .bind(id).bind(source_id).bind(config).bind(revision).bind(trigger).execute(&mut **transaction).await?;
    sqlx::query("UPDATE source_state SET active_run_id=$2,lease_until=clock_timestamp()+($3::bigint*interval '1 second') WHERE source_id=$1")
        .bind(source_id).bind(id).bind(source.schedule.as_ref().map_or(60,|s|s.lease_secs) as i64).execute(&mut **transaction).await?;
    Ok(LeasedRun { id, source })
}

impl PgRepository {
    pub(crate) async fn operational_metrics(&self) -> Result<serde_json::Value> {
        let mut metrics: serde_json::Value =
            sqlx::query_scalar(include_str!("../queries/metrics.sql"))
                .fetch_one(&self.pool)
                .await?;
        let sources = metrics["sources"]
            .as_array_mut()
            .ok_or_else(|| anyhow::anyhow!("invalid metrics result"))?;
        let mut domains = std::collections::BTreeSet::new();
        let mut categories = std::collections::BTreeSet::new();
        let (mut enabled, mut contacted, mut successful, mut stale, mut missing) = (0, 0, 0, 0, 0);
        let (mut attempts, mut succeeded, mut failed, mut running) = (0_i64, 0_i64, 0_i64, 0_i64);
        for source in sources.iter_mut() {
            let url = Url::parse(source["url"].as_str().unwrap_or(""))?;
            source["domain"] = serde_json::json!(url.host_str());
            source["origin"] = serde_json::json!(url.origin().ascii_serialization());
            source.as_object_mut().unwrap().remove("url");
            if source["enabled"] == true {
                enabled += 1;
                domains.insert(url.host_str().unwrap_or("").to_owned());
                categories.insert(source["category"].as_str().unwrap_or("").to_owned());
                contacted += i64::from(source["observed_http_responses"].as_i64().unwrap_or(0) > 0);
                successful += i64::from(source["succeeded"].as_i64().unwrap_or(0) > 0);
                stale += i64::from(source["collection_freshness"] == "stale");
                missing += i64::from(source["missing_data"] == true);
            }
            attempts += source["attempts"].as_i64().unwrap_or(0);
            succeeded += source["succeeded"].as_i64().unwrap_or(0);
            failed += source["failed"].as_i64().unwrap_or(0);
            running += source["running"].as_i64().unwrap_or(0);
        }
        let registered = sources.len();
        metrics["coverage"] = serde_json::json!({"registered_sources":registered,"enabled_sources":enabled,"contacted_enabled_sources":contacted,"successful_enabled_sources":successful,"stale_enabled_sources":stale,"missing_data_enabled_sources":missing,"active_domains":domains,"active_categories":categories,"successful_fraction":{"numerator":successful,"denominator":enabled,"value":if enabled>0{Some(successful as f64/enabled as f64)}else{None}}});
        metrics["reliability"] = serde_json::json!({"attempts":attempts,"succeeded":succeeded,"failed":failed,"running":running,"success_fraction":{"numerator":succeeded,"denominator":succeeded+failed,"value":if succeeded+failed>0{Some(succeeded as f64/(succeeded+failed) as f64)}else{None}}});
        metrics["definitions"] = serde_json::json!({"attempts":"durably leased runs; rejected duplicate claims are excluded","success_fraction":"succeeded / (succeeded + failed); running excluded; null for zero denominator","coverage":"enabled registered sources only; no estimate of global internet completeness","recorded_fetch_attempts":"durable request intents and legacy observed fetches; a crash may occur before bytes are sent","request_retries":"sum(max(fetch records per run and purpose - 1, 0)); includes response-unobserved intents","latency":"finished_at - started_at for completed runs, including waits and retries","publication_delay":"first observation per source and content; missing dates excluded, future dates counted separately and excluded from mean"});
        Ok(metrics)
    }

    pub(crate) async fn claim_manual(&self, expected: &Source) -> Result<Uuid> {
        let source_id = &expected.id;
        let mut tx = self.pool.begin().await?;
        let (enabled,active,expired):(bool,Option<Uuid>,bool)=sqlx::query_as("SELECT enabled,active_run_id,COALESCE(lease_until<=clock_timestamp(),false) FROM source_state WHERE source_id=$1 FOR UPDATE")
            .bind(source_id).fetch_one(&mut *tx).await?;
        ensure!(enabled, "source_disabled");
        let config: serde_json::Value =
            sqlx::query_scalar("SELECT config FROM sources WHERE id=$1")
                .bind(source_id)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(
            config == serde_json::to_value(expected)?,
            "source_revision_changed"
        );
        if let Some(id) = active {
            ensure!(expired, "source_busy");
            finish_state(&mut tx, id, Some("lease_expired")).await?;
        }
        let leased = start_locked(&mut tx, source_id, "manual").await?;
        tx.commit().await?;
        Ok(leased.id)
    }

    pub(crate) async fn claim_scheduled(&self) -> Result<Option<LeasedRun>> {
        let mut tx = self.pool.begin().await?;
        let source:Option<String>=sqlx::query_scalar("SELECT source_id FROM source_state WHERE enabled AND scheduled AND interval_secs IS NOT NULL AND active_run_id IS NULL AND next_due_at<=clock_timestamp() ORDER BY next_due_at,source_id FOR UPDATE SKIP LOCKED LIMIT 1")
            .fetch_optional(&mut *tx).await?;
        let Some(source) = source else {
            return Ok(None);
        };
        let run = start_locked(&mut tx, &source, "scheduled").await?;
        tx.commit().await?;
        Ok(Some(run))
    }

    pub(crate) async fn reap_expired(&self) -> Result<u64> {
        let mut tx = self.pool.begin().await?;
        let expired:Vec<Uuid>=sqlx::query_scalar("SELECT active_run_id FROM source_state WHERE active_run_id IS NOT NULL AND lease_until<=clock_timestamp() FOR UPDATE SKIP LOCKED LIMIT 100")
            .fetch_all(&mut *tx).await?;
        for id in &expired {
            finish_state(&mut tx, *id, Some("lease_expired")).await?;
        }
        tx.commit().await?;
        Ok(expired.len() as u64)
    }

    pub(crate) async fn heartbeat(&self, run_id: Uuid, seconds: u64) -> Result<bool> {
        let result=sqlx::query("UPDATE source_state SET lease_until=clock_timestamp()+($2::bigint*interval '1 second') WHERE active_run_id=$1 AND enabled AND lease_until>clock_timestamp()")
            .bind(run_id).bind(seconds as i64).execute(&self.pool).await?;
        Ok(result.rows_affected() == 1)
    }

    pub(crate) async fn reserve(
        &self,
        run_id: Uuid,
        url: &Url,
        purpose: &str,
        interval_ms: u64,
        timeout_ms: u64,
    ) -> Result<RequestSlot> {
        let mut tx = self.pool.begin().await?;
        let lease:Option<bool>=sqlx::query_scalar("SELECT enabled AND lease_until>clock_timestamp() FROM source_state WHERE active_run_id=$1 FOR UPDATE")
            .bind(run_id).fetch_optional(&mut *tx).await?;
        ensure!(lease == Some(true), "lease_lost");
        let origin = url.origin().ascii_serialization();
        sqlx::query("INSERT INTO origin_budgets(origin,min_interval_ms) VALUES($1,$2) ON CONFLICT(origin) DO NOTHING")
            .bind(&origin).bind(interval_ms as i64).execute(&mut *tx).await?;
        let (blocked,wait):(bool,f64)=sqlx::query_as("SELECT blocked,GREATEST(0,EXTRACT(EPOCH FROM (GREATEST(next_allowed_at,cooldown_until,last_activity_at+GREATEST(min_interval_ms,$2)*interval '1 millisecond',COALESCE(reservation_until+GREATEST(min_interval_ms,$2)*interval '1 millisecond','-infinity'::timestamptz))-clock_timestamp())))::double precision FROM origin_budgets WHERE origin=$1 FOR UPDATE")
            .bind(&origin).bind(interval_ms as i64).fetch_one(&mut *tx).await?;
        sqlx::query("UPDATE origin_budgets SET min_interval_ms=GREATEST(min_interval_ms,$2) WHERE origin=$1")
            .bind(&origin).bind(interval_ms as i64).execute(&mut *tx).await?;
        if blocked {
            tx.commit().await?;
            return Ok(RequestSlot::Blocked);
        }
        if wait > 0.0 {
            tx.commit().await?;
            return Ok(RequestSlot::Wait(Duration::from_secs_f64(wait)));
        }
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO fetches(id,run_id,purpose,requested_url,requested_at,received_at,status,response_headers,body,body_sha256,body_complete,error_code,reserved_at) VALUES($1,$2,$3,$4,clock_timestamp(),clock_timestamp(),NULL,'{}',''::bytea,$5,false,'response_unobserved',clock_timestamp())")
            .bind(id).bind(run_id).bind(purpose).bind(url.as_str()).bind(sha256(b"")).execute(&mut *tx).await?;
        // The extra five seconds cover persistence; a crash keeps this origin occupied until expiry.
        sqlx::query("UPDATE origin_budgets SET active_fetch_id=$2,reservation_until=clock_timestamp()+($3::bigint*interval '1 millisecond'),last_activity_at=clock_timestamp(),next_allowed_at=clock_timestamp()+(min_interval_ms*interval '1 millisecond') WHERE origin=$1")
            .bind(origin).bind(id).bind(timeout_ms as i64+5000).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(RequestSlot::Ready(id))
    }

    pub(crate) async fn complete_slot(
        &self,
        run_id: Uuid,
        purpose: &str,
        raw: &RawResponse,
        cooldown: Duration,
        blocked: bool,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let origin = Url::parse(&raw.url)?.origin().ascii_serialization();
        sqlx::query("SELECT origin FROM origin_budgets WHERE origin=$1 FOR UPDATE")
            .bind(&origin)
            .fetch_one(&mut *tx)
            .await?;
        write_fetch(&mut tx, run_id, purpose, raw).await?;
        let duration = i64::try_from(cooldown.as_millis())
            .ok()
            .filter(|n| *n <= 315_360_000_000);
        sqlx::query("UPDATE origin_budgets SET cooldown_until=GREATEST(cooldown_until,clock_timestamp()+($2::bigint*interval '1 millisecond')),blocked=blocked OR $3,last_activity_at=clock_timestamp(),next_allowed_at=GREATEST(next_allowed_at,clock_timestamp()+(min_interval_ms*interval '1 millisecond')),active_fetch_id=CASE WHEN active_fetch_id=$4 THEN NULL ELSE active_fetch_id END,reservation_until=CASE WHEN active_fetch_id=$4 THEN NULL ELSE reservation_until END WHERE origin=$1")
            .bind(origin).bind(duration.unwrap_or(0)).bind(blocked||duration.is_none()).bind(raw.id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jitter_is_bounded_reproducible_and_exponential() {
        assert_eq!(backoff_ms(1000, 1, 0), 500);
        assert_eq!(backoff_ms(1000, 1, 500), 1000);
        assert_eq!(backoff_ms(1000, 2, 0), 1000);
        assert_eq!(backoff_ms(1000, 2, 42), backoff_ms(1000, 2, 42));
        assert!(backoff_ms(u64::MAX, 99, 1) <= 3_600_000);
    }
}
