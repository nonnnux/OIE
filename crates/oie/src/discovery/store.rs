use super::{Scope, canonical, parse::Inspection};
use crate::{
    knowledge::stable_id,
    model::{RawResponse, RequestSlot},
    normalize::sha256,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::time::Duration;
use url::Url;
use uuid::Uuid;

#[derive(Clone)]
pub struct Lease {
    pub id: Uuid,
    pub token: Uuid,
    pub scope_id: String,
    pub url: Url,
    pub depth: i32,
    pub policy: Scope,
    pub documented_json: bool,
}
pub async fn seed(pool: &PgPool, policy: &Scope) -> Result<String> {
    policy.validate()?;
    let owner: String = sqlx::query_scalar("SELECT current_database()||':'||current_schema()")
        .fetch_one(pool)
        .await?;
    let id = stable_id("discovery-scope", &(1, policy, &owner))?;
    let mut stored_policy = json!(policy);
    stored_policy["owner_identity"] = json!(owner);
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO discovery_scopes(id,policy,expires_at) VALUES($1,$2,$3) ON CONFLICT DO NOTHING").bind(&id).bind(stored_policy).bind(policy.expires_at).execute(&mut *tx).await?;
    for url in &policy.seeds {
        let url = canonical(url.as_str(), policy.fixture)?;
        let r=sqlx::query("INSERT INTO discovery_jobs(id,scope_id,canonical_url,depth,reason) VALUES($1,$2,$3,0,'explicit_reviewed_seed') ON CONFLICT(scope_id,canonical_url) DO NOTHING").bind(Uuid::new_v4()).bind(&id).bind(url.as_str()).execute(&mut *tx).await?;
        if r.rows_affected() > 0 {
            sqlx::query("UPDATE discovery_scopes SET job_count=job_count+1 WHERE id=$1")
                .bind(&id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(id)
}
pub async fn claim(pool: &PgPool) -> Result<Option<Lease>> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE discovery_jobs j SET state=CASE WHEN attempts<3 THEN 'queued' ELSE 'failed' END,lease_token=NULL,lease_until=NULL,error_code='lease_expired' WHERE state='leased' AND lease_until<=clock_timestamp() AND EXISTS(SELECT 1 FROM discovery_scopes s WHERE s.id=j.scope_id AND s.policy->>'owner_identity'=current_database()||':'||current_schema())").execute(&mut *tx).await?;
    let row:Option<(Uuid,String,String,i32,Value,String)>=sqlx::query_as("SELECT j.id,j.scope_id,j.canonical_url,j.depth,s.policy-'owner_identity',j.reason FROM discovery_jobs j JOIN discovery_scopes s ON s.id=j.scope_id WHERE j.state='queued' AND j.not_before<=clock_timestamp() AND j.attempts<3 AND s.state='active' AND s.policy->>'owner_identity'=current_database()||':'||current_schema() AND s.expires_at>clock_timestamp() AND s.request_count<(s.policy->>'max_requests')::integer ORDER BY j.priority DESC,j.not_before,j.id FOR UPDATE OF j SKIP LOCKED LIMIT 1").fetch_optional(&mut *tx).await?;
    let Some((id, scope, url, depth, policy, reason)) = row else {
        tx.commit().await?;
        return Ok(None);
    };
    let token = Uuid::new_v4();
    sqlx::query("UPDATE discovery_jobs SET state='leased',attempts=attempts+1,lease_token=$2,lease_until=clock_timestamp()+interval '600 seconds',error_code=NULL WHERE id=$1").bind(id).bind(token).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(Lease {
        id,
        token,
        scope_id: scope,
        url: Url::parse(&url)?,
        depth,
        policy: serde_json::from_value(policy)?,
        documented_json: reason == "documented_json_api" || reason == "catalog_json_distribution",
    }))
}
pub async fn renew(pool: &PgPool, job: &Lease) -> Result<bool> {
    Ok(sqlx::query("UPDATE discovery_jobs j SET lease_until=clock_timestamp()+interval '600 seconds' FROM discovery_scopes s WHERE j.id=$1 AND j.lease_token=$2 AND j.state='leased' AND j.lease_until>clock_timestamp() AND s.id=j.scope_id AND s.state='active' AND s.policy->>'owner_identity'=current_database()||':'||current_schema() AND s.expires_at>clock_timestamp()").bind(job.id).bind(job.token).execute(pool).await?.rows_affected()==1)
}
pub async fn reserve(
    pool: &PgPool,
    job: &Lease,
    url: &Url,
    purpose: &str,
    timeout_ms: u64,
    interval_ms: u64,
) -> Result<RequestSlot> {
    let mut tx = pool.begin().await?;
    let valid:Option<bool>=sqlx::query_scalar("SELECT true FROM discovery_jobs j JOIN discovery_scopes s ON s.id=j.scope_id WHERE j.id=$1 AND j.lease_token=$2 AND j.state='leased' AND j.lease_until>clock_timestamp() AND s.state='active' AND s.policy->>'owner_identity'=current_database()||':'||current_schema() AND s.expires_at>clock_timestamp() FOR UPDATE OF j").bind(job.id).bind(job.token).fetch_optional(&mut *tx).await?;
    ensure!(valid == Some(true), "discovery_lease_lost");
    ensure!(
        ["robots", "content"].contains(&purpose)
            && (job.policy.allows(url)
                || (purpose == "robots"
                    && url.origin() == job.url.origin()
                    && url.path() == "/robots.txt"
                    && url.query().is_none())),
        "request outside inspection scope"
    );
    let origin = url.origin().ascii_serialization();
    sqlx::query(
        "INSERT INTO origin_budgets(origin,min_interval_ms) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(&origin)
    .bind(interval_ms as i64)
    .execute(&mut *tx)
    .await?;
    let(blocked,wait):(bool,f64)=sqlx::query_as("SELECT blocked,GREATEST(0,EXTRACT(EPOCH FROM (GREATEST(next_allowed_at,cooldown_until,last_activity_at+GREATEST(min_interval_ms,$2)*interval '1 millisecond',COALESCE(reservation_until+GREATEST(min_interval_ms,$2)*interval '1 millisecond','-infinity'::timestamptz))-clock_timestamp())))::double precision FROM origin_budgets WHERE origin=$1 FOR UPDATE").bind(&origin).bind(interval_ms as i64).fetch_one(&mut *tx).await?;
    sqlx::query(
        "UPDATE origin_budgets SET min_interval_ms=GREATEST(min_interval_ms,$2) WHERE origin=$1",
    )
    .bind(&origin)
    .bind(interval_ms as i64)
    .execute(&mut *tx)
    .await?;
    if blocked {
        tx.commit().await?;
        return Ok(RequestSlot::Blocked);
    }
    if wait > 0. {
        tx.commit().await?;
        return Ok(RequestSlot::Wait(Duration::from_secs_f64(wait)));
    }
    let permitted=sqlx::query("UPDATE discovery_scopes SET request_count=request_count+1 WHERE id=$1 AND state='active' AND expires_at>clock_timestamp() AND request_count<(policy->>'max_requests')::integer").bind(&job.scope_id).execute(&mut *tx).await?;
    ensure!(
        permitted.rows_affected() == 1,
        "discovery_request_budget_exhausted"
    );
    let held:chrono::DateTime<chrono::Utc>=sqlx::query_scalar("UPDATE origin_budgets SET min_interval_ms=GREATEST(min_interval_ms,$2),last_activity_at=clock_timestamp(),next_allowed_at=clock_timestamp()+($3::bigint*interval '1 millisecond') WHERE origin=$1 RETURNING next_allowed_at").bind(&origin).bind(interval_ms as i64).bind(timeout_ms as i64+5000).fetch_one(&mut *tx).await?;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO discovery_requests(id,job_id,lease_token,requested_url,purpose,reserved_until,body_sha256) VALUES($1,$2,$3,$4,$5,$6,$7)").bind(id).bind(job.id).bind(job.token).bind(url.as_str()).bind(purpose).bind(held).bind(sha256(b"")).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(RequestSlot::Ready(id))
}
pub async fn complete(
    pool: &PgPool,
    job: &Lease,
    raw: &RawResponse,
    cooldown: Duration,
    block: bool,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let origin = Url::parse(&raw.url)?.origin().ascii_serialization();
    sqlx::query("SELECT origin FROM origin_budgets WHERE origin=$1 FOR UPDATE")
        .bind(&origin)
        .fetch_one(&mut *tx)
        .await?;
    let held:chrono::DateTime<chrono::Utc>=sqlx::query_scalar("SELECT reserved_until FROM discovery_requests WHERE id=$1 AND job_id=$2 AND lease_token=$3 AND requested_url=$4 AND error_code='response_unobserved' FOR UPDATE").bind(raw.id).bind(job.id).bind(job.token).bind(&raw.url).fetch_one(&mut *tx).await?;
    sqlx::query("UPDATE discovery_requests SET requested_at=$2,received_at=$3,status=$4,response_headers=$5,body=$6,body_sha256=$7,body_complete=$8,error_code=$9,remote_addr=$10 WHERE id=$1").bind(raw.id).bind(raw.requested_at).bind(raw.received_at).bind(raw.status.map(i32::from)).bind(json!(raw.headers)).bind(&raw.body).bind(&raw.body_sha256).bind(raw.body_complete).bind(raw.error_code.unwrap_or("ok")).bind(&raw.remote_addr).execute(&mut *tx).await?;
    let cooldown = i64::try_from(cooldown.as_millis())
        .ok()
        .filter(|n| *n <= 315360000000);
    sqlx::query("UPDATE origin_budgets SET cooldown_until=GREATEST(cooldown_until,clock_timestamp()+($2::bigint*interval '1 millisecond')),blocked=blocked OR $3,next_allowed_at=CASE WHEN active_fetch_id IS NULL AND next_allowed_at=$4 THEN clock_timestamp()+min_interval_ms*interval '1 millisecond' ELSE GREATEST(next_allowed_at,clock_timestamp()+min_interval_ms*interval '1 millisecond') END,last_activity_at=clock_timestamp() WHERE origin=$1").bind(origin).bind(cooldown.unwrap_or(0)).bind(block || cooldown.is_none()).bind(held).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn finish(
    pool: &PgPool,
    job: &Lease,
    raw: Option<&RawResponse>,
    inspection: Option<&Inspection>,
    error: Option<&str>,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    // Serialize exact preview-coverage accounting before taking a job row lock.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(current_schema()||':discovery-coverage',0))",
    )
    .execute(&mut *tx)
    .await?;
    let valid:Option<bool>=sqlx::query_scalar("SELECT true FROM discovery_jobs j JOIN discovery_scopes s ON s.id=j.scope_id WHERE j.id=$1 AND j.lease_token=$2 AND j.state='leased' AND j.lease_until>clock_timestamp() AND s.state='active' AND s.policy->>'owner_identity'=current_database()||':'||current_schema() AND s.expires_at>clock_timestamp() FOR UPDATE OF j").bind(job.id).bind(job.token).fetch_optional(&mut *tx).await?;
    ensure!(valid == Some(true), "discovery_lease_lost");
    sqlx::query("SELECT id FROM discovery_jobs WHERE id=$1 FOR UPDATE")
        .bind(job.id)
        .fetch_one(&mut *tx)
        .await?;
    if let (Some(raw), Some(inspection)) = (raw, inspection) {
        let mut metadata = inspection.metadata.clone();
        metadata["kind"] = json!(inspection.kind);
        metadata["valid_source"] = json!(inspection.valid_source);
        metadata["preview_hashes"] = json!(inspection.preview_hashes);
        metadata["preview_text"] = json!(inspection.preview_text);
        metadata["already_registered_source"] = json!(
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM sources WHERE config->>'url'=$1)"
            )
            .bind(job.url.as_str())
            .fetch_one(&mut *tx)
            .await?
        );
        if let Some(hashes) = &inspection.preview_hashes {
            let known: i64 = sqlx::query_scalar(
                "SELECT COUNT(DISTINCT content_sha256) FROM documents WHERE content_sha256=ANY($1)",
            )
            .bind(hashes)
            .fetch_one(&mut *tx)
            .await?;
            let unique = hashes
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            metadata["preview_unique_documents"] = json!(unique);
            metadata["known_normalized_documents"] = json!(known);
            metadata["estimated_unseen_preview_documents"] = json!(unique as i64 - known);
            let represented:i64=sqlx::query_scalar("SELECT COUNT(*) FROM(SELECT DISTINCT unnest($1::text[]) AS hash) h WHERE EXISTS(SELECT 1 FROM documents d WHERE d.content_sha256=h.hash) OR EXISTS(SELECT 1 FROM discovery_observations o WHERE o.metadata->'preview_hashes' @> jsonb_build_array(h.hash))").bind(hashes).fetch_one(&mut *tx).await?;
            metadata["already_represented_preview_documents"] = json!(represented);
            metadata["estimated_marginal_unseen_preview_documents"] =
                json!(unique as i64 - represented);
        } else {
            metadata["estimated_unseen_preview_documents"] = Value::Null;
            metadata["estimated_marginal_unseen_preview_documents"] = Value::Null;
        }
        observe(&mut tx, &job.url, raw.id, "endpoint_inspection", &metadata).await?;
        for reference in &inspection.references {
            let rel = if reference.documented_json {
                "documented_json_api"
            } else {
                &reference.relation
            };
            observe(&mut tx,&reference.url,raw.id,rel,&json!({"format_hint":reference.relation,"access_policy":"unreviewed_candidate","in_discovery_scope":job.policy.allows(&reference.url),"independence":"unknown","valid_source":false})).await?;
            if job.depth < job.policy.max_depth as i32 && job.policy.allows(&reference.url) {
                sqlx::query("SELECT id FROM discovery_scopes WHERE id=$1 FOR UPDATE")
                    .bind(&job.scope_id)
                    .fetch_one(&mut *tx)
                    .await?;
                let count: i32 =
                    sqlx::query_scalar("SELECT job_count FROM discovery_scopes WHERE id=$1")
                        .bind(&job.scope_id)
                        .fetch_one(&mut *tx)
                        .await?;
                if count < job.policy.max_jobs as i32 {
                    let inserted=sqlx::query("INSERT INTO discovery_jobs(id,scope_id,canonical_url,depth,priority,parent_request,reason) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(scope_id,canonical_url) DO NOTHING").bind(Uuid::new_v4()).bind(&job.scope_id).bind(reference.url.as_str()).bind(job.depth+1).bind((if reference.documented_json{20}else if reference.relation=="feed_autodiscovery"{15}else{5})+metadata["estimated_marginal_unseen_preview_documents"].as_i64().unwrap_or(0).min(20) as i32).bind(raw.id).bind(rel).execute(&mut *tx).await?;
                    if inserted.rows_affected() == 1 {
                        sqlx::query(
                            "UPDATE discovery_scopes SET job_count=job_count+1 WHERE id=$1",
                        )
                        .bind(&job.scope_id)
                        .execute(&mut *tx)
                        .await?;
                    }
                }
            }
        }
    }
    let (attempts,last_status):(i32,Option<i32>)=sqlx::query_as("SELECT attempts,(SELECT status FROM discovery_requests r WHERE r.job_id=j.id ORDER BY r.reserved_at DESC,r.id DESC LIMIT 1) FROM discovery_jobs j WHERE j.id=$1").bind(job.id).fetch_one(&mut *tx).await?;
    let retry = error.is_some()
        && !matches!(error, Some("invalid_retry_after" | "origin_blocked"))
        && attempts < 3
        && (matches!(
            error,
            Some(
                "rate_wait_exceeded"
                    | "timeout"
                    | "dns_error"
                    | "connection_error"
                    | "transport_error"
            )
        ) || last_status.is_some_and(|s| s == 408 || s == 429 || (500..600).contains(&s)));
    let state = if retry {
        "queued"
    } else if error.is_none() {
        "succeeded"
    } else if error == Some("robots_denied") {
        "blocked"
    } else {
        "failed"
    };
    let finished=sqlx::query("UPDATE discovery_jobs SET state=$3,error_code=$4,lease_token=NULL,lease_until=NULL,finished_at=CASE WHEN $5 THEN NULL ELSE clock_timestamp() END,not_before=CASE WHEN $5 THEN GREATEST(clock_timestamp()+interval '500 milliseconds',COALESCE((SELECT GREATEST(cooldown_until,next_allowed_at) FROM origin_budgets WHERE origin=$6),clock_timestamp())) ELSE not_before END WHERE id=$1 AND lease_token=$2 AND lease_until>clock_timestamp() AND EXISTS(SELECT 1 FROM discovery_scopes s WHERE s.id=scope_id AND s.state='active' AND s.policy->>'owner_identity'=current_database()||':'||current_schema() AND s.expires_at>clock_timestamp())").bind(job.id).bind(job.token).bind(state).bind(error).bind(retry).bind(job.url.origin().ascii_serialization()).execute(&mut *tx).await?;
    ensure!(finished.rows_affected() == 1, "discovery_lease_lost");
    tx.commit().await?;
    Ok(())
}
async fn observe(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    url: &Url,
    request: Uuid,
    relation: &str,
    metadata: &Value,
) -> Result<()> {
    let candidate = stable_id("discovery-candidate", &(1, url.as_str()))?;
    sqlx::query(
        "INSERT INTO discovery_candidates(id,canonical_url) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(&candidate)
    .bind(url.as_str())
    .execute(&mut **tx)
    .await?;
    let id = stable_id("discovery-observation", &(&candidate, request, relation))?;
    sqlx::query("INSERT INTO discovery_observations(id,candidate_id,request_id,relationship,metadata) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(id).bind(candidate).bind(request).bind(relation).bind(metadata).execute(&mut **tx).await?;
    Ok(())
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub candidate_id: String,
    pub decision: String,
    pub license: String,
    pub access_basis: String,
    pub reviewed_at: chrono::DateTime<chrono::Utc>,
    pub supersedes: Option<String>,
}
pub async fn review(pool: &PgPool, v: &Review) -> Result<String> {
    ensure!(
        ["requires_review", "rejected", "collection_approved"].contains(&v.decision.as_str())
            && !v.access_basis.trim().is_empty()
            && v.access_basis.len() <= 2000
            && !v.license.trim().is_empty()
            && v.license.len() <= 2000
            && v.reviewed_at <= chrono::Utc::now(),
        "invalid dated source policy review"
    );
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM discovery_candidates WHERE id=$1 FOR UPDATE")
        .bind(&v.candidate_id)
        .fetch_one(&mut *tx)
        .await?;
    let prior:Option<String>=sqlx::query_scalar("SELECT id FROM discovery_reviews WHERE candidate_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(&v.candidate_id).fetch_optional(&mut *tx).await?;
    let id = stable_id("discovery-review", &(1, v))?;
    if prior.as_deref() == Some(&id) {
        tx.commit().await?;
        return Ok(id);
    }
    ensure!(prior == v.supersedes, "stale source policy review");
    if v.decision == "collection_approved" {
        let valid:Option<bool>=sqlx::query_scalar("SELECT (metadata->>'valid_source')::boolean FROM discovery_observations WHERE candidate_id=$1 AND relationship='endpoint_inspection' ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(&v.candidate_id).fetch_optional(&mut *tx).await?;
        ensure!(
            valid == Some(true),
            "endpoint must be inspected before collection approval"
        );
    }
    sqlx::query("INSERT INTO discovery_reviews(id,candidate_id,decision,license,access_basis,reviewed_at,supersedes) VALUES($1,$2,$3,$4,$5,$6,$7)").bind(&id).bind(&v.candidate_id).bind(&v.decision).bind(&v.license).bind(&v.access_basis).bind(v.reviewed_at).bind(&v.supersedes).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(id)
}
pub async fn export_disabled(
    pool: &PgPool,
    candidate: &str,
    collector: crate::config::CollectorConfig,
) -> Result<crate::config::Registry> {
    let(url,review,license,basis,date):(String,String,String,String,chrono::DateTime<chrono::Utc>)=sqlx::query_as("SELECT c.canonical_url,r.id,r.license,r.access_basis,r.reviewed_at FROM discovery_candidates c JOIN LATERAL(SELECT * FROM discovery_reviews WHERE candidate_id=c.id ORDER BY recorded_at DESC,id DESC LIMIT 1) r ON r.decision='collection_approved' WHERE c.id=$1").bind(candidate).fetch_one(pool).await?;
    let kind:String=sqlx::query_scalar("SELECT metadata->>'kind' FROM discovery_observations WHERE candidate_id=$1 AND relationship='endpoint_inspection' ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(candidate).fetch_one(pool).await?;
    ensure!(
        matches!(
            (&collector, kind.as_str()),
            (crate::config::CollectorConfig::Rss, "rss")
                | (
                    crate::config::CollectorConfig::Json { .. },
                    "documented_json_api"
                )
        ),
        "collector configuration requires a compatible reviewed endpoint"
    );
    let source_id = format!("discovered-{}", &sha256(url.as_bytes())[..20]);
    let registry = crate::config::Registry {
        user_agent: "OIE/0.1 discovery-export".into(),
        http: crate::config::HttpSettings::default(),
        sources: vec![crate::config::Source {
            id: source_id.clone(),
            name: "Reviewed discovery candidate".into(),
            url: Url::parse(&url)?,
            enabled: false,
            min_interval_ms: 1000,
            policy: crate::config::AccessPolicy {
                public_access: true,
                license,
                access_review: format!(
                    "{basis}; discovery_candidate={candidate}; discovery_review={review}"
                ),
                reviewed_at: Some(date),
            },
            collector,
            category: "uncategorized".into(),
            expected_update: None,
            schedule: None,
        }],
    };
    registry.validate()?;
    let value = json!(registry);
    let hash = sha256(&serde_json::to_vec(&value)?);
    let id = stable_id("discovery-export", &(&review, &hash))?;
    sqlx::query("INSERT INTO discovery_exports(id,review_id,source_id,disabled_registry,config_sha256) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(id).bind(review).bind(source_id).bind(value).bind(hash).execute(pool).await?;
    Ok(registry)
}
pub async fn characterize(
    pool: &PgPool,
    candidate: &str,
    config: &crate::semantic::Config,
) -> Result<Value> {
    use crate::semantic::SemanticExtractor;
    let(observation,text):(String,String)=sqlx::query_as("SELECT id,metadata->>'preview_text' FROM discovery_observations WHERE candidate_id=$1 AND relationship='endpoint_inspection' AND metadata->>'preview_text' IS NOT NULL ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(candidate).fetch_one(pool).await?;
    let method = crate::semantic_general::GeneralExtractor {
        mode: crate::semantic_general::Mode::Full,
    };
    let result = method.extract("", &text, "discovery-quarantine", false, config);
    let (output, error) = match result {
        Ok(v) => (
            Some(
                json!({"interpretation":v,"input_sha256":sha256(text.as_bytes()),"configuration":crate::semantic_general::prepare_config("", &text, config, crate::semantic_general::Mode::Full)?,"kernel_sha256":crate::semantic_general::kernel_fingerprint(),"representation":"discovery normalized preview; evidence is the referenced observation/request","automatic_promotion":false}),
            ),
            None,
        ),
        Err(_) => (None, Some("semantic_validation_failed")),
    };
    let hash = config.fingerprint()?;
    let id = stable_id(
        "discovery-characterization",
        &(
            &observation,
            crate::semantic_general::METHOD,
            crate::semantic_general::VERSION,
            &hash,
        ),
    )?;
    sqlx::query("INSERT INTO discovery_characterizations(id,candidate_id,observation_id,method,version,config_sha256,output,error_code) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING").bind(&id).bind(candidate).bind(observation).bind(crate::semantic_general::METHOD).bind(crate::semantic_general::VERSION).bind(hash).bind(output).bind(error).execute(pool).await?;
    Ok(
        json!({"id":id,"error_code":error,"status":"quarantined_interpretation_only","source_activation":false,"automatic_identity_promotion":false}),
    )
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub scope_id: Option<String>,
    pub candidate_id: Option<String>,
}
impl Query {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=100).contains(&self.limit.unwrap_or(20))
                && (0..=10000).contains(&self.offset.unwrap_or(0)),
            "invalid discovery query bounds"
        );
        for id in self.scope_id.iter().chain(&self.candidate_id) {
            ensure!(
                !id.is_empty() && id.len() <= 256,
                "invalid discovery identifier"
            );
        }
        Ok(())
    }
}
pub async fn read(pool: &PgPool, resource: &str, q: &Query) -> Result<Value> {
    q.validate()?;
    let limit = q.limit.unwrap_or(20);
    let offset = q.offset.unwrap_or(0);
    let rows:Vec<Value>=match resource {
  "candidates"=>sqlx::query_scalar("SELECT to_jsonb(c)||jsonb_build_object('observations',COALESCE((SELECT jsonb_agg(to_jsonb(x)) FROM(SELECT o.id,o.relationship,o.request_id,o.recorded_at,o.metadata-'preview_text'-'preview_hashes' AS metadata FROM discovery_observations o WHERE o.candidate_id=c.id ORDER BY o.recorded_at DESC,o.id DESC LIMIT 10)x),'[]'),'policy_review',(SELECT to_jsonb(r) FROM discovery_reviews r WHERE r.candidate_id=c.id ORDER BY recorded_at DESC,id DESC LIMIT 1),'active_collection',false) FROM discovery_candidates c WHERE($1::text IS NULL OR c.id=$1) ORDER BY c.id LIMIT $2 OFFSET $3").bind(&q.candidate_id).bind(limit).bind(offset).fetch_all(pool).await?,
  "jobs"=>sqlx::query_scalar("SELECT to_jsonb(j) FROM discovery_jobs j WHERE($1::text IS NULL OR scope_id=$1) ORDER BY recorded_at,id LIMIT $2 OFFSET $3").bind(&q.scope_id).bind(limit).bind(offset).fetch_all(pool).await?,
  "reviews"=>sqlx::query_scalar("SELECT to_jsonb(r) FROM discovery_reviews r WHERE($1::text IS NULL OR candidate_id=$1) ORDER BY recorded_at,id LIMIT $2 OFFSET $3").bind(&q.candidate_id).bind(limit).bind(offset).fetch_all(pool).await?,
  "provenance"=>sqlx::query_scalar("SELECT to_jsonb(o)-'metadata'||jsonb_build_object('metadata',o.metadata-'preview_text'-'preview_hashes','requested_url',r.requested_url,'purpose',r.purpose,'response_sha256',r.body_sha256,'status',r.status,'body_complete',r.body_complete,'received_at',r.received_at,'parent_request',j.parent_request,'depth',j.depth,'scope_id',j.scope_id) FROM discovery_observations o JOIN discovery_requests r ON r.id=o.request_id JOIN discovery_jobs j ON j.id=r.job_id WHERE($1::text IS NULL OR o.candidate_id=$1) ORDER BY o.recorded_at,o.id LIMIT $2 OFFSET $3").bind(&q.candidate_id).bind(limit).bind(offset).fetch_all(pool).await?,
  "metrics"=>vec![sqlx::query_scalar("SELECT jsonb_build_object('scopes',(SELECT COUNT(*) FROM discovery_scopes),'jobs',(SELECT COUNT(*) FROM discovery_jobs),'completed_jobs',(SELECT COUNT(*) FROM discovery_jobs WHERE state='succeeded'),'failed_jobs',(SELECT COUNT(*) FROM discovery_jobs WHERE state IN ('failed','blocked')),'requests',(SELECT COUNT(*) FROM discovery_requests),'candidates',(SELECT COUNT(*) FROM discovery_candidates),'structurally_qualified_candidates',(SELECT COUNT(DISTINCT candidate_id) FROM discovery_observations WHERE metadata->>'valid_source'='true'),'collection_approvals',(SELECT COUNT(*) FROM discovery_reviews WHERE decision='collection_approved'),'automatic_activations',0,'characterization_failures',(SELECT COUNT(*) FROM discovery_characterizations WHERE error_code IS NOT NULL))").fetch_one(pool).await?],
  _=>anyhow::bail!("unknown discovery resource"),
 };
    Ok(
        json!({resource:rows,"limit":limit,"offset":offset,"collection_activation":"explicit separate registry operation required","automatic_identity_promotion":false}),
    )
}
