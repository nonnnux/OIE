use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::normalize::sha256;

pub async fn audit(pool: &PgPool, actor: &str, action: &str, details: Value) -> Result<()> {
    ensure!(
        actor.len() <= 128 && action.len() <= 128,
        "invalid audit labels"
    );
    sqlx::query("INSERT INTO audit_events(id,actor,action,details) VALUES($1,$2,$3,$4)")
        .bind(Uuid::new_v4())
        .bind(actor)
        .bind(action)
        .bind(details)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn integrity(pool: &PgPool) -> Result<Value> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let mut checks: Value = sqlx::query_scalar(include_str!("../queries/integrity.sql"))
        .fetch_one(&mut *tx)
        .await?;
    let mut cursor = None::<Uuid>;
    let mut hash_errors = 0_i64;
    loop {
        let docs:Vec<(Uuid,String,String,String)>=sqlx::query_as("SELECT id,title,body,content_sha256 FROM documents WHERE $1::uuid IS NULL OR id>$1 ORDER BY id LIMIT 100")
            .bind(cursor).fetch_all(&mut *tx).await?;
        if docs.is_empty() {
            break;
        }
        for (id, title, body, expected) in docs {
            if sha256(&serde_json::to_vec(&(1, &title, &body))?) != expected {
                hash_errors += 1;
            }
            cursor = Some(id);
        }
    }
    checks["document_hash_mismatch"] = json!(hash_errors);
    let graph_exists: bool = sqlx::query_scalar("SELECT to_regclass('graph_outbox') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?;
    if graph_exists {
        let graph: Value = sqlx::query_scalar(include_str!("../queries/graph_integrity.sql"))
            .fetch_one(&mut *tx)
            .await?;
        checks
            .as_object_mut()
            .unwrap()
            .extend(graph.as_object().unwrap().clone());
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('semantic_runs') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        let mut invalid = 0_i64;
        let mut cursor = String::new();
        loop {
            let rows:Vec<(String,String,String,Value)>=sqlx::query_as("SELECT d.title,d.body,d.content_sha256,to_jsonb(s) FROM semantic_runs s JOIN documents d ON d.id=s.document_id WHERE s.id>$1 ORDER BY s.id LIMIT 64").bind(&cursor).fetch_all(&mut *tx).await?;
            if rows.is_empty() {
                break;
            }
            for (title, body, current_hash, row) in rows {
                let output = row["output"].clone();
                let valid =
                    serde_json::from_value::<crate::semantic::Interpretation>(output.clone())
                        .is_ok_and(|v| v.validate(&title, &body).is_ok());
                let config: Result<crate::semantic::Config, _> =
                    serde_json::from_value(row["config"].clone());
                let config_valid = config.is_ok_and(|v| {
                    v.validate().is_ok()
                        && v.fingerprint()
                            .is_ok_and(|hash| row["config_sha256"] == hash)
                });
                if !valid
                    || !config_valid
                    || row["input_sha256"] != current_hash
                    || row["output_sha256"] != sha256(&serde_json::to_vec(&output)?)
                {
                    invalid += 1;
                }
                cursor = row["id"].as_str().unwrap().into();
            }
        }
        checks["semantic_run_integrity_errors"] = json!(invalid);
        let mut cursor = String::new();
        let mut invalid = 0_i64;
        loop {
            let rows:Vec<(String,Value,String)>=sqlx::query_as("SELECT id,payload,payload_sha256 FROM semantic_objects WHERE id>$1 ORDER BY id LIMIT 128").bind(&cursor).fetch_all(&mut *tx).await?;
            if rows.is_empty() {
                break;
            }
            for (id, payload, expected) in rows {
                if sha256(&serde_json::to_vec(&payload)?) != expected {
                    invalid += 1;
                }
                cursor = id;
            }
        }
        checks["semantic_object_hash_errors"] = json!(invalid);
        let semantic: Value = sqlx::query_scalar(include_str!("../queries/semantic_integrity.sql"))
            .fetch_one(&mut *tx)
            .await?;
        checks
            .as_object_mut()
            .unwrap()
            .extend(semantic.as_object().unwrap().clone());
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('discovery_requests') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        let research: Value = sqlx::query_scalar(include_str!("../queries/research_integrity.sql"))
            .fetch_one(&mut *tx)
            .await?;
        checks
            .as_object_mut()
            .unwrap()
            .extend(research.as_object().unwrap().clone());
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('evaluation_datasets_v2') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        let evaluation = crate::evaluation::replay_store::integrity(&mut tx).await?;
        checks
            .as_object_mut()
            .unwrap()
            .extend(evaluation.as_object().unwrap().clone());
    }
    let versions: Vec<(i64, bool, Vec<u8>)> =
        sqlx::query_as("SELECT version,success,checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *tx)
            .await?;
    let expected = sqlx::migrate!("./migrations");
    let max = versions.iter().map(|v| v.0).max().unwrap_or(0);
    let mut migration_errors = 0_i64;
    for (version, success, checksum) in &versions {
        if !success
            || !expected
                .iter()
                .any(|m| m.version == *version && m.checksum.as_ref() == checksum.as_slice())
        {
            migration_errors += 1;
        }
    }
    for migration in expected.iter().filter(|m| m.version <= max) {
        if !versions.iter().any(|v| v.0 == migration.version) {
            migration_errors += 1;
        }
    }
    checks["migration_errors"] = json!(migration_errors);
    let current = expected
        .iter()
        .all(|m| versions.iter().any(|v| v.0 == m.version && v.1));
    let healthy = checks
        .as_object()
        .unwrap()
        .values()
        .all(|v| v.as_i64() == Some(0));
    tx.commit().await?;
    Ok(
        json!({"checked_at":Utc::now(),"integrity_ok":healthy,"schema_current":current,"ok":healthy && current,"checks":checks,"repair_plan":if healthy {vec![]}else{vec!["Preserve a verified backup and affected identifiers before changes.","Compare bytes/hashes, source revisions and evidence against an independently restored snapshot.","Prepare an explicit append-only correction or reviewed repair transaction; do not overwrite or delete evidence automatically."]},"notes":["Unknown publication/event dates are allowed; only required observation/ingestion timestamps are checked.","Incomplete/unobserved HTTP responses are preserved observations, not automatically corrupt records."]}),
    )
}

pub async fn retention_dry_run(pool: &PgPool) -> Result<Value> {
    let mut result: Value = sqlx::query_scalar(include_str!("../queries/retention.sql"))
        .fetch_one(pool)
        .await?;
    let graph_exists: bool = sqlx::query_scalar("SELECT to_regclass('graph_outbox') IS NOT NULL")
        .fetch_one(pool)
        .await?;
    if graph_exists {
        result["graph_and_annotations"] =
            sqlx::query_scalar(include_str!("../queries/graph_retention.sql"))
                .fetch_one(pool)
                .await?;
        if let Some(notes) = result["notes"].as_array_mut() {
            notes.retain(|v| {
                v.as_str()
                    != Some("Graph policy is represented; no graph records exist before Phase 2.")
            });
        }
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('semantic_runs') IS NOT NULL")
        .fetch_one(pool)
        .await?
    {
        result["semantic_derivatives"] =
            sqlx::query_scalar(include_str!("../queries/semantic_retention.sql"))
                .fetch_one(pool)
                .await?;
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('discovery_requests') IS NOT NULL")
        .fetch_one(pool)
        .await?
    {
        result["research_derivatives"] =
            sqlx::query_scalar(include_str!("../queries/research_retention.sql"))
                .fetch_one(pool)
                .await?;
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('evaluation_datasets_v2') IS NOT NULL")
        .fetch_one(pool)
        .await?
    {
        result["evaluation_v2"] =
            sqlx::query_scalar(include_str!("../queries/evaluation_v2_retention.sql"))
                .fetch_one(pool)
                .await?;
    }
    Ok(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionConfig {
    #[serde(default)]
    pub rules: Vec<RetentionRule>,
    #[serde(default)]
    pub sources: Vec<SourceControl>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionRule {
    pub class: String,
    pub resource: String,
    pub keep_days: Option<i32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceControl {
    pub source_id: String,
    pub retention_class: String,
    pub redistribution: String,
    pub review_note: String,
}

pub async fn apply_policy(pool: &PgPool, config: &RetentionConfig) -> Result<()> {
    let mut tx = pool.begin().await?;
    for rule in &config.rules {
        ensure!(
            rule.keep_days.is_none_or(|d| (0..=36500).contains(&d)),
            "invalid retention duration"
        );
        let result =
            sqlx::query("UPDATE retention_rules SET keep_days=$3 WHERE class=$1 AND resource=$2")
                .bind(&rule.class)
                .bind(&rule.resource)
                .bind(rule.keep_days)
                .execute(&mut *tx)
                .await?;
        ensure!(
            result.rows_affected() == 1,
            "unknown retention class/resource"
        );
    }
    for source in &config.sources {
        ensure!(
            !source.review_note.trim().is_empty() && source.review_note.len() <= 2000,
            "rights review note required"
        );
        let result=sqlx::query("UPDATE source_controls SET retention_class=$2,redistribution=$3,review_note=$4,updated_at=clock_timestamp() WHERE source_id=$1")
            .bind(&source.source_id).bind(&source.retention_class).bind(&source.redistribution).bind(&source.review_note).execute(&mut *tx).await?;
        ensure!(result.rows_affected() == 1, "source is not registered");
    }
    sqlx::query("INSERT INTO audit_events(id,actor,action,details) VALUES($1,current_user,'retention_policy_applied',$2)")
        .bind(Uuid::new_v4()).bind(json!({"rules":config.rules.len(),"sources":config.sources.len()})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn preserve(
    pool: &PgPool,
    source: Option<&str>,
    reason: &str,
    expires: Option<DateTime<Utc>>,
) -> Result<Uuid> {
    ensure!(
        !reason.trim().is_empty() && reason.len() <= 2000,
        "preservation reason required"
    );
    let id = Uuid::new_v4();
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO preservation_holds(id,source_id,reason,expires_at) VALUES($1,$2,$3,$4)",
    )
    .bind(id)
    .bind(source)
    .bind(reason)
    .bind(expires)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO audit_events(id,actor,action,details) VALUES($1,current_user,'preservation_hold_created',$2)")
        .bind(Uuid::new_v4()).bind(json!({"hold_id":id,"source_id":source})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(id)
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TableFingerprint {
    pub records: i64,
    pub sha256: String,
}

// Fixed identifiers only: never accept a table name from a request or configuration.
pub const EVIDENCE_TABLES: &[&str] = &[
    "sources",
    "source_revisions",
    "ingestion_runs",
    "fetches",
    "documents",
    "document_evidence",
    "source_state",
    "origin_budgets",
];

pub async fn fingerprints(
    connection: &mut sqlx::PgConnection,
) -> Result<BTreeMap<String, TableFingerprint>> {
    use sha2::{Digest, Sha256};
    sqlx::query("SELECT set_config('TimeZone','UTC',true),set_config('bytea_output','hex',true)")
        .execute(&mut *connection)
        .await?;
    let mut result = BTreeMap::new();
    for table in EVIDENCE_TABLES
        .iter()
        .chain(
            [
                "source_controls",
                "retention_rules",
                "preservation_holds",
                "audit_events",
                "_sqlx_migrations",
                "knowledge_entities",
                "knowledge_mentions",
                "knowledge_claims",
                "knowledge_claim_mentions",
                "knowledge_support",
                "knowledge_reviews",
                "knowledge_events",
                "graph_outbox",
                "graph_identity",
                "projection_targets",
                "projection_receipts",
                "projection_objects",
                "semantic_publications",
                "semantic_entity_origins",
                "semantic_runs",
                "semantic_objects",
                "semantic_reviews",
                "semantic_resolutions",
                "semantic_identity_reviews",
                "semantic_lineage_reviews",
                "semantic_correlations",
                "semantic_correlation_reviews",
                "semantic_verifications",
                "evaluation_corpora",
                "evaluation_samples",
                "evaluation_predictions",
                "evaluation_reviewers",
                "evaluation_annotations",
                "evaluation_adjudications",
                "discovery_scopes",
                "discovery_jobs",
                "discovery_requests",
                "discovery_candidates",
                "discovery_observations",
                "discovery_reviews",
                "discovery_exports",
                "discovery_characterizations",
            ]
            .iter(),
        )
        .chain(crate::evaluation::replay_store::TABLES.iter())
    {
        let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(table)
            .fetch_one(&mut *connection)
            .await?;
        if !exists {
            continue;
        }
        let query = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            "SELECT encode(sha256(convert_to(to_jsonb(t)::text,'UTF8')),'hex') AS row_hash FROM ",
        );
        let mut query = query;
        query.push(*table).push(" t ORDER BY row_hash");
        // Row hashes are small; application memory is bounded by the number of records, not raw bodies.
        let rows: Vec<String> = query
            .build_query_scalar()
            .fetch_all(&mut *connection)
            .await?;
        let mut digest = Sha256::new();
        for row in &rows {
            digest.update(row.as_bytes());
            digest.update(b"\n");
        }
        result.insert(
            table.to_string(),
            TableFingerprint {
                records: rows.len() as i64,
                sha256: format!("{:x}", digest.finalize()),
            },
        );
    }
    Ok(result)
}
