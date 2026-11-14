use std::{str::FromStr, time::Duration};

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use sqlx::{
    ConnectOptions, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

use crate::{
    config::Source,
    model::{
        DocumentView, IngestStats, LeasedRun, NormalizedDocument, RawResponse, RequestSlot,
        SearchQuery,
    },
};

#[async_trait]
pub trait Repository: Send + Sync {
    async fn discovery_read(
        &self,
        resource: &str,
        query: &crate::discovery::store::Query,
    ) -> Result<serde_json::Value>;
    async fn evaluation_read(
        &self,
        resource: &str,
        query: &crate::evaluation::Query,
    ) -> Result<serde_json::Value>;
    async fn register_source(&self, source: &Source) -> Result<()>;
    async fn configure_schedule(&self, source_id: &str, enabled: bool) -> Result<()>;
    async fn begin_run(&self, source: &Source) -> Result<Uuid>;
    async fn record_fetch(&self, run_id: Uuid, purpose: &str, raw: &RawResponse) -> Result<()>;
    async fn commit_run(
        &self,
        run_id: Uuid,
        raw: &RawResponse,
        documents: &[NormalizedDocument],
    ) -> Result<IngestStats>;
    async fn fail_run(&self, run_id: Uuid, code: &str) -> Result<()>;
    async fn search(&self, query: &SearchQuery) -> Result<Vec<DocumentView>>;
    async fn get_document(&self, id: Uuid) -> Result<Option<DocumentView>>;
    async fn list_sources(&self) -> Result<Vec<serde_json::Value>>;
    async fn health(&self) -> Result<()>;
    async fn claim_due(&self) -> Result<Option<LeasedRun>>;
    async fn recover_expired(&self) -> Result<u64>;
    async fn renew_lease(&self, run_id: Uuid, lease_secs: u64) -> Result<bool>;
    async fn reserve_request(
        &self,
        run_id: Uuid,
        url: &url::Url,
        purpose: &str,
        interval_ms: u64,
        timeout_ms: u64,
    ) -> Result<RequestSlot>;
    async fn complete_request(
        &self,
        run_id: Uuid,
        purpose: &str,
        raw: &RawResponse,
        cooldown: Duration,
        blocked: bool,
    ) -> Result<()>;
    async fn metrics(&self) -> Result<serde_json::Value>;
    async fn integrity(&self) -> Result<serde_json::Value>;
    async fn retention(&self) -> Result<serde_json::Value>;
    async fn audit(&self, actor: &str, action: &str) -> Result<()>;
    async fn graph_read(
        &self,
        kind: crate::graph_read::ReadKind,
        id: Option<&str>,
        query: &crate::graph_read::GraphQuery,
    ) -> Result<serde_json::Value>;
    async fn projection_health(&self, namespace: Uuid) -> Result<serde_json::Value>;
    async fn semantic_read(
        &self,
        resource: &str,
        id: Option<&str>,
        query: &crate::semantic::read::Query,
    ) -> Result<serde_json::Value>;
}

#[derive(Clone)]
pub struct PgRepository {
    pub(crate) pool: PgPool,
}

// shortcut: latest 20 provenance entries per document, add evidence pagination when history browsing is needed.
const DOCUMENT_SELECT: &str = r#"
SELECT d.*,
  (SELECT COUNT(*) FROM document_evidence e WHERE e.document_id = d.id) AS evidence_count,
  COALESCE((SELECT jsonb_agg(p) FROM (
    SELECT e.id AS evidence_id, r.source_id, r.source_snapshot,
      e.fetch_id, f.run_id, f.requested_url, f.body_sha256 AS raw_body_sha256,
      e.item_locator, e.source_item_key, e.reported_url,
      e.observed_at, e.reported_published_at, e.reported_modified_at
    FROM document_evidence e
    JOIN fetches f ON f.id = e.fetch_id
    JOIN ingestion_runs r ON r.id = f.run_id
    WHERE e.document_id = d.id
    ORDER BY e.observed_at DESC, e.id DESC LIMIT 20
  ) p), '[]'::jsonb) AS provenance
FROM documents d
"#;

impl PgRepository {
    pub fn pool_for_operations(&self) -> PgPool {
        self.pool.clone()
    }
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn connect(database_url: &str) -> Result<Self> {
        let options = PgConnectOptions::from_str(database_url)?.disable_statement_logging();
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .acquire_timeout(Duration::from_secs(5))
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET statement_timeout = '15s'")
                        .execute(&mut *connection)
                        .await?;
                    sqlx::query("SET TIME ZONE 'UTC'")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(options)
            .await
            .context("cannot connect to PostgreSQL")?;
        Ok(Self { pool })
    }

    pub async fn migrate(&self) -> Result<()> {
        sqlx::migrate!("./migrations")
            .run(&self.pool)
            .await
            .context("database migration failed")?;
        Ok(())
    }
}

#[async_trait]
impl Repository for PgRepository {
    async fn discovery_read(
        &self,
        resource: &str,
        query: &crate::discovery::store::Query,
    ) -> Result<serde_json::Value> {
        crate::discovery::store::read(&self.pool, resource, query).await
    }
    async fn evaluation_read(
        &self,
        resource: &str,
        query: &crate::evaluation::Query,
    ) -> Result<serde_json::Value> {
        crate::evaluation::read(&self.pool, resource, query).await
    }
    async fn register_source(&self, source: &Source) -> Result<()> {
        source.validate()?;
        let mut transaction = self.pool.begin().await?;
        sqlx::query("INSERT INTO sources(id, config) VALUES ($1, $2) ON CONFLICT(id) DO UPDATE SET config = EXCLUDED.config, updated_at = clock_timestamp()")
            .bind(&source.id).bind(serde_json::to_value(source)?).execute(&mut *transaction).await?;
        sqlx::query("INSERT INTO source_controls(source_id) VALUES($1) ON CONFLICT DO NOTHING")
            .bind(&source.id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query("INSERT INTO source_revisions(id,source_id,config,config_sha256) SELECT $1,id,config,encode(sha256(convert_to(config::text,'UTF8')),'hex') FROM sources WHERE id=$2 ON CONFLICT(source_id,config_sha256) DO NOTHING")
            .bind(Uuid::new_v4()).bind(&source.id).execute(&mut *transaction).await?;
        sqlx::query("UPDATE sources s SET revision_id=r.id FROM source_revisions r WHERE s.id=$1 AND r.source_id=s.id AND r.config=s.config")
            .bind(&source.id).execute(&mut *transaction).await?;
        sqlx::query("INSERT INTO source_state(source_id,enabled,interval_secs) VALUES($1,$2,$3) ON CONFLICT(source_id) DO UPDATE SET enabled=EXCLUDED.enabled, interval_secs=EXCLUDED.interval_secs, scheduled=source_state.scheduled AND EXCLUDED.enabled AND EXCLUDED.interval_secs IS NOT NULL, next_due_at=CASE WHEN NOT source_state.scheduled OR NOT EXCLUDED.enabled OR EXCLUDED.interval_secs IS NULL THEN NULL WHEN NOT source_state.enabled OR source_state.interval_secs IS DISTINCT FROM EXCLUDED.interval_secs THEN clock_timestamp() ELSE COALESCE(source_state.next_due_at,clock_timestamp()) END")
            .bind(&source.id).bind(source.enabled).bind(source.schedule.as_ref().map(|s|s.interval_secs as i64)).execute(&mut *transaction).await?;
        if !source.enabled {
            let active: Option<Uuid> =
                sqlx::query_scalar("SELECT active_run_id FROM source_state WHERE source_id=$1")
                    .bind(&source.id)
                    .fetch_one(&mut *transaction)
                    .await?;
            if let Some(run) = active {
                crate::coordination::finish_state(&mut transaction, run, Some("source_disabled"))
                    .await?;
            }
        }
        sqlx::query("INSERT INTO origin_budgets(origin,min_interval_ms) VALUES($1,$2) ON CONFLICT(origin) DO UPDATE SET min_interval_ms=GREATEST(origin_budgets.min_interval_ms,EXCLUDED.min_interval_ms)")
            .bind(source.url.origin().ascii_serialization()).bind(source.min_interval_ms as i64).execute(&mut *transaction).await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn configure_schedule(&self, source_id: &str, enabled: bool) -> Result<()> {
        let result = sqlx::query("UPDATE source_state SET scheduled=$2, next_due_at=CASE WHEN $2 AND enabled AND interval_secs IS NOT NULL THEN COALESCE(next_due_at,clock_timestamp()) ELSE NULL END WHERE source_id=$1")
            .bind(source_id).bind(enabled).execute(&self.pool).await?;
        ensure!(result.rows_affected() == 1, "source_not_registered");
        Ok(())
    }

    async fn begin_run(&self, source: &Source) -> Result<Uuid> {
        self.register_source(source).await?;
        self.claim_manual(source).await
    }

    async fn record_fetch(&self, run_id: Uuid, purpose: &str, raw: &RawResponse) -> Result<()> {
        crate::coordination::write_fetch(&mut *self.pool.acquire().await?, run_id, purpose, raw)
            .await?;
        Ok(())
    }

    async fn commit_run(
        &self,
        run_id: Uuid,
        raw: &RawResponse,
        documents: &[NormalizedDocument],
    ) -> Result<IngestStats> {
        let mut transaction = self.pool.begin().await?;
        let lease: bool = sqlx::query_scalar("SELECT enabled AND lease_until>clock_timestamp() FROM source_state WHERE active_run_id=$1 FOR UPDATE")
            .bind(run_id).fetch_one(&mut *transaction).await?;
        ensure!(lease, "lease_lost");
        let state: String =
            sqlx::query_scalar("SELECT state FROM ingestion_runs WHERE id = $1 FOR UPDATE")
                .bind(run_id)
                .fetch_one(&mut *transaction)
                .await?;
        ensure!(state == "running", "run is already finalized");
        let observed_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT received_at FROM fetches WHERE id=$1 AND run_id=$2 AND purpose='content' AND body_complete AND error_code IS NULL AND status BETWEEN 200 AND 299 AND body_sha256=$3")
            .bind(raw.id).bind(run_id).bind(&raw.body_sha256).fetch_one(&mut *transaction).await?;
        let mut stats = IngestStats {
            seen: documents.len(),
            ..IngestStats::default()
        };
        let mut ordered: Vec<_> = documents.iter().collect();
        ordered.sort_by(|a, b| a.content_sha256.cmp(&b.content_sha256));
        for document in ordered {
            let inserted: Option<Uuid> = sqlx::query_scalar("INSERT INTO documents(id, content_sha256, normalization_version, title, body) VALUES ($1,$2,1,$3,$4) ON CONFLICT(content_sha256) DO NOTHING RETURNING id")
                .bind(Uuid::new_v4()).bind(&document.content_sha256).bind(&document.title).bind(&document.body)
                .fetch_optional(&mut *transaction).await?;
            let document_id = if let Some(id) = inserted {
                stats.inserted += 1;
                id
            } else {
                sqlx::query_scalar("SELECT id FROM documents WHERE content_sha256=$1")
                    .bind(&document.content_sha256)
                    .fetch_one(&mut *transaction)
                    .await?
            };
            sqlx::query("INSERT INTO document_evidence(id,document_id,fetch_id,item_locator,source_item_key,reported_url,reported_published_at,reported_modified_at,observed_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)")
                .bind(Uuid::new_v4()).bind(document_id).bind(raw.id).bind(&document.item_locator)
                .bind(&document.source_item_key).bind(&document.reported_url)
                .bind(document.reported_published_at).bind(document.reported_modified_at).bind(observed_at)
                .execute(&mut *transaction).await?;
        }
        stats.duplicates = stats.seen - stats.inserted;
        sqlx::query(
            "UPDATE ingestion_runs SET documents_seen=$2, documents_inserted=$3 WHERE id=$1",
        )
        .bind(run_id)
        .bind(i32::try_from(stats.seen)?)
        .bind(i32::try_from(stats.inserted)?)
        .execute(&mut *transaction)
        .await?;
        crate::coordination::finish_state(&mut transaction, run_id, None).await?;
        transaction.commit().await?;
        Ok(stats)
    }

    async fn fail_run(&self, run_id: Uuid, code: &str) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("SELECT source_id FROM source_state WHERE source_id=(SELECT source_id FROM ingestion_runs WHERE id=$1) FOR UPDATE")
            .bind(run_id)
            .fetch_optional(&mut *transaction)
            .await?;
        crate::coordination::finish_state(&mut transaction, run_id, Some(code)).await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn search(&self, query: &SearchQuery) -> Result<Vec<DocumentView>> {
        query.validate()?;
        let text = query
            .q
            .trim()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{text}%");
        let mut sql = sqlx::QueryBuilder::<sqlx::Postgres>::new(DOCUMENT_SELECT);
        sql.push(" WHERE (d.title ILIKE ")
            .push_bind(&pattern)
            .push(r#" ESCAPE '\' OR d.body ILIKE "#)
            .push_bind(&pattern)
            .push(r#" ESCAPE '\')"#);
        if let Some(source) = &query.source {
            sql.push(" AND EXISTS (SELECT 1 FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.document_id=d.id AND r.source_id=")
                .push_bind(source).push(")");
        }
        sql.push(" ORDER BY d.first_ingested_at DESC, d.id DESC LIMIT ")
            .push_bind(query.limit.unwrap_or(20))
            .push(" OFFSET ")
            .push_bind(query.offset.unwrap_or(0));
        Ok(sql.build_query_as().fetch_all(&self.pool).await?)
    }

    async fn get_document(&self, id: Uuid) -> Result<Option<DocumentView>> {
        Ok(sqlx::QueryBuilder::<sqlx::Postgres>::new(DOCUMENT_SELECT)
            .push(" WHERE d.id=")
            .push_bind(id)
            .build_query_as()
            .fetch_optional(&self.pool)
            .await?)
    }

    async fn list_sources(&self) -> Result<Vec<serde_json::Value>> {
        Ok(sqlx::query_scalar("SELECT config FROM sources ORDER BY id")
            .fetch_all(&self.pool)
            .await?)
    }

    async fn health(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    async fn claim_due(&self) -> Result<Option<LeasedRun>> {
        self.claim_scheduled().await
    }
    async fn recover_expired(&self) -> Result<u64> {
        self.reap_expired().await
    }
    async fn renew_lease(&self, run_id: Uuid, seconds: u64) -> Result<bool> {
        self.heartbeat(run_id, seconds).await
    }
    async fn reserve_request(
        &self,
        run_id: Uuid,
        url: &url::Url,
        purpose: &str,
        interval_ms: u64,
        timeout_ms: u64,
    ) -> Result<RequestSlot> {
        self.reserve(run_id, url, purpose, interval_ms, timeout_ms)
            .await
    }
    async fn complete_request(
        &self,
        run_id: Uuid,
        purpose: &str,
        raw: &RawResponse,
        cooldown: Duration,
        blocked: bool,
    ) -> Result<()> {
        self.complete_slot(run_id, purpose, raw, cooldown, blocked)
            .await
    }
    async fn metrics(&self) -> Result<serde_json::Value> {
        self.operational_metrics().await
    }
    async fn integrity(&self) -> Result<serde_json::Value> {
        crate::resilience::integrity(&self.pool).await
    }
    async fn retention(&self) -> Result<serde_json::Value> {
        crate::resilience::retention_dry_run(&self.pool).await
    }
    async fn audit(&self, actor: &str, action: &str) -> Result<()> {
        crate::resilience::audit(&self.pool, actor, action, serde_json::json!({})).await
    }
    async fn graph_read(
        &self,
        kind: crate::graph_read::ReadKind,
        id: Option<&str>,
        query: &crate::graph_read::GraphQuery,
    ) -> Result<serde_json::Value> {
        crate::graph_read::read(&self.pool, kind, id, query).await
    }
    async fn projection_health(&self, namespace: Uuid) -> Result<serde_json::Value> {
        crate::projection::health(&self.pool, namespace).await
    }
    async fn semantic_read(
        &self,
        resource: &str,
        id: Option<&str>,
        query: &crate::semantic::read::Query,
    ) -> Result<serde_json::Value> {
        crate::semantic::read::read(&self.pool, resource, id, query).await
    }
}
