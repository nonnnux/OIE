//! Blinded, document-grouped evaluation workflow; reviewer claims are not verified human identity.
pub mod dataset;
pub mod human_policy;
pub mod human_protocol;
pub mod human_workflow;
pub mod protocol_v2;
pub mod replay;
pub mod replay_store;
pub mod scoring;

use crate::{
    knowledge::stable_id,
    normalize::sha256,
    semantic::{self, SemanticExtractor},
    semantic_general::{self, GeneralExtractor, Mode},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub corpus_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}
impl Query {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=100).contains(&self.limit.unwrap_or(20))
                && (0..=10000).contains(&self.offset.unwrap_or(0))
                && self
                    .corpus_id
                    .as_ref()
                    .is_none_or(|s| !s.is_empty() && s.len() <= 256),
            "invalid evaluation query"
        );
        Ok(())
    }
}
pub async fn read(pool: &PgPool, resource: &str, q: &Query) -> Result<Value> {
    q.validate()?;
    let rows:Vec<Value>=match resource{
  "corpora"=>sqlx::query_scalar("SELECT (to_jsonb(c)-'protocol')||jsonb_build_object('protocol',c.protocol-'excluded_body_sha256','excluded_document_hashes',jsonb_array_length(c.protocol->'excluded_body_sha256')) FROM evaluation_corpora c WHERE($1::text IS NULL OR id=$1) ORDER BY id LIMIT $2 OFFSET $3").bind(&q.corpus_id).bind(q.limit.unwrap_or(20)).bind(q.offset.unwrap_or(0)).fetch_all(pool).await?,
  "samples"=>sqlx::query_scalar("SELECT to_jsonb(s) FROM evaluation_samples s WHERE($1::text IS NULL OR corpus_id=$1) ORDER BY id LIMIT $2 OFFSET $3").bind(&q.corpus_id).bind(q.limit.unwrap_or(20)).bind(q.offset.unwrap_or(0)).fetch_all(pool).await?,
  "metrics"=>{let id=q.corpus_id.as_ref().ok_or_else(||anyhow::anyhow!("corpus_id required"))?;vec![summary(pool,id).await?]},
  _=>anyhow::bail!("unknown evaluation resource")
 };
    Ok(json!({resource:rows,"limit":q.limit.unwrap_or(20),"offset":q.offset.unwrap_or(0)}))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SamplingSpec {
    pub label: String,
    pub origin: String,
    pub source_ids: Vec<String>,
    pub heldout_sources: Vec<String>,
    pub previously_evaluated_sources: Vec<String>,
    pub excluded_body_sha256: Vec<String>,
    pub license_review: String,
    pub reviewed_at: chrono::DateTime<chrono::Utc>,
    pub seed: String,
    pub limit: i64,
    pub model_sha256: String,
    pub config_sha256: String,
}
pub async fn sample(pool: &PgPool, spec: &SamplingSpec) -> Result<String> {
    ensure!(
        (1..=1000).contains(&spec.limit)
            && !spec.source_ids.is_empty()
            && spec.source_ids.len() <= 32
            && spec.excluded_body_sha256.len() <= 1000,
        "invalid sampling bounds"
    );
    ensure!(
        spec.label.len() <= 128
            && spec.seed.len() <= 128
            && spec
                .source_ids
                .iter()
                .chain(&spec.heldout_sources)
                .chain(&spec.previously_evaluated_sources)
                .all(|s| !s.is_empty() && s.len() <= 96)
            && spec
                .excluded_body_sha256
                .iter()
                .all(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())),
        "invalid sampling metadata"
    );
    ensure!(
        spec.model_sha256.len() == 64
            && spec.config_sha256.len() == 64
            && !spec.license_review.trim().is_empty()
            && spec.license_review.len() <= 2000
            && spec.reviewed_at <= chrono::Utc::now(),
        "sampling freeze and dated rights review required"
    );
    ensure!(
        ["preserved_public", "synthetic_workflow_test"].contains(&spec.origin.as_str())
            && spec
                .heldout_sources
                .iter()
                .all(|s| spec.source_ids.contains(s)),
        "invalid sampling partition/origin"
    );
    let id = stable_id("evaluation-corpus", &(1, spec))?;
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO evaluation_corpora(id,label,protocol,model_sha256,config_sha256,origin) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING").bind(&id).bind(&spec.label).bind(json!(spec)).bind(&spec.model_sha256).bind(&spec.config_sha256).bind(&spec.origin).execute(&mut *tx).await?;
    let existing: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM evaluation_samples WHERE corpus_id=$1")
            .bind(&id)
            .fetch_one(&mut *tx)
            .await?;
    if existing > 0 {
        tx.commit().await?;
        return Ok(id);
    }
    let rows:Vec<(Uuid,Uuid,String,String,String)>=sqlx::query_as("SELECT DISTINCT ON (encode(sha256(convert_to(d.body,'UTF8')),'hex')) e.id,d.id,r.source_id,d.content_sha256,encode(sha256(convert_to(d.body,'UTF8')),'hex') FROM document_evidence e JOIN documents d ON d.id=e.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE r.source_id=ANY($1) AND r.state='succeeded' AND (r.source_snapshot->'policy'->>'public_access')::boolean AND r.source_snapshot->'policy'->>'reviewed_at' IS NOT NULL AND NOT (encode(sha256(convert_to(d.body,'UTF8')),'hex')=ANY($2)) ORDER BY encode(sha256(convert_to(d.body,'UTF8')),'hex'),r.source_id,e.id LIMIT 10000").bind(&spec.source_ids).bind(&spec.excluded_body_sha256).fetch_all(&mut *tx).await?;
    let mut rows = rows;
    rows.sort_by_key(|r| sha256(format!("{}:{}", spec.seed, r.4).as_bytes()));
    for (e, d, source, content, body) in rows.into_iter().take(spec.limit as usize) {
        let sample = stable_id("evaluation-sample", &(&id, &body))?;
        sqlx::query("INSERT INTO evaluation_samples(id,corpus_id,evidence_id,document_id,source_id,content_sha256,body_sha256,partition,strata) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)").bind(sample).bind(&id).bind(e).bind(d).bind(&source).bind(content).bind(body).bind(if spec.heldout_sources.contains(&source){"heldout"}else{"development"}).bind(json!({"unseen_source_in_prior_evaluation":!spec.previously_evaluated_sources.contains(&source),"sampling":"whole document grouped by body hash, source-level partitions","label_status":"unannotated"})).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(id)
}

pub async fn predict(
    pool: &PgPool,
    corpus: &str,
    base: &semantic::Config,
    mode: Mode,
    baseline: bool,
) -> Result<Value> {
    let (expected_kernel, expected_config): (String, String) =
        sqlx::query_as("SELECT model_sha256,config_sha256 FROM evaluation_corpora WHERE id=$1")
            .bind(corpus)
            .fetch_one(pool)
            .await?;
    ensure!(
        expected_kernel == semantic_general::kernel_fingerprint()
            && expected_config == base.fingerprint()?,
        "frozen kernel/config mismatch; create a new corpus revision"
    );
    let rows:Vec<(String,String,String,String)>=sqlx::query_as("SELECT s.id,d.title,d.body,s.source_id FROM evaluation_samples s JOIN documents d ON d.id=s.document_id WHERE s.corpus_id=$1 ORDER BY s.id LIMIT 1000").bind(corpus).fetch_all(pool).await?;
    let mut succeeded = 0;
    let mut failed = 0;
    for (sample, title, body, source) in rows {
        let config = if baseline {
            base.clone()
        } else {
            semantic_general::prepare_config(&title, &body, base, mode)?
        };
        let model: &dyn SemanticExtractor = if baseline {
            &semantic::extract::RuleExtractor
        } else {
            &GeneralExtractor { mode }
        };
        let (method, version) = model.identity();
        let hash = config.fingerprint()?;
        let id = stable_id(
            "evaluation-prediction",
            &(&sample, method, version, mode.name(), &hash),
        )?;
        // Production private addresses are not enabled. These are preserved text, no network requests.
        let result = model.extract(&title, &body, &source, false, &config);
        let (output, error) = match result {
            Ok(v) => {
                succeeded += 1;
                let mut value = json!(v);
                value["evaluation_configuration"] = json!(config);
                value["evaluation_kernel_sha256"] = json!(semantic_general::kernel_fingerprint());
                (Some(value), None)
            }
            Err(_) => {
                failed += 1;
                (None, Some("semantic_validation_failed"))
            }
        };
        sqlx::query("INSERT INTO evaluation_predictions(id,sample_id,method,version,ablation,config_sha256,output,error_code) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING").bind(id).bind(sample).bind(method).bind(version).bind(mode.name()).bind(hash).bind(output).bind(error).execute(pool).await?;
    }
    Ok(json!({"succeeded":succeeded,"failed":failed,"automatic_promotion":false}))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reviewer {
    pub id: String,
    pub kind: String,
    pub independent_of_implementation: bool,
    pub attestation_reference: String,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Review {
    Reviewer(Reviewer),
    Annotation {
        sample_id: String,
        reviewer_id: String,
        labels: Labels,
        supersedes: Option<String>,
    },
    Adjudication(Adjudication),
}
pub async fn review(pool: &PgPool, input: &Review) -> Result<Value> {
    match input {
        Review::Reviewer(v) => {
            register_reviewer(pool, v).await?;
            Ok(
                json!({"reviewer_id":v.id,"identity":"operator declaration, not verified human identity"}),
            )
        }
        Review::Annotation {
            sample_id,
            reviewer_id,
            labels,
            supersedes,
        } => Ok(
            json!({"annotation_id":annotate(pool,sample_id,reviewer_id,labels,supersedes.as_deref()).await?}),
        ),
        Review::Adjudication(v) => Ok(
            json!({"adjudication_id":adjudicate(pool,v).await?,"human_verification":"external attestation requires independent audit"}),
        ),
    }
}
pub async fn register_reviewer(pool: &PgPool, v: &Reviewer) -> Result<()> {
    ensure!(
        !v.id.is_empty()
            && v.id.len() <= 128
            && ["assistant", "model", "human_claimed"].contains(&v.kind.as_str())
            && !v.attestation_reference.trim().is_empty()
            && v.attestation_reference.len() <= 2000,
        "invalid opaque reviewer attestation"
    );
    sqlx::query("INSERT INTO evaluation_reviewers(id,kind,independent_of_implementation,attestation_reference) VALUES($1,$2,$3,$4)").bind(&v.id).bind(&v.kind).bind(v.independent_of_implementation).bind(&v.attestation_reference).execute(pool).await?;
    Ok(())
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Labels {
    pub anchors: Vec<semantic::Span>,
    pub entity_mentions: Vec<Value>,
    pub claims: Vec<Value>,
    pub notes: String,
}
impl Labels {
    fn validate(&self, title: &str, body: &str) -> Result<()> {
        ensure!(
            self.anchors.len() <= 256
                && self.entity_mentions.len() <= 128
                && self.claims.len() <= 128
                && serde_json::to_vec(self)?.len() <= 256 * 1024,
            "annotation exceeds bounds"
        );
        for anchor in &self.anchors {
            anchor.validate(title, body)?;
        }
        for label in self.entity_mentions.iter().chain(&self.claims) {
            ensure!(
                label.is_object()
                    && label["anchor"]
                        .as_u64()
                        .is_some_and(|n| (n as usize) < self.anchors.len()),
                "annotation label requires an exact evidence anchor index"
            );
        }
        for label in &self.entity_mentions {
            ensure!(
                label["category"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && s.len() <= 64),
                "mention category required"
            );
            if !label["identity"].is_null() {
                let _: crate::knowledge::Identifier =
                    serde_json::from_value(label["identity"].clone())?;
            }
        }
        for label in &self.claims {
            ensure!(
                label["subject"]
                    .as_u64()
                    .is_some_and(|n| (n as usize) < self.entity_mentions.len())
                    && label["polarity"].is_boolean()
                    && label["predicate"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && s.len() <= 128),
                "claim term/polarity/predicate required"
            );
            ensure!(
                label["modality_stack"]
                    .as_array()
                    .is_some_and(|m| !m.is_empty()
                        && m.len() <= 3
                        && m.iter().all(|v| matches!(
                            v.as_str(),
                            Some(
                                "asserted"
                                    | "intention"
                                    | "possibility"
                                    | "denial"
                                    | "rumor"
                                    | "quotation"
                            )
                        ))),
                "claim modality required"
            );
            for term in ["object", "attribution"] {
                ensure!(
                    label[term].is_null()
                        || label[term]
                            .as_u64()
                            .is_some_and(|n| (n as usize) < self.entity_mentions.len()),
                    "claim reference outside annotation"
                );
            }
        }
        Ok(())
    }
}
pub async fn annotate(
    pool: &PgPool,
    sample: &str,
    reviewer: &str,
    labels: &Labels,
    previous: Option<&str>,
) -> Result<String> {
    let(title,body):(String,String)=sqlx::query_as("SELECT d.title,d.body FROM evaluation_samples s JOIN documents d ON d.id=s.document_id WHERE s.id=$1").bind(sample).fetch_one(pool).await?;
    labels.validate(&title, &body)?;
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(current_schema()||':annotation:'||$1||':'||$2,0))").bind(sample).bind(reviewer).execute(&mut *tx).await?;
    let prior:Option<String>=sqlx::query_scalar("SELECT id FROM evaluation_annotations WHERE sample_id=$1 AND reviewer_id=$2 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(sample).bind(reviewer).fetch_optional(&mut *tx).await?;
    let id = stable_id(
        "evaluation-annotation",
        &(sample, reviewer, labels, previous),
    )?;
    if prior.as_deref() == Some(&id) {
        tx.commit().await?;
        return Ok(id);
    }
    ensure!(prior.as_deref() == previous, "stale annotation version");
    sqlx::query("INSERT INTO evaluation_annotations(id,sample_id,reviewer_id,labels,labels_sha256,supersedes) VALUES($1,$2,$3,$4,$5,$6)").bind(&id).bind(sample).bind(reviewer).bind(json!(labels)).bind(sha256(&serde_json::to_vec(labels)?)).bind(previous).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(id)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Adjudication {
    pub sample_id: String,
    pub left_annotation: String,
    pub right_annotation: String,
    pub adjudicator: String,
    pub selected_labels: Labels,
    pub basis: String,
    pub external_human_attestation: String,
    pub supersedes: Option<String>,
}
pub async fn adjudicate(pool: &PgPool, v: &Adjudication) -> Result<String> {
    ensure!(
        v.left_annotation != v.right_annotation
            && !v.basis.trim().is_empty()
            && v.basis.len() <= 2000
            && !v.external_human_attestation.trim().is_empty()
            && v.external_human_attestation.len() <= 2000,
        "independent external adjudication basis required"
    );
    let mut tx = pool.begin().await?;
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(current_schema()||':adjudication:'||$1,0))",
    )
    .bind(&v.sample_id)
    .execute(&mut *tx)
    .await?;
    let reviewers:Vec<String>=sqlx::query_scalar("SELECT DISTINCT a.reviewer_id FROM evaluation_annotations a JOIN evaluation_reviewers r ON r.id=a.reviewer_id WHERE a.id=ANY($1) AND a.sample_id=$2 AND r.kind='human_claimed' AND r.independent_of_implementation AND NOT EXISTS(SELECT 1 FROM evaluation_annotations newer WHERE newer.supersedes=a.id)").bind(&[&v.left_annotation,&v.right_annotation][..]).bind(&v.sample_id).fetch_all(&mut *tx).await?;
    let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM evaluation_reviewers WHERE id=$1 AND kind='human_claimed' AND independent_of_implementation)").bind(&v.adjudicator).fetch_one(&mut *tx).await?;
    ensure!(
        reviewers.len() == 2 && valid && !reviewers.contains(&v.adjudicator),
        "two independent declared-human annotations and distinct adjudicator required"
    );
    let(title,body):(String,String)=sqlx::query_as("SELECT d.title,d.body FROM evaluation_samples s JOIN documents d ON d.id=s.document_id WHERE s.id=$1").bind(&v.sample_id).fetch_one(&mut *tx).await?;
    v.selected_labels.validate(&title, &body)?;
    let prior:Option<String>=sqlx::query_scalar("SELECT id FROM evaluation_adjudications WHERE sample_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(&v.sample_id).fetch_optional(&mut *tx).await?;
    let id = stable_id("evaluation-adjudication", &(1, v))?;
    if prior.as_deref() == Some(&id) {
        tx.commit().await?;
        return Ok(id);
    }
    ensure!(prior == v.supersedes, "stale adjudication");
    sqlx::query("INSERT INTO evaluation_adjudications(id,sample_id,left_annotation,right_annotation,adjudicator,selected_labels,basis,external_human_attestation,supersedes) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)").bind(&id).bind(&v.sample_id).bind(&v.left_annotation).bind(&v.right_annotation).bind(&v.adjudicator).bind(json!(v.selected_labels)).bind(&v.basis).bind(&v.external_human_attestation).bind(&v.supersedes).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(id)
}
pub async fn summary(pool: &PgPool, corpus: &str) -> Result<Value> {
    let value:Value=sqlx::query_scalar("SELECT jsonb_build_object('samples',(SELECT COUNT(*) FROM evaluation_samples WHERE corpus_id=$1),'predictions',(SELECT COUNT(*) FROM evaluation_predictions p JOIN evaluation_samples s ON s.id=p.sample_id WHERE s.corpus_id=$1),'prediction_failures',(SELECT COUNT(*) FROM evaluation_predictions p JOIN evaluation_samples s ON s.id=p.sample_id WHERE s.corpus_id=$1 AND error_code IS NOT NULL),'annotations',(SELECT COUNT(*) FROM evaluation_annotations a JOIN evaluation_samples s ON s.id=a.sample_id WHERE s.corpus_id=$1),'externally_attested_adjudications',(SELECT COUNT(*) FROM evaluation_adjudications a JOIN evaluation_samples s ON s.id=a.sample_id WHERE s.corpus_id=$1),'strata',(SELECT COALESCE(jsonb_agg(to_jsonb(x)),'[]') FROM (SELECT source_id,partition,strata,COUNT(*) samples FROM evaluation_samples WHERE corpus_id=$1 GROUP BY source_id,partition,strata) x))").bind(corpus).fetch_one(pool).await?;
    Ok(
        json!({"corpus_id":corpus,"counts":value,"independent_ground_truth":"requires external human attestation and audit; database reviewer claims alone do not establish human identity","precision":null,"recall":null,"f1":null,"gate_a":"INCONCLUSIVE","automatic_identity_promotion_enabled":false}),
    )
}
pub async fn export(pool: &PgPool, corpus: &str, material: bool) -> Result<Value> {
    export_package(pool, corpus, material, false).await
}
pub async fn export_package(
    pool: &PgPool,
    corpus: &str,
    material: bool,
    unblind: bool,
) -> Result<Value> {
    let rows:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(s)||jsonb_build_object('title',CASE WHEN $2 THEN d.title ELSE NULL END,'body',CASE WHEN $2 THEN d.body ELSE NULL END,'published_at',e.reported_published_at,'observed_at',e.observed_at,'source_url',r.source_snapshot->>'url','reported_url',e.reported_url,'predictions',CASE WHEN $3 THEN COALESCE((SELECT jsonb_agg(to_jsonb(p)) FROM evaluation_predictions p WHERE p.sample_id=s.id),'[]') ELSE '[]'::jsonb END,'annotations',CASE WHEN $3 THEN COALESCE((SELECT jsonb_agg(to_jsonb(a)) FROM evaluation_annotations a JOIN evaluation_reviewers v ON v.id=a.reviewer_id WHERE a.sample_id=s.id),'[]') ELSE '[]'::jsonb END) FROM evaluation_samples s JOIN documents d ON d.id=s.document_id JOIN document_evidence e ON e.id=s.evidence_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE s.corpus_id=$1 ORDER BY s.id LIMIT 1000").bind(corpus).bind(material).bind(unblind).fetch_all(pool).await?;
    Ok(
        json!({"summary":summary(pool,corpus).await?,"samples":rows,"material_included":material,"blind_annotation_package":!unblind,"human_verified_labels_claimed":false}),
    )
}
