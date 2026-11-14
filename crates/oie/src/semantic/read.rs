use super::*;
use serde_json::json;
use sqlx::PgPool;
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    #[serde(default)]
    pub q: String,
    pub source: Option<String>,
    pub run_id: Option<String>,
    pub document_id: Option<Uuid>,
    pub entity_id: Option<String>,
    pub as_of: Option<DateTime<Utc>>,
    pub event_from: Option<DateTime<Utc>>,
    pub event_to: Option<DateTime<Utc>>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub compare_with: Option<String>,
}
impl Query {
    pub fn validate(&self, resource: &str) -> Result<()> {
        crate::model::SearchQuery {
            q: self.q.clone(),
            source: self.source.clone(),
            limit: self.limit,
            offset: self.offset,
        }
        .validate()?;
        ensure!(
            [
                "runs",
                "mentions",
                "candidates",
                "entities",
                "claims",
                "correlations",
                "resolutions",
                "identity-history",
                "lineage",
                "versions",
                "verifications",
                "revisions"
            ]
            .contains(&resource),
            "unknown semantic resource"
        );
        for id in self
            .run_id
            .iter()
            .chain(&self.entity_id)
            .chain(&self.compare_with)
        {
            ensure!(
                !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control),
                "invalid semantic identifier"
            );
        }
        ensure!(
            resource == "claims" || (self.event_from.is_none() && self.event_to.is_none()),
            "event filters apply only to claims"
        );
        if let (Some(a), Some(b)) = (self.event_from, self.event_to) {
            ensure!(a < b, "invalid event window");
        }
        ensure!(
            resource == "revisions" || self.compare_with.is_none(),
            "revision comparison requires the revisions resource"
        );
        if resource == "revisions" {
            ensure!(
                self.run_id.is_some()
                    && self.compare_with.is_some()
                    && self.run_id != self.compare_with,
                "two distinct interpretation revisions required"
            );
        }
        Ok(())
    }
}
fn pattern(s: &str) -> String {
    format!(
        "%{}%",
        s.trim()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}
fn keys(output: &Value, kind: &str) -> BTreeSet<String> {
    output[kind]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            let mut v = v.clone();
            v.as_object_mut().unwrap().remove("local_id");
            serde_json::to_string(&v).unwrap()
        })
        .collect()
}
pub async fn read(pool: &PgPool, resource: &str, id: Option<&str>, query: &Query) -> Result<Value> {
    query.validate(resource)?;
    ensure!(
        id.is_none_or(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)),
        "invalid semantic identifier"
    );
    let limit = query.limit.unwrap_or(20);
    let offset = query.offset.unwrap_or(0);
    let rows: Vec<Value> = match resource {
        "mentions" | "candidates" | "claims" => {
            let kind = match resource {
                "mentions" => "mention",
                "candidates" => "candidate",
                _ => "claim",
            };
            sqlx::query_scalar(r#"
             SELECT to_jsonb(o)||jsonb_build_object('evidence_id',s.evidence_id,'document_id',s.document_id,'source_id',r.source_id,'source_revision_id',r.source_revision_id,'extractor_id',s.extractor_id,'extractor_version',s.extractor_version,'config_sha256',s.config_sha256,'input_sha256',s.input_sha256,'representation','normalized_v1','offset_unit','UTF-8 bytes, half-open','available_at',GREATEST(s.available_at,oie_semantic_known_at(s.id)),
              'review',COALESCE((SELECT to_jsonb(v) FROM semantic_reviews v WHERE v.run_id=s.id AND oie_semantic_visible(v.id,$1) AND ($1::timestamptz IS NULL OR v.recorded_at<=$1) ORDER BY recorded_at DESC,id DESC LIMIT 1),jsonb_build_object('decision','pending')),
              'resolution',(SELECT to_jsonb(v) FROM semantic_resolutions v WHERE oie_semantic_visible(v.id,$1) AND v.mention_id=CASE WHEN o.kind='claim' THEN o.subject_id WHEN o.kind='candidate' THEN o.parent_id ELSE o.id END AND ($1::timestamptz IS NULL OR v.recorded_at<=$1) ORDER BY recorded_at DESC,id DESC LIMIT 1),
              'verification_review',(SELECT to_jsonb(v) FROM semantic_verifications v WHERE v.claim_id=o.id AND oie_semantic_visible(v.id,$1) AND ($1::timestamptz IS NULL OR v.recorded_at<=$1) ORDER BY recorded_at DESC,id DESC LIMIT 1),
              'source_publication_time',e.reported_published_at,'source_modification_time',e.reported_modified_at,'observed_at',e.observed_at,'ingested_at',d.first_ingested_at,'knowledge_semantics','OIE interpretation availability, never backfilled from publication date')
             FROM semantic_objects o JOIN semantic_runs s ON s.id=o.run_id JOIN document_evidence e ON e.id=s.evidence_id JOIN documents d ON d.id=s.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id
             WHERE o.kind=$2 AND oie_semantic_visible(s.id,$1) AND ($1::timestamptz IS NULL OR (s.available_at<=$1 AND e.observed_at<=$1 AND r.finished_at<=$1 AND d.first_ingested_at<=$1))
             AND ($3::text IS NULL OR o.id=$3) AND ($4::text IS NULL OR r.source_id=$4) AND ($5::text IS NULL OR s.id=$5) AND ($6::uuid IS NULL OR s.document_id=$6)
             AND ($7::text IS NULL OR o.payload->>'entity_key'=$7 OR o.payload->>'subject_key'=$7 OR o.payload->>'object_key'=$7 OR EXISTS(SELECT 1 FROM semantic_resolutions v WHERE oie_semantic_visible(v.id,$1) AND v.mention_id=CASE WHEN o.kind='claim' THEN o.subject_id WHEN o.kind='candidate' THEN o.parent_id ELSE o.id END AND v.entity_id=$7 AND v.decision='resolved' AND ($1::timestamptz IS NULL OR v.recorded_at<=$1)))
             AND (COALESCE(o.payload->'span'->>'text',o.payload->'identifier'->>'value','') ILIKE $8 ESCAPE '\')
             AND ($9::timestamptz IS NULL OR (o.payload->'scope'->>'event_time')::timestamptz>=$9)
             AND ($10::timestamptz IS NULL OR (o.payload->'scope'->>'event_time')::timestamptz<$10)
             ORDER BY s.available_at,o.id LIMIT $11 OFFSET $12
            "#).bind(query.as_of).bind(kind).bind(id).bind(&query.source).bind(&query.run_id).bind(query.document_id).bind(&query.entity_id).bind(pattern(&query.q)).bind(query.event_from).bind(query.event_to).bind(limit).bind(offset).fetch_all(pool).await?
        }
        "runs" => {
            sqlx::query_scalar("SELECT (to_jsonb(s)-'output'-'config')||jsonb_build_object('source_id',r.source_id,'source_revision_id',r.source_revision_id,'available_at',GREATEST(s.available_at,oie_semantic_known_at(s.id)),'review',COALESCE((SELECT to_jsonb(v) FROM semantic_reviews v WHERE v.run_id=s.id AND oie_semantic_visible(v.id,$1) AND ($1::timestamptz IS NULL OR v.recorded_at<=$1) ORDER BY recorded_at DESC,id DESC LIMIT 1),jsonb_build_object('decision','pending')),'automatic_identity_promotion_enabled',false,'objects',(SELECT COUNT(*) FROM semantic_objects WHERE run_id=s.id)) FROM semantic_runs s JOIN document_evidence e ON e.id=s.evidence_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE oie_semantic_visible(s.id,$1) AND ($1::timestamptz IS NULL OR s.available_at<=$1) AND ($2::text IS NULL OR s.id=$2) AND ($3::text IS NULL OR r.source_id=$3) AND ($4::uuid IS NULL OR s.document_id=$4) ORDER BY s.available_at,s.id LIMIT $5 OFFSET $6")
                .bind(query.as_of).bind(id.or(query.run_id.as_deref())).bind(&query.source).bind(query.document_id).bind(limit).bind(offset).fetch_all(pool).await?
        }
        "entities" => {
            sqlx::query_scalar(r#"
             SELECT to_jsonb(e)||jsonb_build_object('aliases',COALESCE((SELECT jsonb_agg(to_jsonb(x)) FROM (
               SELECT DISTINCT ON(o.payload->'span'->>'text',o.payload->>'language') o.payload->'span'->>'text' AS text,o.payload->>'language' AS language,s.evidence_id,o.id AS mention_id,s.available_at,v.id AS resolution_id
               FROM semantic_resolutions v JOIN semantic_objects o ON o.id=v.mention_id JOIN semantic_runs s ON s.id=o.run_id
               WHERE oie_semantic_visible(v.id,$1) AND oie_semantic_visible(s.id,$1) AND v.entity_id=e.id AND v.decision='resolved' AND ($1::timestamptz IS NULL OR (v.recorded_at<=$1 AND s.available_at<=$1))
               AND NOT EXISTS(SELECT 1 FROM semantic_resolutions later WHERE later.mention_id=v.mention_id AND oie_semantic_visible(later.id,$1) AND (later.recorded_at,later.id)>(v.recorded_at,v.id) AND ($1::timestamptz IS NULL OR later.recorded_at<=$1))
               ORDER BY o.payload->'span'->>'text',o.payload->>'language',s.available_at LIMIT 20) x),'[]'),
              'identity_reviews',COALESCE((SELECT jsonb_agg(to_jsonb(x)) FROM (SELECT v.*,v.action='merge' AS active_link FROM semantic_identity_reviews v WHERE oie_semantic_visible(v.id,$1) AND (v.left_entity=e.id OR v.right_entity=e.id) AND ($1::timestamptz IS NULL OR v.recorded_at<=$1) AND NOT EXISTS(SELECT 1 FROM semantic_identity_reviews newer WHERE newer.left_entity=v.left_entity AND oie_semantic_visible(newer.id,$1) AND newer.right_entity=v.right_entity AND (newer.recorded_at,newer.id)>(v.recorded_at,v.id) AND ($1::timestamptz IS NULL OR newer.recorded_at<=$1)) ORDER BY v.recorded_at,v.id LIMIT 20) x),'[]'),
              'semantics','operator-reviewed identifier assertions; original entities/mentions are never physically merged')
             FROM knowledge_entities e WHERE NOT EXISTS(SELECT 1 FROM semantic_entity_origins origin WHERE origin.entity_id=e.id AND NOT oie_semantic_visible(origin.review_id,$1)) AND ($1::timestamptz IS NULL OR e.recorded_at<=$1) AND ($2::text IS NULL OR e.id=$2) AND e.canonical_name ILIKE $3 ESCAPE '\' ORDER BY e.id LIMIT $4 OFFSET $5
            "#).bind(query.as_of).bind(id.or(query.entity_id.as_deref())).bind(pattern(&query.q)).bind(limit).bind(offset).fetch_all(pool).await?
        }
        "correlations" => {
            sqlx::query_scalar(r#"
             SELECT to_jsonb(c)||jsonb_build_object('review',COALESCE((SELECT to_jsonb(v) FROM semantic_correlation_reviews v WHERE v.correlation_id=c.id AND oie_semantic_visible(v.id,$1) AND ($1::timestamptz IS NULL OR v.recorded_at<=$1) ORDER BY v.recorded_at DESC,v.id DESC LIMIT 1),jsonb_build_object('decision','pending')),'left_evidence_id',a.evidence_id,'right_evidence_id',b.evidence_id,'left_source_id',ar.source_id,'right_source_id',br.source_id)
             FROM semantic_correlations c JOIN semantic_objects l ON l.id=c.left_claim JOIN semantic_runs a ON a.id=l.run_id JOIN semantic_objects r ON r.id=c.right_claim JOIN semantic_runs b ON b.id=r.run_id
             JOIN document_evidence ae ON ae.id=a.evidence_id JOIN fetches af ON af.id=ae.fetch_id JOIN ingestion_runs ar ON ar.id=af.run_id
             JOIN document_evidence be ON be.id=b.evidence_id JOIN fetches bf ON bf.id=be.fetch_id JOIN ingestion_runs br ON br.id=bf.run_id
             WHERE oie_semantic_visible(c.id,$1) AND oie_semantic_visible(a.id,$1) AND oie_semantic_visible(b.id,$1) AND ($1::timestamptz IS NULL OR (c.recorded_at<=$1 AND a.available_at<=$1 AND b.available_at<=$1)) AND ($2::text IS NULL OR c.id=$2)
             AND ($3::text IS NULL OR l.run_id=$3 OR r.run_id=$3) AND ($4::text IS NULL OR ar.source_id=$4 OR br.source_id=$4)
             ORDER BY c.recorded_at,c.id LIMIT $5 OFFSET $6
            "#).bind(query.as_of).bind(id).bind(&query.run_id).bind(&query.source).bind(limit).bind(offset).fetch_all(pool).await?
        }
        "resolutions" => {
            sqlx::query_scalar("SELECT to_jsonb(v)||jsonb_build_object('evidence_id',s.evidence_id,'run_id',s.id,'mention_span',o.payload->'span','source_id',r.source_id) FROM semantic_resolutions v JOIN semantic_objects o ON o.id=v.mention_id JOIN semantic_runs s ON s.id=o.run_id JOIN document_evidence e ON e.id=s.evidence_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE oie_semantic_visible(v.id,$1) AND oie_semantic_visible(s.id,$1) AND ($1::timestamptz IS NULL OR (v.recorded_at<=$1 AND s.available_at<=$1)) AND ($2::text IS NULL OR v.id=$2) AND ($3::text IS NULL OR s.id=$3) AND ($4::text IS NULL OR v.entity_id=$4) AND ($5::text IS NULL OR r.source_id=$5) ORDER BY v.recorded_at,v.id LIMIT $6 OFFSET $7")
                .bind(query.as_of).bind(id).bind(&query.run_id).bind(&query.entity_id).bind(&query.source).bind(limit).bind(offset).fetch_all(pool).await?
        }
        "identity-history" => {
            sqlx::query_scalar("SELECT to_jsonb(v)||jsonb_build_object('effective_at_cutoff',NOT EXISTS(SELECT 1 FROM semantic_identity_reviews later WHERE later.left_entity=v.left_entity AND oie_semantic_visible(later.id,$1) AND later.right_entity=v.right_entity AND (later.recorded_at,later.id)>(v.recorded_at,v.id) AND ($1::timestamptz IS NULL OR later.recorded_at<=$1)),'physical_entities_merged',false) FROM semantic_identity_reviews v WHERE oie_semantic_visible(v.id,$1) AND ($1::timestamptz IS NULL OR v.recorded_at<=$1) AND ($2::text IS NULL OR v.id=$2) AND ($3::text IS NULL OR v.left_entity=$3 OR v.right_entity=$3) ORDER BY v.recorded_at,v.id LIMIT $4 OFFSET $5")
                .bind(query.as_of).bind(id).bind(&query.entity_id).bind(limit).bind(offset).fetch_all(pool).await?
        }
        "lineage" => {
            sqlx::query_scalar("SELECT to_jsonb(v) FROM semantic_lineage_reviews v WHERE oie_semantic_visible(v.id,$1) AND ($1::timestamptz IS NULL OR v.recorded_at<=$1) AND ($2::text IS NULL OR v.id=$2) ORDER BY v.recorded_at,v.id LIMIT $3 OFFSET $4")
                .bind(query.as_of).bind(id).bind(limit).bind(offset).fetch_all(pool).await?
        }
        "verifications" => {
            sqlx::query_scalar("SELECT to_jsonb(v)||jsonb_build_object('run_id',s.id,'evidence_id',s.evidence_id) FROM semantic_verifications v JOIN semantic_objects o ON o.id=v.claim_id JOIN semantic_runs s ON s.id=o.run_id WHERE oie_semantic_visible(v.id,$1) AND oie_semantic_visible(s.id,$1) AND ($1::timestamptz IS NULL OR (v.recorded_at<=$1 AND s.available_at<=$1)) AND ($2::text IS NULL OR v.id=$2) AND ($3::text IS NULL OR s.id=$3) ORDER BY v.recorded_at,v.id LIMIT $4 OFFSET $5").bind(query.as_of).bind(id).bind(&query.run_id).bind(limit).bind(offset).fetch_all(pool).await?
        }
        "versions" => {
            sqlx::query_scalar("SELECT to_jsonb(x) FROM (SELECT extractor_id,extractor_version,config_sha256,schema_version,COUNT(*) AS interpretations,MIN(GREATEST(available_at,oie_semantic_known_at(id))) AS first_available_at,MAX(GREATEST(available_at,oie_semantic_known_at(id))) AS last_available_at FROM semantic_runs WHERE oie_semantic_visible(id,$1) AND ($1::timestamptz IS NULL OR available_at<=$1) GROUP BY extractor_id,extractor_version,config_sha256,schema_version ORDER BY extractor_id,extractor_version,config_sha256 LIMIT $2 OFFSET $3) x")
                .bind(query.as_of).bind(limit).bind(offset).fetch_all(pool).await?
        }
        "revisions" => {
            let runs:Vec<(String,Value,Value)>=sqlx::query_as("SELECT id,(to_jsonb(s)-'output'-'config')||jsonb_build_object('available_at',GREATEST(available_at,oie_semantic_known_at(id))),output FROM semantic_runs s WHERE id=ANY($1) AND oie_semantic_visible(id,$2) AND ($2::timestamptz IS NULL OR available_at<=$2) ORDER BY id").bind(&[query.run_id.as_ref().unwrap(),query.compare_with.as_ref().unwrap()][..]).bind(query.as_of).fetch_all(pool).await?;
            if runs.len() != 2 {
                return Ok(json!({"left":null,"right":null,"difference":null,"comparison":"both requested revisions must be available at the cutoff","as_of":query.as_of,"automatic_identity_promotion_enabled":false}));
            }
            let left = runs
                .iter()
                .find(|r| Some(&r.0) == query.run_id.as_ref())
                .unwrap();
            let right = runs
                .iter()
                .find(|r| Some(&r.0) == query.compare_with.as_ref())
                .unwrap();
            let mut diff = serde_json::Map::new();
            for kind in ["mentions", "candidates", "claims"] {
                let a = keys(&left.2, kind);
                let b = keys(&right.2, kind);
                diff.insert(kind.into(),json!({"unchanged":a.intersection(&b).count(),"removed":a.difference(&b).count(),"added":b.difference(&a).count(),"removed_samples":a.difference(&b).take(20).collect::<Vec<_>>(),"added_samples":b.difference(&a).take(20).collect::<Vec<_>>() }));
            }
            return Ok(
                json!({"left":left.1,"right":right.1,"difference":diff,"comparison":"semantic values and spans, ignoring only local object IDs; no history is overwritten","as_of":query.as_of,"automatic_identity_promotion_enabled":false}),
            );
        }
        _ => unreachable!(),
    };
    Ok(
        json!({resource:rows,"limit":limit,"offset":offset,"as_of":query.as_of,"automatic_identity_promotion_enabled":false,"material_access":"same restricted reader trust domain as document evidence","status_semantics":"interpretation/correlation candidates and explicit operator decisions; no automatic fact verification"}),
    )
}
