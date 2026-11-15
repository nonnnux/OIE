//! PostgreSQL v2 authority. Every publication checks a live, locked fencing token.
//! No new HTTP material route, source activation, extraction publication or graph mutation.
use super::{dataset::*, replay::*};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use std::time::Instant;
use uuid::Uuid;
pub const TABLES: &[&str] = &[
    "evaluation_datasets_v2",
    "evaluation_dataset_items_v2",
    "evaluation_attributions_v2",
    "evaluation_replays_v2",
    "evaluation_replay_attempts_v2",
    "evaluation_replay_events_v2",
    "evaluation_replay_results_v2",
];
async fn begin(pool: &PgPool) -> Result<Transaction<'_, Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "SELECT set_config('statement_timeout','15000',true),set_config('TimeZone','UTC',true)",
    )
    .execute(&mut *tx)
    .await?;
    Ok(tx)
}

/// Includes all known evidence attributions of every scoped document, not just the
/// sources used to select it. REPEATABLE READ prevents joins from mixing snapshots.
pub async fn capture_and_seal(
    pool: &PgPool,
    mut policy: SealPolicy,
    origin: DatasetOrigin,
) -> Result<DatasetManifestV2> {
    ensure!(
        (1..=10000).contains(&policy.population_limit),
        "invalid explicit population cap"
    );
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "SELECT set_config('statement_timeout','15000',true),set_config('TimeZone','UTC',true)",
    )
    .execute(&mut *tx)
    .await?;
    let sources = policy.source_partitions.keys().cloned().collect::<Vec<_>>();
    let count:(i64,i64)=sqlx::query_as("SELECT COUNT(*),COALESCE(SUM(octet_length(d.title)+octet_length(d.body)),0)::bigint FROM documents d WHERE EXISTS(SELECT 1 FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.document_id=d.id AND r.source_id=ANY($1))").bind(&sources).fetch_one(&mut *tx).await?;
    ensure!(
        count.0 <= policy.population_limit as i64 && count.1 <= 64 * 1024 * 1024,
        "population cap exceeded; refusing truncation"
    );
    let (snapshot, at): (String, DateTime<Utc>) =
        sqlx::query_as("SELECT pg_current_snapshot()::text,clock_timestamp()")
            .fetch_one(&mut *tx)
            .await?;
    let docs:Vec<(Uuid,String,String,i16,String)>=sqlx::query_as("SELECT d.id,d.title,d.body,d.normalization_version,d.content_sha256 FROM documents d WHERE EXISTS(SELECT 1 FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.document_id=d.id AND r.source_id=ANY($1)) ORDER BY d.id LIMIT $2").bind(&sources).bind(policy.population_limit as i64+1).fetch_all(&mut *tx).await?;
    ensure!(docs.len() as i64 == count.0, "incomplete population read");
    let mut documents = vec![];
    for (id, title, body, normalization_version, content_sha256) in docs {
        let rows:Vec<(Uuid,String,Uuid,String,Value)>=sqlx::query_as("SELECT e.id,r.source_id,r.source_revision_id,f.body_sha256,r.source_snapshot FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.document_id=$1 ORDER BY r.source_id,e.id LIMIT 1025").bind(id).fetch_all(&mut *tx).await?;
        ensure!(
            rows.len() <= 1024,
            "attribution cap exceeded; refusing truncation"
        );
        let mut attributions = vec![];
        for (evidence_id, source_id, source_revision_id, raw_response_sha256, snapshot) in rows {
            ensure!(
                snapshot["policy"]["public_access"] == true
                    && snapshot["policy"]["reviewed_at"].as_str().is_some()
                    && snapshot["policy"]["access_review"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty())
                    && snapshot["policy"]["license"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty()),
                "source access/rights review absent"
            );
            let reference = format!(
                "source-revision:{source_revision_id};reviewed_at:{};policy-sha256:{}",
                snapshot["policy"]["reviewed_at"]
                    .as_str()
                    .unwrap_or_default(),
                digest(&snapshot["policy"])?
            );
            attributions.push(Attribution {
                evidence_id,
                source_id,
                source_revision_id,
                raw_response_sha256,
                access_review_reference: reference,
                domain: snapshot["category"].as_str().map(str::to_owned),
            });
        }
        documents.push(PopulationDocument {
            document_id: id,
            title,
            body,
            normalization_version: normalization_version as u32,
            content_sha256,
            attributions,
        });
    }
    let prior:Vec<(String,Uuid,String,String,String)>=sqlx::query_as("SELECT DISTINCT s.id,s.document_id,s.body_sha256,s.partition,r.source_id FROM evaluation_samples s JOIN document_evidence e ON e.document_id=s.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id ORDER BY s.id,r.source_id LIMIT 100001").fetch_all(&mut *tx).await?;
    ensure!(
        prior.len() <= 100000,
        "historical evaluation inventory cap exceeded"
    );
    for (reference, document_id, body_sha256, partition, source_id) in prior {
        policy.prior_uses.push(PriorUse {
            reference,
            document_id: Some(document_id),
            body_sha256: Some(body_sha256),
            source_family: policy
                .source_families
                .get(&source_id)
                .map(|f| f.family.clone()),
            partition: if partition == "heldout" {
                Partition::Heldout
            } else {
                Partition::Development
            },
        });
    }
    policy.prior_uses.extend(historical_fixture_uses()?);
    let manifest = seal(
        Population {
            snapshot_reference: format!("postgres:{snapshot};sources:{}", digest(&sources)?),
            captured_at: at,
            origin,
            declared_document_count: count.0 as u64,
            complete: true,
            documents,
        },
        policy,
    )?;
    persist_in(&mut tx, &manifest).await?;
    tx.commit().await?;
    Ok(manifest)
}
/// Existing frozen local evaluation bodies are inventory entries, never fresh gold.
pub fn historical_fixture_uses() -> Result<Vec<PriorUse>> {
    let mut uses = vec![];
    for (name, partition, data) in [
        (
            "development",
            Partition::Development,
            include_str!("../../tests/fixtures/semantic/development.jsonl"),
        ),
        (
            "heldout",
            Partition::Heldout,
            include_str!("../../tests/fixtures/semantic/heldout.jsonl"),
        ),
        (
            "public",
            Partition::Heldout,
            include_str!("../../tests/fixtures/semantic/public.jsonl"),
        ),
    ] {
        let hash = crate::normalize::sha256(data.as_bytes());
        for line in data.lines().filter(|l| !l.trim().is_empty()) {
            let v: Value = serde_json::from_str(line)?;
            let body = v["text"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("invalid historical fixture inventory"))?;
            uses.push(PriorUse {
                reference: format!("phase25-{name}:{hash}"),
                partition,
                document_id: None,
                body_sha256: Some(body_hash(body)),
                source_family: None,
            });
        }
    }
    Ok(uses)
}
async fn persist_in(
    tx: &mut Transaction<'_, Postgres>,
    manifest: &DatasetManifestV2,
) -> Result<()> {
    manifest.verify()?;
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(current_schema()||':dataset-v2:'||$1,0))",
    )
    .bind(manifest.dataset_id())
    .execute(&mut **tx)
    .await?;
    let existing: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT canonical_manifest FROM evaluation_datasets_v2 WHERE manifest_hash=$1",
    )
    .bind(manifest.manifest_hash())
    .fetch_optional(&mut **tx)
    .await?;
    let canonical = serde_json::to_vec(manifest)?;
    if let Some(existing) = existing {
        ensure!(existing == canonical, "dataset manifest conflict");
        return Ok(());
    }
    sqlx::query("INSERT INTO evaluation_datasets_v2(manifest_hash,dataset_id,revision,schema_version,manifest,canonical_manifest) VALUES($1,$2,$3,2,$4,$5)").bind(manifest.manifest_hash()).bind(manifest.dataset_id()).bind(manifest.revision()).bind(json!(manifest)).bind(canonical).execute(&mut **tx).await?;
    for i in manifest.items() {
        let known: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM document_evidence WHERE document_id=$1")
                .bind(i.document.document_id)
                .fetch_one(&mut **tx)
                .await?;
        ensure!(
            known == i.document.attributions.len() as i64,
            "known attributions omitted or snapshot changed"
        );
        sqlx::query("INSERT INTO evaluation_dataset_items_v2(manifest_hash,document_id,evidence_id,partition,selected,item) VALUES($1,$2,$3,$4,$5,$6)").bind(manifest.manifest_hash()).bind(i.document.document_id).bind(i.primary_evidence_id).bind(serde_json::to_value(i.partition)?.as_str().unwrap_or_default()).bind(i.selected()).bind(json!(i)).execute(&mut **tx).await?;
        for a in &i.document.attributions {
            sqlx::query("INSERT INTO evaluation_attributions_v2(manifest_hash,document_id,evidence_id,source_id,source_revision_id,attribution) VALUES($1,$2,$3,$4,$5,$6)").bind(manifest.manifest_hash()).bind(i.document.document_id).bind(a.evidence_id).bind(&a.source_id).bind(a.source_revision_id).bind(json!(a)).execute(&mut **tx).await?;
        }
    }
    Ok(())
}
pub async fn persist_dataset(pool: &PgPool, manifest: &DatasetManifestV2) -> Result<()> {
    let mut tx = begin(pool).await?;
    persist_in(&mut tx, manifest).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn load_dataset(pool: &PgPool, hash: &str) -> Result<DatasetManifestV2> {
    let v: Value =
        sqlx::query_scalar("SELECT manifest FROM evaluation_datasets_v2 WHERE manifest_hash=$1")
            .bind(hash)
            .fetch_one(pool)
            .await?;
    let m: DatasetManifestV2 = serde_json::from_value(v)?;
    m.verify()?;
    Ok(m)
}
pub async fn register_replay(
    pool: &PgPool,
    manifest: &DatasetManifestV2,
    definition: &ReplayDefinition,
) -> Result<()> {
    definition.validate(manifest)?;
    let mut tx = begin(pool).await?;
    // An execution cannot be associated with a merely in-memory/uncommitted seal.
    let stored: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT canonical_manifest FROM evaluation_datasets_v2 WHERE manifest_hash=$1",
    )
    .bind(manifest.manifest_hash())
    .fetch_optional(&mut *tx)
    .await?;
    ensure!(
        stored == Some(serde_json::to_vec(manifest)?),
        "sealed dataset must be committed first"
    );
    let canonical = serde_json::to_vec(definition)?;
    sqlx::query("INSERT INTO evaluation_replays_v2(id,manifest_hash,definition,canonical_definition,definition_sha256) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(definition.id()).bind(manifest.manifest_hash()).bind(json!(definition)).bind(&canonical).bind(crate::normalize::sha256(&canonical)).execute(&mut *tx).await?;
    let old: Vec<u8> =
        sqlx::query_scalar("SELECT canonical_definition FROM evaluation_replays_v2 WHERE id=$1")
            .bind(definition.id())
            .fetch_one(&mut *tx)
            .await?;
    ensure!(old == canonical, "logical replay definition conflict");
    tx.commit().await?;
    Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Lease {
    pub owner_identity: String,
    pub replay_id: String,
    pub attempt_id: Uuid,
    pub fence: i64,
}
async fn event(
    tx: &mut Transaction<'_, Postgres>,
    lease: &Lease,
    kind: &str,
    payload: Option<Value>,
) -> Result<()> {
    sqlx::query("INSERT INTO evaluation_replay_events_v2(id,replay_id,attempt_id,fence,kind,payload) VALUES($1,$2,$3,$4,$5,$6)").bind(Uuid::new_v4()).bind(&lease.replay_id).bind(lease.attempt_id).bind(lease.fence).bind(kind).bind(payload).execute(&mut **tx).await?;
    Ok(())
}
async fn lock(tx: &mut Transaction<'_, Postgres>, id: &str) -> Result<(String, Option<Uuid>, i64)> {
    Ok(sqlx::query_as(
        "SELECT state,current_attempt,fence FROM evaluation_replays_v2 WHERE id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?)
}
async fn live(tx: &mut Transaction<'_, Postgres>, lease: &Lease) -> Result<()> {
    let (state, attempt, fence) = lock(tx, &lease.replay_id).await?;
    let valid:bool=sqlx::query_scalar("SELECT COALESCE(lease_until>clock_timestamp(),false) FROM evaluation_replays_v2 WHERE id=$1").bind(&lease.replay_id).fetch_one(&mut **tx).await?;
    let owner_ok:bool=sqlx::query_scalar("SELECT owner_identity=$2 AND owner_identity=oie_graph_owner() FROM evaluation_replay_attempts_v2 WHERE id=$1").bind(lease.attempt_id).bind(&lease.owner_identity).fetch_one(&mut **tx).await?;
    ensure!(owner_ok, "replay lease belongs to another database/schema");
    ensure!(
        state == "running" && attempt == Some(lease.attempt_id) && fence == lease.fence && valid,
        "expired or stale replay worker"
    );
    Ok(())
}
fn lease_seconds(seconds: i64) -> Result<()> {
    ensure!(
        (30..=3600).contains(&seconds),
        "lease must be 30..3600 seconds"
    );
    Ok(())
}
pub async fn claim(pool: &PgPool, id: &str, seconds: i64) -> Result<Option<Lease>> {
    lease_seconds(seconds)?;
    let mut tx = begin(pool).await?;
    let (state, attempt, fence) = lock(&mut tx, id).await?;
    if state == "completed" {
        tx.commit().await?;
        return Ok(None);
    }
    if state == "running" {
        let active: bool = sqlx::query_scalar(
            "SELECT lease_until>clock_timestamp() AND EXISTS(SELECT 1 FROM evaluation_replay_attempts_v2 a WHERE a.id=current_attempt AND a.owner_identity=oie_graph_owner()) FROM evaluation_replays_v2 WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        ensure!(!active, "replay lease already held");
        let previous = Lease {
            owner_identity: String::new(),
            replay_id: id.into(),
            attempt_id: attempt.ok_or_else(|| anyhow::anyhow!("missing prior attempt"))?,
            fence,
        };
        event(&mut tx, &previous, "expired", None).await?;
    }
    let owner_identity: String = sqlx::query_scalar("SELECT oie_graph_owner()")
        .fetch_one(&mut *tx)
        .await?;
    let lease = Lease {
        owner_identity,
        replay_id: id.into(),
        attempt_id: Uuid::new_v4(),
        fence: fence
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("fence overflow"))?,
    };
    sqlx::query("INSERT INTO evaluation_replay_attempts_v2(id,replay_id,fence,initial_lease_until) VALUES($1,$2,$3,clock_timestamp()+make_interval(secs=>$4::double precision))").bind(lease.attempt_id).bind(id).bind(lease.fence).bind(seconds as f64).execute(&mut *tx).await?;
    sqlx::query("UPDATE evaluation_replays_v2 SET state='running',current_attempt=$2,fence=$3,lease_until=(SELECT initial_lease_until FROM evaluation_replay_attempts_v2 WHERE id=$2) WHERE id=$1").bind(id).bind(lease.attempt_id).bind(lease.fence).execute(&mut *tx).await?;
    event(&mut tx, &lease, "started", None).await?;
    tx.commit().await?;
    Ok(Some(lease))
}
pub async fn renew(pool: &PgPool, lease: &Lease, seconds: i64) -> Result<()> {
    lease_seconds(seconds)?;
    let mut tx = begin(pool).await?;
    live(&mut tx, lease).await?;
    let n=sqlx::query("UPDATE evaluation_replays_v2 SET lease_until=clock_timestamp()+make_interval(secs=>$2::double precision) WHERE id=$1 AND lease_until>clock_timestamp()").bind(&lease.replay_id).bind(seconds as f64).execute(&mut *tx).await?.rows_affected();
    ensure!(n == 1, "lease expired before renewal");
    event(&mut tx, lease, "renewed", None).await?;
    tx.commit().await?;
    Ok(())
}
async fn definition(pool: &PgPool, id: &str) -> Result<(DatasetManifestV2, ReplayDefinition)> {
    let (hash, v): (String, Value) =
        sqlx::query_as("SELECT manifest_hash,definition FROM evaluation_replays_v2 WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?;
    Ok((load_dataset(pool, &hash).await?, serde_json::from_value(v)?))
}
pub async fn committed_results(pool: &PgPool, id: &str) -> Result<Vec<ReplayResult>> {
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM evaluation_replay_results_v2 WHERE replay_id=$1 ORDER BY document_id",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|v| Ok(serde_json::from_value(v)?))
        .collect()
}
pub async fn pending(pool: &PgPool, id: &str) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar("SELECT i.document_id FROM evaluation_dataset_items_v2 i JOIN evaluation_replays_v2 r ON r.manifest_hash=i.manifest_hash LEFT JOIN evaluation_replay_results_v2 p ON p.replay_id=r.id AND p.document_id=i.document_id WHERE r.id=$1 AND i.selected AND p.document_id IS NULL ORDER BY i.document_id").bind(id).fetch_all(pool).await?)
}
pub async fn publish(
    pool: &PgPool,
    lease: &Lease,
    result: &ReplayResult,
    elapsed_ns: u64,
) -> Result<CommitDecision> {
    ensure!(
        result.replay_id == lease.replay_id,
        "replay lease/result mismatch"
    );
    let duration = i64::try_from(elapsed_ns)?;
    let (manifest, def) = definition(pool, &lease.replay_id).await?;
    def.validate(&manifest)?;
    result.validate(&manifest, &def)?;
    let mut tx = begin(pool).await?;
    live(&mut tx, lease).await?;
    let existing: Option<Value> = sqlx::query_scalar(
        "SELECT payload FROM evaluation_replay_results_v2 WHERE replay_id=$1 AND document_id=$2",
    )
    .bind(&lease.replay_id)
    .bind(result.document_id)
    .fetch_optional(&mut *tx)
    .await?;
    let existing = existing
        .map(serde_json::from_value::<ReplayResult>)
        .transpose()?;
    let decision = check_commit(existing.as_ref(), result);
    if decision.is_err() {
        event(
            &mut tx,
            lease,
            "conflict",
            Some(json!({"result":result,"elapsed_ns":elapsed_ns})),
        )
        .await?;
        tx.commit().await?;
        anyhow::bail!("replay output conflict; original preserved and conflict committed");
    }
    let decision = decision?;
    if result.retryable() {
        event(
            &mut tx,
            lease,
            "retryable_error",
            Some(json!({"result":result,"elapsed_ns":elapsed_ns})),
        )
        .await?;
        tx.commit().await?;
        return Ok(decision);
    }
    if decision == CommitDecision::Insert {
        sqlx::query("INSERT INTO evaluation_replay_results_v2(replay_id,document_id,attempt_id,fence,output_sha256,payload,canonical_payload,elapsed_ns) VALUES($1,$2,$3,$4,$5,$6,$7,$8)").bind(&lease.replay_id).bind(result.document_id).bind(lease.attempt_id).bind(lease.fence).bind(&result.output_sha256).bind(json!(result)).bind(serde_json::to_vec(result)?).bind(duration).execute(&mut *tx).await?;
    }
    event(
        &mut tx,
        lease,
        if decision == CommitDecision::Insert {
            "published"
        } else {
            "identical"
        },
        Some(json!({"document_id":result.document_id,"output_sha256":result.output_sha256})),
    )
    .await?;
    tx.commit().await?;
    Ok(decision)
}
pub async fn finish(pool: &PgPool, lease: &Lease) -> Result<()> {
    let mut tx = begin(pool).await?;
    live(&mut tx, lease).await?;
    let missing:i64=sqlx::query_scalar("SELECT COUNT(*) FROM evaluation_dataset_items_v2 i JOIN evaluation_replays_v2 r ON r.manifest_hash=i.manifest_hash WHERE r.id=$1 AND i.selected AND NOT EXISTS(SELECT 1 FROM evaluation_replay_results_v2 p WHERE p.replay_id=r.id AND p.document_id=i.document_id)").bind(&lease.replay_id).fetch_one(&mut *tx).await?;
    ensure!(missing == 0, "uncommitted replay items remain");
    let n=sqlx::query("UPDATE evaluation_replays_v2 SET state='completed',completed_at=clock_timestamp(),current_attempt=NULL,lease_until=NULL WHERE id=$1 AND lease_until>clock_timestamp()").bind(&lease.replay_id).execute(&mut *tx).await?.rows_affected();
    ensure!(n == 1, "lease expired before completion");
    event(&mut tx, lease, "completed", None).await?;
    tx.commit().await?;
    Ok(())
}
/// Recovery derives pending work exclusively from committed result rows.
/// A lost/unknown commit returns Err; it is never reported as a successful item.
pub async fn run(
    pool: &PgPool,
    manifest: &DatasetManifestV2,
    def: &ReplayDefinition,
) -> Result<ReplaySummary> {
    register_replay(pool, manifest, def).await?;
    if let Some(lease) = claim(pool, def.id(), 300).await? {
        for id in pending(pool, def.id()).await? {
            renew(pool, &lease, 300).await?;
            let start = Instant::now();
            let result = execute_item(manifest, def, id)?;
            let elapsed = u64::try_from(start.elapsed().as_nanos())?;
            publish(pool, &lease, &result, elapsed).await?;
        }
        finish(pool, &lease).await?;
    }
    let results = committed_results(pool, def.id()).await?;
    let rows:Vec<(Uuid,i64)>=sqlx::query_as("SELECT document_id,elapsed_ns FROM evaluation_replay_results_v2 WHERE replay_id=$1 ORDER BY document_id").bind(def.id()).fetch_all(pool).await?;
    let timings = rows
        .into_iter()
        .map(|(document_id, n)| Timing {
            document_id,
            elapsed_ns: n as u64,
            peak_rss_bytes: None,
        })
        .collect::<Vec<_>>();
    let mut report = summarize(manifest, def, &results, &timings)?;
    let conflicts: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM evaluation_replay_events_v2 WHERE replay_id=$1 AND kind='conflict'",
    )
    .bind(def.id())
    .fetch_one(pool)
    .await?;
    report.output_conflicts = Some(conflicts as u64);
    // Actual persisted execution is distinct from a claim about the test environment.
    report.integration_status = "COMMITTED".into();
    Ok(report)
}

/// Read-only diagnostics inside the caller's consistent backup/integrity snapshot.
pub async fn integrity(connection: &mut sqlx::PgConnection) -> Result<Value> {
    let mut invalid: i64 =
        sqlx::query_scalar(include_str!("../../queries/evaluation_v2_integrity.sql"))
            .fetch_one(&mut *connection)
            .await?;
    let mut cursor = String::new();
    loop {
        let rows:Vec<(String,Value,Vec<u8>)>=sqlx::query_as("SELECT manifest_hash,manifest,canonical_manifest FROM evaluation_datasets_v2 WHERE manifest_hash>$1 ORDER BY manifest_hash LIMIT 1").bind(&cursor).fetch_all(&mut *connection).await?;
        if rows.is_empty() {
            break;
        }
        for (hash, value, canonical) in rows {
            let valid = serde_json::from_value::<DatasetManifestV2>(value).is_ok_and(|m| {
                m.verify().is_ok()
                    && m.manifest_hash() == hash
                    && serde_json::to_vec(&m).is_ok_and(|v| v == canonical)
            });
            if !valid {
                invalid += 1;
            }
            cursor = hash;
        }
    }
    let mut cursor = String::new();
    loop {
        let rows:Vec<(String,Value,Value)>=sqlx::query_as("SELECT r.id,r.definition,m.manifest FROM evaluation_replays_v2 r JOIN evaluation_datasets_v2 m ON m.manifest_hash=r.manifest_hash WHERE r.id>$1 ORDER BY r.id LIMIT 1").bind(&cursor).fetch_all(&mut *connection).await?;
        if rows.is_empty() {
            break;
        }
        for (id, definition, manifest) in rows {
            let decoded: Result<(DatasetManifestV2, ReplayDefinition)> = (|| {
                Ok((
                    serde_json::from_value(manifest)?,
                    serde_json::from_value(definition)?,
                ))
            })();
            if let Ok((m, d)) = decoded {
                if d.id() != id || d.validate_recorded(&m).is_err() {
                    invalid += 1;
                }
                let mut item_cursor = Uuid::nil();
                loop {
                    let outputs:Vec<(Uuid,Value,Vec<u8>)>=sqlx::query_as("SELECT document_id,payload,canonical_payload FROM evaluation_replay_results_v2 WHERE replay_id=$1 AND document_id>$2 ORDER BY document_id LIMIT 64").bind(&id).bind(item_cursor).fetch_all(&mut *connection).await?;
                    if outputs.is_empty() {
                        break;
                    }
                    for (doc, value, canonical) in outputs {
                        if !serde_json::from_value::<ReplayResult>(value).is_ok_and(|r| {
                            r.document_id == doc
                                && !r.retryable()
                                && r.validate_recorded(&m, &d).is_ok()
                                && serde_json::to_vec(&r).is_ok_and(|v| v == canonical)
                        }) {
                            invalid += 1;
                        }
                        item_cursor = doc;
                    }
                }
                // Conflicts and retryable failures are historical payloads too.
                let mut event_cursor = Uuid::nil();
                loop {
                    let events:Vec<(Uuid,Value)>=sqlx::query_as("SELECT id,payload->'result' FROM evaluation_replay_events_v2 WHERE replay_id=$1 AND id>$2 AND kind IN ('conflict','retryable_error') ORDER BY id LIMIT 64").bind(&id).bind(event_cursor).fetch_all(&mut *connection).await?;
                    if events.is_empty() {
                        break;
                    }
                    for (event, value) in events {
                        if !serde_json::from_value::<ReplayResult>(value)
                            .is_ok_and(|r| r.validate_recorded(&m, &d).is_ok())
                        {
                            invalid += 1;
                        }
                        event_cursor = event;
                    }
                }
            } else {
                invalid += 1;
            }
            cursor = id;
        }
    }
    Ok(json!({"evaluation_v2_integrity_errors":invalid}))
}
