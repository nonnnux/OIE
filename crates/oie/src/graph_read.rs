use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub enum ReadKind {
    Entities,
    Entity,
    Claims,
    Claim,
    Evidence,
    Observation,
    Contradictions,
    Changes,
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphQuery {
    #[serde(default)]
    pub q: String,
    pub source: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub as_of: Option<DateTime<Utc>>,
    pub event_from: Option<DateTime<Utc>>,
    pub event_to: Option<DateTime<Utc>>,
    pub valid_at: Option<DateTime<Utc>>,
    pub published_before: Option<DateTime<Utc>>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub namespace: Option<Uuid>,
    pub depth: Option<u8>,
}
impl GraphQuery {
    pub fn validate(&self) -> Result<()> {
        crate::model::SearchQuery {
            q: self.q.clone(),
            source: self.source.clone(),
            limit: self.limit,
            offset: self.offset,
        }
        .validate()?;
        ensure!(
            self.depth.is_none_or(|d| (1..=3).contains(&d)),
            "graph depth must be 1..3"
        );
        if let (Some(a), Some(b)) = (self.event_from, self.event_to) {
            ensure!(a < b, "invalid event window");
        }
        if let (Some(a), Some(b)) = (self.from, self.to) {
            ensure!(a < b, "invalid change window");
        }
        Ok(())
    }
}

const CLAIM_VIEW: &str = r#"
SELECT to_jsonb(c)||jsonb_build_object(
 'subject',(SELECT to_jsonb(m) FROM knowledge_mentions m WHERE m.id=c.subject_id),
 'object',(SELECT to_jsonb(m) FROM knowledge_mentions m WHERE m.id=c.object_id),
 'verification',COALESCE((SELECT to_jsonb(v) FROM knowledge_reviews v WHERE v.claim_id=c.id AND ($1::timestamptz IS NULL OR v.recorded_at<=$1) ORDER BY v.recorded_at DESC,v.id DESC LIMIT 1),jsonb_build_object('state','unverified','basis',NULL,'actor',NULL)),
 'support_count',(SELECT COUNT(*) FROM knowledge_support s WHERE s.claim_id=c.id AND ($1::timestamptz IS NULL OR s.recorded_at<=$1)),
 'support',COALESCE((SELECT jsonb_agg(to_jsonb(x) ORDER BY x.recorded_at,x.evidence_id) FROM (
   SELECT s.*,e.document_id,e.item_locator,e.source_item_key,e.reported_url,e.observed_at,e.reported_published_at,e.reported_modified_at,
     r.source_id,r.source_revision_id,r.source_snapshot,f.body_sha256 AS raw_body_sha256
   FROM knowledge_support s JOIN document_evidence e ON e.id=s.evidence_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id
   WHERE s.claim_id=c.id AND ($1::timestamptz IS NULL OR s.recorded_at<=$1) ORDER BY s.recorded_at,s.evidence_id LIMIT 20
 ) x),'[]'),
 'reviewed_independent_lineages',(SELECT COUNT(DISTINCT lineage_key) FROM knowledge_support s WHERE s.claim_id=c.id AND s.stance='supports' AND s.independence='reviewed_independent' AND ($1::timestamptz IS NULL OR s.recorded_at<=$1)),
 'superseded_as_of',EXISTS(SELECT 1 FROM knowledge_claims newer WHERE newer.supersedes=c.id AND ($1::timestamptz IS NULL OR newer.recorded_at<=$1)),
 'provenance_semantics','source assertions and operator review declarations; counts do not independently verify truth') AS data
FROM knowledge_claims c
WHERE ($1::timestamptz IS NULL OR c.recorded_at<=$1)
"#;

fn pattern(text: &str) -> String {
    format!(
        "%{}%",
        text.trim()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

pub async fn read(
    pool: &PgPool,
    kind: ReadKind,
    id: Option<&str>,
    query: &GraphQuery,
) -> Result<Value> {
    query.validate()?;
    ensure!(
        id.is_none_or(|v| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control)),
        "invalid graph identifier"
    );
    let limit = query.limit.unwrap_or(20);
    let offset = query.offset.unwrap_or(0);
    match kind {
        ReadKind::Entities | ReadKind::Entity => {
            let rows:Vec<Value>=sqlx::query_scalar(r#"
             SELECT to_jsonb(e)||jsonb_build_object('resolution_state','identifier_assertion',
              'aliases',COALESCE((SELECT jsonb_agg(to_jsonb(x)) FROM (
               SELECT DISTINCT ON(original_text,language) original_text,language,evidence_id,id AS mention_id,recorded_at
               FROM knowledge_mentions m WHERE m.entity_id=e.id AND ($1::timestamptz IS NULL OR m.recorded_at<=$1)
               ORDER BY original_text,language,recorded_at LIMIT 20) x),'[]'),
              'mention_count',(SELECT COUNT(*) FROM knowledge_mentions m WHERE m.entity_id=e.id AND ($1::timestamptz IS NULL OR m.recorded_at<=$1)))
             FROM knowledge_entities e WHERE ($1::timestamptz IS NULL OR e.recorded_at<=$1)
             AND ($2::text IS NULL OR e.id=$2)
             AND (e.canonical_name ILIKE $3 ESCAPE '\' OR EXISTS(SELECT 1 FROM knowledge_mentions m WHERE m.entity_id=e.id AND m.original_text ILIKE $3 ESCAPE '\' AND ($1::timestamptz IS NULL OR m.recorded_at<=$1)))
             AND ($4::text IS NULL OR EXISTS(SELECT 1 FROM knowledge_mentions m JOIN document_evidence ev ON ev.id=m.evidence_id JOIN fetches f ON f.id=ev.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE m.entity_id=e.id AND r.source_id=$4 AND ($1::timestamptz IS NULL OR m.recorded_at<=$1)))
             ORDER BY e.id LIMIT $5 OFFSET $6
            "#).bind(query.as_of).bind(id).bind(pattern(&query.q)).bind(&query.source).bind(limit).bind(offset).fetch_all(pool).await?;
            Ok(json!({"entities":rows,"limit":limit,"offset":offset,"as_of":query.as_of}))
        }
        ReadKind::Claims | ReadKind::Claim => {
            let mut sql = sqlx::QueryBuilder::<sqlx::Postgres>::new(CLAIM_VIEW);
            // CLAIM_VIEW uses $1 in nested provenance filters; reserve it before further binds.
            sql.push(" AND ")
                .push_bind(query.as_of)
                .push(" IS NOT DISTINCT FROM $1::timestamptz");
            if let Some(id) = id {
                sql.push(" AND c.id=").push_bind(id);
            }
            if let Some(source) = &query.source {
                sql.push(" AND c.source_id=").push_bind(source);
            }
            if !query.q.is_empty() {
                sql.push(" AND c.predicate ILIKE ")
                    .push_bind(pattern(&query.q))
                    .push(r#" ESCAPE '\'"#);
            }
            if let Some(time) = query.event_from {
                sql.push(" AND c.event_time>=").push_bind(time);
            }
            if let Some(time) = query.event_to {
                sql.push(" AND c.event_time<").push_bind(time);
            }
            if let Some(time) = query.valid_at {
                sql.push(
                    " AND c.valid_from IS NOT NULL AND c.valid_to IS NOT NULL AND c.valid_from<=",
                )
                .push_bind(time)
                .push(" AND c.valid_to>")
                .push_bind(time);
            }
            if let Some(time) = query.published_before {
                sql.push(" AND EXISTS(SELECT 1 FROM knowledge_mentions m JOIN document_evidence e ON e.id=m.evidence_id WHERE m.id=c.subject_id AND e.reported_published_at<=").push_bind(time).push(")");
            }
            sql.push(" ORDER BY c.recorded_at,c.id LIMIT ")
                .push_bind(limit)
                .push(" OFFSET ")
                .push_bind(offset);
            let rows: Vec<Value> = sql.build_query_scalar().fetch_all(pool).await?;
            Ok(
                json!({"claims":rows,"limit":limit,"offset":offset,"as_of":query.as_of,"event_window":{"from":query.event_from,"to":query.event_to},"validity_semantics":"half-open intervals; unknown bounds excluded when valid_at is requested","provenance_limit":20}),
            )
        }
        ReadKind::Evidence => {
            let id = Uuid::parse_str(id.ok_or_else(|| anyhow::anyhow!("evidence id required"))?)?;
            let row:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(e)||jsonb_build_object('source_id',r.source_id,'source_revision_id',r.source_revision_id,'source_snapshot',r.source_snapshot,'knowledge_recorded_at',r.finished_at,'ingested_at',d.first_ingested_at,'raw_body_sha256',f.body_sha256,'body_complete_recorded',f.body_complete,'http_status',f.status,'fetch_error',f.error_code,'redistribution',sc.redistribution,'retention_class',sc.retention_class) FROM document_evidence e JOIN documents d ON d.id=e.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id JOIN source_controls sc ON sc.source_id=r.source_id WHERE e.id=$1 AND ($2::timestamptz IS NULL OR r.finished_at<=$2)")
                .bind(id).bind(query.as_of).fetch_optional(pool).await?;
            Ok(json!({"evidence":row,"raw_download_available":false}))
        }
        ReadKind::Observation => {
            let id =
                Uuid::parse_str(id.ok_or_else(|| anyhow::anyhow!("observation id required"))?)?;
            let row:Option<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',f.id,'run_id',f.run_id,'source_id',r.source_id,'source_revision_id',r.source_revision_id,'requested_at',f.requested_at,'observed_at',f.received_at,'http_status',f.status,'body_sha256',f.body_sha256,'complete',f.body_complete,'error_code',f.error_code,'source_snapshot',r.source_snapshot) FROM fetches f JOIN ingestion_runs r ON r.id=f.run_id WHERE f.id=$1 AND ($2::timestamptz IS NULL OR f.received_at<=$2)")
                .bind(id).bind(query.as_of).fetch_optional(pool).await?;
            Ok(json!({"observation":row,"raw_download_available":false}))
        }
        ReadKind::Contradictions => {
            let rows:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(s)||jsonb_build_object('document_id',e.document_id,'source_id',r.source_id,'source_revision_id',r.source_revision_id,'related_claim_ids',COALESCE((SELECT jsonb_agg(c.id ORDER BY c.id) FROM knowledge_support related JOIN knowledge_claims c ON c.id=related.claim_id WHERE related.evidence_id=e.id AND c.id<>s.claim_id AND related.stance='supports' AND ($2::timestamptz IS NULL OR c.recorded_at<=$2)),'[]'),'conflict_state','explicitly_annotated_disagreement_not_truth_decision') FROM knowledge_support s JOIN document_evidence e ON e.id=s.evidence_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE s.claim_id=$1 AND s.stance='contradicts' AND ($2::timestamptz IS NULL OR s.recorded_at<=$2) ORDER BY s.recorded_at,s.evidence_id LIMIT $3 OFFSET $4")
                .bind(id).bind(query.as_of).bind(limit).bind(offset).fetch_all(pool).await?;
            Ok(json!({"contradictions":rows,"as_of":query.as_of,"limit":limit,"offset":offset}))
        }
        ReadKind::Changes => {
            let start = query
                .from
                .ok_or_else(|| anyhow::anyhow!("change window from required"))?;
            let end = query
                .to
                .ok_or_else(|| anyhow::anyhow!("change window to required"))?;
            let rows:Vec<Value>=sqlx::query_scalar(r#"
             WITH changes AS (
              SELECT c.id,c.id AS claim_id,c.source_id,c.recorded_at,'claim_revision'::text AS change_type,to_jsonb(c) AS data FROM knowledge_claims c
              UNION ALL SELECT s.claim_id||':'||s.evidence_id||':'||s.stance,s.claim_id,c.source_id,s.recorded_at,'evidence_link',to_jsonb(s) FROM knowledge_support s JOIN knowledge_claims c ON c.id=s.claim_id
              UNION ALL SELECT v.id,v.claim_id,c.source_id,v.recorded_at,'verification_review',to_jsonb(v) FROM knowledge_reviews v JOIN knowledge_claims c ON c.id=v.claim_id
             ) SELECT to_jsonb(changes) FROM changes WHERE recorded_at>$1 AND recorded_at<=$2 AND ($3::text IS NULL OR source_id=$3)
             ORDER BY recorded_at,id LIMIT $4 OFFSET $5
            "#).bind(start).bind(end).bind(&query.source).bind(limit).bind(offset).fetch_all(pool).await?;
            Ok(
                json!({"changes":rows,"from_exclusive":start,"to_inclusive":end,"limit":limit,"offset":offset,"time_dimension":"OIE annotation/revision recording time, not event occurrence time"}),
            )
        }
    }
}
