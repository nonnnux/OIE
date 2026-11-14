use super::*;
use crate::normalize::sha256;
use crate::{
    knowledge::{EntityResolver, IdentifierResolver, MentionSpec, Resolution},
    projection::GraphBatch,
};
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::BTreeSet;
use uuid::Uuid;

async fn begin(pool: &PgPool) -> Result<Transaction<'_, Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "SELECT set_config('TimeZone','UTC',true),set_config('statement_timeout','15000',true)",
    )
    .execute(&mut *tx)
    .await?;
    Ok(tx)
}
async fn lock(tx: &mut Transaction<'_, Postgres>, key: &str) -> Result<()> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(current_schema()||':semantic:'||$1,0))",
    )
    .bind(key)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
fn basis(text: &str) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= 2000 && !text.contains('\0'),
        "bounded nonempty review basis required"
    );
    Ok(())
}
async fn audit(tx: &mut Transaction<'_, Postgres>, action: &str, details: Value) -> Result<()> {
    if let Some(id) = details
        .get("review_id")
        .or_else(|| {
            if action == "semantic_interpretation" {
                details.get("run_id")
            } else {
                None
            }
        })
        .and_then(Value::as_str)
    {
        publication_intent(tx, id, action).await?;
    }
    sqlx::query("INSERT INTO audit_events(id,actor,action,details) VALUES($1,current_user,$2,$3)")
        .bind(Uuid::new_v4())
        .bind(action)
        .bind(details)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
async fn publication_intent(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    kind: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO semantic_publications(id,kind) VALUES($1,$2) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(kind)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
async fn confirm_id(pool: &PgPool, id: &str) -> Result<()> {
    sqlx::query("UPDATE semantic_publications SET confirmed_at=clock_timestamp() WHERE id=$1 AND confirmed_at IS NULL").bind(id).execute(pool).await?;
    Ok(())
}
pub async fn confirm_pending(pool: &PgPool, limit: i64) -> Result<u64> {
    ensure!(
        (1..=1000).contains(&limit),
        "publication batch must be 1..1000"
    );
    Ok(sqlx::query("UPDATE semantic_publications p SET confirmed_at=clock_timestamp() WHERE p.id IN(SELECT q.id FROM semantic_publications q WHERE q.confirmed_at IS NULL ORDER BY EXISTS(SELECT 1 FROM graph_outbox o WHERE o.object_key=q.id AND o.kind='semantic') DESC,q.id FOR UPDATE SKIP LOCKED LIMIT $1)").bind(limit).execute(pool).await?.rows_affected())
}
pub(crate) fn synthetic(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| {
            h == "localhost"
                || h.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

pub async fn interpret(
    pool: &PgPool,
    evidence: Uuid,
    config: &Config,
    backend: &dyn SemanticExtractor,
    supersedes: Option<&str>,
    reason: &str,
) -> Result<String> {
    config.validate()?;
    let mut tx = begin(pool).await?;
    let(doc,title,body,hash,source,url,item):(Uuid,String,String,String,String,String,Option<String>)=sqlx::query_as("SELECT d.id,d.title,d.body,d.content_sha256,r.source_id,r.source_snapshot->>'url',e.source_item_key FROM document_evidence e JOIN documents d ON d.id=e.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.id=$1 AND r.state='succeeded'").bind(evidence).fetch_one(&mut *tx).await?;
    ensure!(
        sha256(&serde_json::to_vec(&(1, &title, &body))?) == hash,
        "document fingerprint mismatch; preserve and investigate"
    );
    let local = synthetic(&url);
    for entity in &config.entities {
        super::resolve::entity_key(entity, local)?;
    }
    let output = backend.extract(&title, &body, &source, local, config)?;
    output.validate(&title, &body)?;
    for candidate in &output.candidates {
        let entity = config
            .entities
            .iter()
            .find(|e| {
                e.identifier
                    .as_ref()
                    .zip(candidate.identifier.as_ref())
                    .is_some_and(|(a, b)| a.namespace == b.namespace && a.value == b.value)
                    || (e.identifier.is_none()
                        && candidate.identifier.is_none()
                        && super::resolve::entity_key(e, local)
                            .is_ok_and(|key| key == candidate.entity_key))
            })
            .ok_or_else(|| {
                anyhow::anyhow!("extractor proposed an unregistered catalog identity")
            })?;
        ensure!(
            candidate.entity_key == super::resolve::entity_key(entity, local)?
                && candidate.category == entity.category
                && matches!(
                    candidate.state.as_str(),
                    "candidate" | "ambiguous" | "rejected" | "requires_review"
                ),
            "candidate identity/state mismatch"
        );
    }
    ensure!(
        matches!(
            reason,
            "initial" | "extractor_revision" | "source_correction"
        ) && supersedes.is_none() == (reason == "initial"),
        "explicit interpretation revision reason required"
    );
    let (method, version) = backend.identity();
    ensure!(
        !method.is_empty() && method.len() <= 128 && !version.is_empty() && version.len() <= 128,
        "bounded extractor identity/version required"
    );
    let config_hash = config.fingerprint()?;
    if let Some(previous) = supersedes {
        let(old_doc,old_source,old_item,old_config,old_version):(Uuid,String,Option<String>,String,String)=sqlx::query_as("SELECT s.document_id,r.source_id,e.source_item_key,s.config_sha256,s.extractor_version FROM semantic_runs s JOIN document_evidence e ON e.id=s.evidence_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE s.id=$1").bind(previous).fetch_one(&mut *tx).await?;
        if reason == "extractor_revision" {
            ensure!(
                old_doc == doc && (old_config != config_hash || old_version != version),
                "extractor revisions require the same content and a changed extractor/config revision"
            );
        } else {
            ensure!(
                old_source == source && old_item.is_some() && old_item == item && old_doc != doc,
                "source corrections require changed content from the same source item"
            );
        }
    }
    let id = stable_id(
        "semantic-run",
        &(
            SCHEMA_VERSION,
            evidence,
            &hash,
            method,
            version,
            &config_hash,
            supersedes,
            reason,
        ),
    )?;
    let output = serde_json::to_value(&output)?;
    let output_hash = sha256(&serde_json::to_vec(&output)?);
    sqlx::query("INSERT INTO semantic_runs(id,evidence_id,document_id,input_sha256,config_sha256,extractor_id,extractor_version,schema_version,config,output,output_sha256,supersedes,revision_reason,recorded_at,available_at) SELECT $1,$2,$3,$4,$5,$6,$7,1,$8,$9,$10,$11,$12,statement_timestamp(),GREATEST(statement_timestamp(),r.finished_at,e.observed_at,d.first_ingested_at) FROM document_evidence e JOIN documents d ON d.id=e.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.id=$2 ON CONFLICT DO NOTHING")
        .bind(&id).bind(evidence).bind(doc).bind(&hash).bind(config_hash).bind(method).bind(version).bind(serde_json::to_value(config)?).bind(&output).bind(&output_hash).bind(supersedes).bind(reason).execute(&mut *tx).await?;
    let stored: String = sqlx::query_scalar("SELECT output_sha256 FROM semantic_runs WHERE id=$1")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    ensure!(
        stored == output_hash,
        "extractor output changed without a version/config change"
    );
    let parsed: Interpretation = serde_json::from_value(output)?;
    for mention in &parsed.mentions {
        insert_object(
            &mut tx,
            &id,
            &mention.local_id,
            "mention",
            (None, None, None),
            serde_json::to_value(mention)?,
        )
        .await?;
    }
    for candidate in &parsed.candidates {
        let mut payload = serde_json::to_value(candidate)?;
        let parent = Interpretation::object_id(&id, &candidate.mention_id)?;
        payload["mention_id"] = json!(parent);
        insert_object(
            &mut tx,
            &id,
            &candidate.local_id,
            "candidate",
            (Some(&parent), None, None),
            payload,
        )
        .await?;
    }
    for claim in &parsed.claims {
        let mut payload = serde_json::to_value(claim)?;
        let subject = Interpretation::object_id(&id, &claim.subject)?;
        let object = claim
            .object
            .as_ref()
            .map(|v| Interpretation::object_id(&id, v))
            .transpose()?;
        payload["subject"] = json!(subject);
        payload["object"] = json!(object);
        payload["attribution"] = json!(
            claim
                .attribution
                .as_ref()
                .map(|v| Interpretation::object_id(&id, v))
                .transpose()?
        );
        payload["subject_key"] = json!(super::resolve::proposed_key(&parsed, &claim.subject));
        payload["object_key"] = json!(
            claim
                .object
                .as_ref()
                .and_then(|o| super::resolve::proposed_key(&parsed, o))
        );
        insert_object(
            &mut tx,
            &id,
            &claim.local_id,
            "claim",
            (None, Some(&subject), object.as_deref()),
            payload,
        )
        .await?;
    }
    audit(&mut tx,"semantic_interpretation",json!({"run_id":id,"mentions":parsed.mentions.len(),"claims":parsed.claims.len(),"automatic_promotion":false})).await?;
    tx.commit().await?;
    confirm_id(pool, &id).await?;
    Ok(id)
}
async fn insert_object(
    tx: &mut Transaction<'_, Postgres>,
    run: &str,
    local: &str,
    kind: &str,
    links: (Option<&str>, Option<&str>, Option<&str>),
    payload: Value,
) -> Result<()> {
    let (parent, subject, object) = links;
    let id = Interpretation::object_id(run, local)?;
    let hash = sha256(&serde_json::to_vec(&payload)?);
    sqlx::query("INSERT INTO semantic_objects(id,run_id,local_id,kind,parent_id,subject_id,object_id,payload,payload_sha256) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING")
        .bind(id).bind(run).bind(local).bind(kind).bind(parent).bind(subject).bind(object).bind(payload).bind(hash).execute(&mut **tx).await?;
    Ok(())
}

fn known(value: &Value, key: &str) -> Result<i64> {
    Ok(DateTime::parse_from_rfc3339(
        value[key]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("missing semantic recording boundary"))?,
    )?
    .timestamp_micros())
}
async fn base(
    tx: &mut Transaction<'_, Postgres>,
    batch: &mut GraphBatch,
    evidence: Uuid,
) -> Result<()> {
    let snapshot: Value = sqlx::query_scalar("SELECT oie_evidence_snapshot($1)")
        .bind(evidence)
        .fetch_one(&mut **tx)
        .await?;
    batch.base(&snapshot)?;
    Ok(())
}
async fn run_graph(
    tx: &mut Transaction<'_, Postgres>,
    batch: &mut GraphBatch,
    run: &str,
) -> Result<bool> {
    let data:Value=sqlx::query_scalar("SELECT (to_jsonb(s)-'output'-'config')||jsonb_build_object('first_approved_at',(SELECT MIN(v.recorded_at) FROM semantic_reviews v WHERE v.run_id=s.id AND v.decision='approved'),'first_approved_id',(SELECT v.id FROM semantic_reviews v WHERE v.run_id=s.id AND v.decision='approved' ORDER BY v.recorded_at,v.id LIMIT 1)) FROM semantic_runs s WHERE s.id=$1").bind(run).fetch_one(&mut **tx).await?;
    if data["first_approved_at"].is_null() {
        return Ok(false);
    }
    let at = known(&data, "first_approved_at")?.max(known(&data, "available_at")?);
    let evidence = Uuid::parse_str(data["evidence_id"].as_str().unwrap())?;
    base(tx, batch, evidence).await?;
    batch.node(run.into(), "SemanticInterpretation", at, data.clone())?;
    let proof = json!({"evidence_id":evidence,"semantic_schema_version":SCHEMA_VERSION,"interpretation_status":"reviewed_interpretation_not_verified_truth"});
    batch.edge(
        "DERIVED_FROM",
        run,
        &format!("document:{}", data["document_id"].as_str().unwrap()),
        at,
        proof.clone(),
    )?;
    let objects: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(o) FROM semantic_objects o WHERE run_id=$1 ORDER BY id",
    )
    .bind(run)
    .fetch_all(&mut **tx)
    .await?;
    for object in &objects {
        let id = object["id"].as_str().unwrap();
        let kind = match object["kind"].as_str() {
            Some("mention") => "SemanticMention",
            Some("candidate") => "EntityCandidate",
            Some("claim") => "SemanticClaim",
            _ => anyhow::bail!("unknown semantic object"),
        };
        batch.node(id.into(), kind, at, object.clone())?;
        batch.edge("EXTRACTED_BY", id, run, at, proof.clone())?;
        let mut support = proof.clone();
        support["span"] = object["payload"]["span"].clone();
        if object["kind"] == "candidate" {
            support["mention_id"] = object["parent_id"].clone();
            support["identity_span"] = object["payload"]["identity_span"].clone();
        }
        batch.edge(
            "SUPPORTED_BY",
            id,
            &format!("evidence:{evidence}"),
            at,
            support,
        )?;
    }
    for object in &objects {
        let id = object["id"].as_str().unwrap();
        for (field, role) in [
            ("parent_id", "candidate_mention"),
            ("subject_id", "subject"),
            ("object_id", "object"),
        ] {
            if let Some(target) = object[field].as_str() {
                let mut p = proof.clone();
                p["role"] = json!(role);
                batch.edge("REFERS_TO", id, target, at, p)?;
            }
        }
        if object["kind"] == "claim" {
            let revision:String=sqlx::query_scalar("SELECT r.source_revision_id::text FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.id=$1").bind(evidence).fetch_one(&mut **tx).await?;
            batch.edge(
                "ASSERTED_BY",
                id,
                &format!("revision:{revision}"),
                at,
                proof.clone(),
            )?;
        }
    }
    Ok(true)
}
async fn entity_graph(
    tx: &mut Transaction<'_, Postgres>,
    batch: &mut GraphBatch,
    id: &str,
) -> Result<String> {
    let mut row: Value =
        sqlx::query_scalar("SELECT to_jsonb(e) FROM knowledge_entities e WHERE id=$1")
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
    let first:String=sqlx::query_scalar("SELECT id FROM(SELECT id,recorded_at FROM semantic_resolutions WHERE entity_id=$1 UNION ALL SELECT id,recorded_at FROM semantic_identity_reviews WHERE left_entity=$1 OR right_entity=$1) v ORDER BY recorded_at,id LIMIT 1").bind(id).fetch_one(&mut **tx).await?;
    row["first_review_id"] = json!(first);
    let evidence = Uuid::parse_str(row["evidence_id"].as_str().unwrap())?;
    base(tx, batch, evidence).await?;
    let graph_id = format!("semantic-entity:{id}");
    let at = known(&row, "recorded_at")?;
    batch.node(graph_id.clone(), "ResolvedSemanticEntity", at, row)?;
    batch.edge("SUPPORTED_BY",&graph_id,&format!("evidence:{evidence}"),at,json!({"evidence_id":evidence,"entity_id":id,"basis":"operator_reviewed_identifier_assertion"}))?;
    Ok(graph_id)
}
async fn enqueue(tx: &mut Transaction<'_, Postgres>, key: &str, batch: &GraphBatch) -> Result<()> {
    ensure!(
        batch.bounded()?,
        "semantic projection exceeds bounded batch; split the reviewed input"
    );
    let mut visibility = std::collections::BTreeMap::<String, Vec<String>>::new();
    for n in batch.nodes.values() {
        let keys = match n.kind.as_str() {
            "SemanticInterpretation" => vec![
                n.id.clone(),
                n.properties["first_approved_id"].as_str().unwrap().into(),
            ],
            "SemanticMention" | "EntityCandidate" | "SemanticClaim" => {
                let run = n.properties["run_id"].as_str().unwrap();
                vec![
                    run.into(),
                    batch.nodes[run].properties["first_approved_id"]
                        .as_str()
                        .unwrap()
                        .into(),
                ]
            }
            "ResolvedSemanticEntity" => {
                vec![n.properties["first_review_id"].as_str().unwrap().into()]
            }
            "CorrelationCandidate" => vec![
                n.id.clone(),
                n.properties["first_approved_id"].as_str().unwrap().into(),
            ],
            "SemanticReview"
            | "ResolutionReview"
            | "IdentityReview"
            | "SourceDependencyReview"
            | "CorrelationReview"
            | "SemanticVerificationReview" => vec![n.id.clone()],
            _ => vec![],
        };
        if !keys.is_empty() {
            visibility.insert(n.id.clone(), keys);
        }
    }
    let payload = json!({"semantic_schema_version":SCHEMA_VERSION,"batch":batch,"visibility_keys":visibility});
    ensure!(
        serde_json::to_vec(&payload)?.len() <= 4 * 1024 * 1024,
        "semantic outbox envelope exceeds 4 MiB"
    );
    sqlx::query("SELECT oie_enqueue_graph('semantic',$1,$2)")
        .bind(key)
        .bind(payload)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
async fn review_node(
    tx: &mut Transaction<'_, Postgres>,
    batch: &mut GraphBatch,
    row: &Value,
    kind: &str,
    run: &str,
) -> Result<()> {
    let id = row["id"].as_str().unwrap();
    let run_at = batch.nodes.get(run).map(|n| n.known_at_us).unwrap_or(0);
    let at = known(row, "recorded_at")?.max(run_at);
    batch.node(id.into(), kind, at, row.clone())?;
    batch.edge("REVIEWS",id,run,at,json!({"run_id":run,"basis":"explicit_operator_interpretation_review_not_truth_verification"}))?;
    if let Some(previous) = row["supersedes"].as_str() {
        let old: Value =
            sqlx::query_scalar("SELECT to_jsonb(v) FROM semantic_reviews v WHERE id=$1")
                .bind(previous)
                .fetch_one(&mut **tx)
                .await?;
        batch.node(
            previous.into(),
            kind,
            known(&old, "recorded_at")?.max(run_at),
            old,
        )?;
        batch.edge(
            "SUPERSEDES",
            id,
            previous,
            at,
            json!({"run_id":run,"basis":"review_history"}),
        )?;
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunReview {
    pub run_id: String,
    pub decision: String,
    pub basis: String,
    pub supersedes: Option<String>,
}
pub async fn review_run(pool: &PgPool, input: &RunReview) -> Result<String> {
    basis(&input.basis)?;
    ensure!(
        matches!(input.decision.as_str(), "approved" | "rejected"),
        "invalid interpretation review"
    );
    let mut tx = begin(pool).await?;
    lock(&mut tx, &input.run_id).await?;
    sqlx::query("SELECT id FROM semantic_runs WHERE id=$1")
        .bind(&input.run_id)
        .fetch_one(&mut *tx)
        .await?;
    let id = stable_id("semantic-review", &(SCHEMA_VERSION, input))?;
    if sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM semantic_reviews WHERE id=$1)")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?
    {
        tx.commit().await?;
        confirm_id(pool, &id).await?;
        return Ok(id);
    }
    let prior: Option<String> = sqlx::query_scalar(
        "SELECT id FROM semantic_reviews WHERE run_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1",
    )
    .bind(&input.run_id)
    .fetch_optional(&mut *tx)
    .await?;
    ensure!(
        prior == input.supersedes,
        "stale review; explicitly supersede the current decision"
    );
    let row:Value=sqlx::query_scalar("INSERT INTO semantic_reviews(id,run_id,decision,supersedes,basis) VALUES($1,$2,$3,$4,$5) RETURNING to_jsonb(semantic_reviews)").bind(&id).bind(&input.run_id).bind(&input.decision).bind(&input.supersedes).bind(&input.basis).fetch_one(&mut *tx).await?;
    let mut batch = GraphBatch::default();
    if run_graph(&mut tx, &mut batch, &input.run_id).await? {
        review_node(&mut tx, &mut batch, &row, "SemanticReview", &input.run_id).await?;
        enqueue(&mut tx, &id, &batch).await?;
        let resolutions:Vec<String>=sqlx::query_scalar("SELECT v.id FROM semantic_resolutions v JOIN semantic_objects o ON o.id=v.mention_id WHERE o.run_id=$1 ORDER BY v.recorded_at,v.id LIMIT 1001").bind(&input.run_id).fetch_all(&mut *tx).await?;
        ensure!(
            resolutions.len() <= 1000,
            "too many pre-approval decisions; review a smaller interpretation"
        );
        for resolution in resolutions {
            queue_resolution(&mut tx, &resolution).await?;
        }
    }
    audit(
        &mut tx,
        "semantic_run_review",
        json!({"run_id":input.run_id,"review_id":id,"decision":input.decision}),
    )
    .await?;
    tx.commit().await?;
    confirm_id(pool, &id).await?;
    Ok(id)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolutionReview {
    pub mention_id: String,
    pub candidate_id: Option<String>,
    pub decision: String,
    pub basis: String,
    pub supersedes: Option<String>,
}
pub async fn review_resolution(pool: &PgPool, input: &ResolutionReview) -> Result<String> {
    basis(&input.basis)?;
    ensure!(
        matches!(
            input.decision.as_str(),
            "resolved" | "candidate" | "ambiguous" | "rejected" | "requires_review"
        ),
        "invalid resolution review"
    );
    let mut tx = begin(pool).await?;
    lock(&mut tx, &input.mention_id).await?;
    let mention: Value = sqlx::query_scalar(
        "SELECT to_jsonb(o) FROM semantic_objects o WHERE id=$1 AND kind='mention'",
    )
    .bind(&input.mention_id)
    .fetch_one(&mut *tx)
    .await?;
    let id = stable_id("resolution-review", &(SCHEMA_VERSION, input))?;
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM semantic_resolutions WHERE id=$1)",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await?
    {
        tx.commit().await?;
        confirm_id(pool, &id).await?;
        return Ok(id);
    }
    let prior:Option<String>=sqlx::query_scalar("SELECT id FROM semantic_resolutions WHERE mention_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(&input.mention_id).fetch_optional(&mut *tx).await?;
    ensure!(prior == input.supersedes, "stale resolution review");
    let mut target = None;
    publication_intent(&mut tx, &id, "semantic_resolution_review").await?;
    if let Some(candidate) = &input.candidate_id {
        let row:Value=sqlx::query_scalar("SELECT payload FROM semantic_objects WHERE id=$1 AND kind='candidate' AND parent_id=$2").bind(candidate).bind(&input.mention_id).fetch_one(&mut *tx).await?;
        if input.decision == "resolved" {
            ensure!(
                row["state"] != "rejected",
                "rejected context requires a new interpretation, not silent promotion"
            );
            let(evidence,url):(Uuid,String)=sqlx::query_as("SELECT s.evidence_id,r.source_snapshot->>'url' FROM semantic_runs s JOIN document_evidence e ON e.id=s.evidence_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE s.id=$1").bind(mention["run_id"].as_str().unwrap()).fetch_one(&mut *tx).await?;
            let identifier: Identifier = serde_json::from_value(row["identifier"].clone())?;
            let spec = MentionSpec {
                text: mention["payload"]["span"]["text"].as_str().unwrap().into(),
                category: row["category"].as_str().unwrap().into(),
                language: None,
                identifier: Some(identifier.clone()),
                candidates: vec![],
            };
            let Resolution::IdentifierAssertion(key) =
                IdentifierResolver.resolve(&spec, synthetic(&url))?
            else {
                anyhow::bail!("identifier assertion required");
            };
            ensure!(row["entity_key"] == key, "candidate identity mismatch");
            let created=sqlx::query("INSERT INTO knowledge_entities(id,namespace,external_id,category,canonical_name,evidence_id) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING").bind(&key).bind(identifier.namespace).bind(identifier.value).bind(&spec.category).bind(&spec.text).bind(evidence).execute(&mut *tx).await?;
            if created.rows_affected() == 1 {
                sqlx::query(
                    "INSERT INTO semantic_entity_origins(entity_id,review_id) VALUES($1,$2)",
                )
                .bind(&key)
                .bind(&id)
                .execute(&mut *tx)
                .await?;
            }
            let category: String =
                sqlx::query_scalar("SELECT category FROM knowledge_entities WHERE id=$1")
                    .bind(&key)
                    .fetch_one(&mut *tx)
                    .await?;
            ensure!(
                category == spec.category,
                "identifier category conflict requires explicit review"
            );
            target = Some(key);
        }
    } else {
        ensure!(
            input.decision != "resolved",
            "resolved decisions require a particular evidence-backed candidate"
        );
    }
    sqlx::query("INSERT INTO semantic_resolutions(id,mention_id,candidate_id,entity_id,decision,supersedes,basis) VALUES($1,$2,$3,$4,$5,$6,$7)").bind(&id).bind(&input.mention_id).bind(&input.candidate_id).bind(target).bind(&input.decision).bind(&input.supersedes).bind(&input.basis).execute(&mut *tx).await?;
    queue_resolution(&mut tx, &id).await?;
    audit(
        &mut tx,
        "semantic_resolution_review",
        json!({"review_id":id,"mention_id":input.mention_id,"automatic":false}),
    )
    .await?;
    tx.commit().await?;
    confirm_id(pool, &id).await?;
    Ok(id)
}
async fn queue_resolution(tx: &mut Transaction<'_, Postgres>, id: &str) -> Result<()> {
    let row:Value=sqlx::query_scalar("SELECT to_jsonb(v)||jsonb_build_object('run_id',o.run_id) FROM semantic_resolutions v JOIN semantic_objects o ON o.id=v.mention_id WHERE v.id=$1").bind(id).fetch_one(&mut **tx).await?;
    let run = row["run_id"].as_str().unwrap();
    let mut batch = GraphBatch::default();
    if !run_graph(tx, &mut batch, run).await? {
        return Ok(());
    }
    let at = known(&row, "recorded_at")?.max(batch.nodes[run].known_at_us);
    batch.node(id.into(), "ResolutionReview", at, row.clone())?;
    let proof = json!({"run_id":run,"mention_id":row["mention_id"],"decision":row["decision"],"basis":"explicit_operator_identity_decision"});
    batch.edge(
        "REVIEWS",
        id,
        row["mention_id"].as_str().unwrap(),
        at,
        proof.clone(),
    )?;
    if let Some(candidate) = row["candidate_id"].as_str() {
        batch.edge("REFERS_TO", id, candidate, at, proof.clone())?;
    }
    if let Some(entity) = row["entity_id"].as_str() {
        let graph_entity = entity_graph(tx, &mut batch, entity).await?;
        batch.edge("RESOLVES_TO", id, &graph_entity, at, proof)?;
    }
    if let Some(previous) = row["supersedes"].as_str() {
        let old:Value=sqlx::query_scalar("SELECT to_jsonb(v)||jsonb_build_object('run_id',o.run_id) FROM semantic_resolutions v JOIN semantic_objects o ON o.id=v.mention_id WHERE v.id=$1").bind(previous).fetch_one(&mut **tx).await?;
        batch.node(
            previous.into(),
            "ResolutionReview",
            known(&old, "recorded_at")?.max(batch.nodes[run].known_at_us),
            old,
        )?;
        batch.edge(
            "SUPERSEDES",
            id,
            previous,
            at,
            json!({"mention_id":row["mention_id"],"basis":"resolution_decision_history"}),
        )?;
    }
    enqueue(tx, id, &batch).await
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityReview {
    pub left_entity: String,
    pub right_entity: String,
    pub action: String,
    pub evidence_ids: Vec<Uuid>,
    pub basis: String,
    pub supersedes: Option<String>,
}
pub async fn review_identity(pool: &PgPool, input: &IdentityReview) -> Result<String> {
    basis(&input.basis)?;
    ensure!(
        matches!(input.action.as_str(), "merge" | "undo")
            && input.left_entity != input.right_entity
            && !input.evidence_ids.is_empty()
            && input.evidence_ids.len() <= 16,
        "invalid identity review"
    );
    let mut tx = begin(pool).await?;
    lock(&mut tx, "identity-decisions").await?;
    let mut entities = [input.left_entity.clone(), input.right_entity.clone()];
    entities.sort();
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id,category FROM knowledge_entities WHERE id=ANY($1) ORDER BY id")
            .bind(&entities[..])
            .fetch_all(&mut *tx)
            .await?;
    ensure!(
        rows.len() == 2,
        "identity review requires existing evidence-backed entities"
    );
    ensure!(
        rows.iter()
            .all(|(_, category)| !category.to_lowercase().contains("person")),
        "person identity merges are outside this phase"
    );
    let personal:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM semantic_resolutions v JOIN semantic_objects c ON c.id=v.candidate_id WHERE v.entity_id=ANY($1) AND c.payload->>'public_person'='true')").bind(&entities[..]).fetch_one(&mut *tx).await?;
    ensure!(
        !personal,
        "public-person identities are not merged across sources"
    );
    for evidence in &input.evidence_ids {
        let valid: bool = sqlx::query_scalar("SELECT oie_evidence_snapshot($1) IS NOT NULL")
            .bind(evidence)
            .fetch_one(&mut *tx)
            .await?;
        ensure!(
            valid,
            "identity review evidence must be an observed successful source item"
        );
    }
    let id = stable_id(
        "identity-review",
        &(
            SCHEMA_VERSION,
            &entities,
            &input.action,
            &input.evidence_ids,
            &input.basis,
            &input.supersedes,
        ),
    )?;
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM semantic_identity_reviews WHERE id=$1)",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await?
    {
        tx.commit().await?;
        confirm_id(pool, &id).await?;
        return Ok(id);
    }
    let prior:Option<(String,String)>=sqlx::query_as("SELECT id,action FROM semantic_identity_reviews WHERE left_entity=$1 AND right_entity=$2 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(&entities[0]).bind(&entities[1]).fetch_optional(&mut *tx).await?;
    ensure!(
        prior.as_ref().map(|v| &v.0) == input.supersedes.as_ref(),
        "stale identity review"
    );
    ensure!(
        if input.action == "undo" {
            prior.as_ref().is_some_and(|v| v.1 == "merge")
        } else {
            prior.as_ref().is_none_or(|v| v.1 == "undo")
        },
        "identity merge/undo must alternate explicitly"
    );
    let row:Value=sqlx::query_scalar("INSERT INTO semantic_identity_reviews(id,left_entity,right_entity,action,supersedes,evidence_ids,basis) VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING to_jsonb(semantic_identity_reviews)").bind(&id).bind(&entities[0]).bind(&entities[1]).bind(&input.action).bind(&input.supersedes).bind(json!(input.evidence_ids)).bind(&input.basis).fetch_one(&mut *tx).await?;
    let mut batch = GraphBatch::default();
    for entity in &entities {
        entity_graph(&mut tx, &mut batch, entity).await?;
    }
    for evidence in &input.evidence_ids {
        base(&mut tx, &mut batch, *evidence).await?;
    }
    let at = known(&row, "recorded_at")?;
    batch.node(id.clone(), "IdentityReview", at, row.clone())?;
    for (entity, role) in entities.iter().zip(["left", "right"]) {
        batch.edge("REFERS_TO",&id,&format!("semantic-entity:{entity}"),at,json!({"evidence_ids":input.evidence_ids,"action":input.action,"role":role,"basis":"reviewed_reversible_identity_link_no_physical_merge"}))?;
    }
    if let Some(previous) = &input.supersedes {
        let old: Value =
            sqlx::query_scalar("SELECT to_jsonb(v) FROM semantic_identity_reviews v WHERE id=$1")
                .bind(previous)
                .fetch_one(&mut *tx)
                .await?;
        batch.node(
            previous.clone(),
            "IdentityReview",
            known(&old, "recorded_at")?,
            old,
        )?;
        batch.edge(
            if input.action == "undo" {
                "RETRACTS"
            } else {
                "SUPERSEDES"
            },
            &id,
            previous,
            at,
            json!({"evidence_ids":input.evidence_ids,"basis":"reversible_identity_review"}),
        )?;
    }
    enqueue(&mut tx, &id, &batch).await?;
    audit(
        &mut tx,
        "semantic_identity_review",
        json!({"review_id":id,"action":input.action,"physical_merge":false}),
    )
    .await?;
    tx.commit().await?;
    confirm_id(pool, &id).await?;
    Ok(id)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineageReview {
    pub evidence_id: Uuid,
    pub other_evidence_id: Uuid,
    pub relation: String,
    pub basis: String,
    pub supersedes: Option<String>,
}
async fn lineage_rows(
    tx: &mut Transaction<'_, Postgres>,
) -> Result<Vec<(Uuid, Uuid, String, String)>> {
    let rows=sqlx::query_as("SELECT DISTINCT ON(evidence_id,other_evidence_id) evidence_id,other_evidence_id,relation,id FROM semantic_lineage_reviews ORDER BY evidence_id,other_evidence_id,recorded_at DESC,id DESC LIMIT 5001").fetch_all(&mut **tx).await?;
    ensure!(
        rows.len() <= 5000,
        "lineage analysis budget exceeded; restrict the evidence domain"
    );
    Ok(rows)
}
fn ancestors(root: Uuid, rows: &[(Uuid, Uuid, String, String)]) -> Result<BTreeSet<Uuid>> {
    let mut seen = BTreeSet::from([root]);
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        for (a, b, relation, _) in rows {
            if *a == id && relation == "copy_of" && seen.insert(*b) {
                ensure!(
                    seen.len() <= 64,
                    "source dependency traversal exceeds 64 items"
                );
                pending.push(*b);
            }
        }
    }
    Ok(seen)
}
fn independence(
    a: Uuid,
    b: Uuid,
    rows: &[(Uuid, Uuid, String, String)],
) -> Result<(&'static str, Vec<String>)> {
    let left = ancestors(a, rows)?;
    let right = ancestors(b, rows)?;
    let refs = rows
        .iter()
        .filter(|(x, y, _, _)| {
            left.contains(x) || right.contains(x) || left.contains(y) || right.contains(y)
        })
        .map(|v| v.3.clone())
        .collect::<Vec<_>>();
    if !left.is_disjoint(&right) {
        return Ok(("shared_origin_repetition", refs));
    }
    if rows
        .iter()
        .any(|(x, y, r, _)| ((*x == a && *y == b) || (*x == b && *y == a)) && r == "independent")
    {
        Ok(("explicitly_reviewed_independent", refs))
    } else {
        Ok(("unknown", refs))
    }
}
pub async fn review_lineage(pool: &PgPool, input: &LineageReview) -> Result<String> {
    basis(&input.basis)?;
    ensure!(
        input.evidence_id != input.other_evidence_id
            && matches!(
                input.relation.as_str(),
                "copy_of" | "independent" | "retracted"
            ),
        "invalid lineage review"
    );
    let mut tx = begin(pool).await?;
    lock(&mut tx, "source-dependencies").await?;
    let locked: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM document_evidence WHERE id=ANY($1) ORDER BY id")
            .bind(&[input.evidence_id, input.other_evidence_id][..])
            .fetch_all(&mut *tx)
            .await?;
    ensure!(locked.len() == 2, "lineage evidence missing");
    let id = stable_id("lineage-review", &(SCHEMA_VERSION, input))?;
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM semantic_lineage_reviews WHERE id=$1)",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await?
    {
        tx.commit().await?;
        confirm_id(pool, &id).await?;
        return Ok(id);
    }
    let prior:Option<String>=sqlx::query_scalar("SELECT id FROM semantic_lineage_reviews WHERE evidence_id=$1 AND other_evidence_id=$2 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(input.evidence_id).bind(input.other_evidence_id).fetch_optional(&mut *tx).await?;
    ensure!(prior == input.supersedes, "stale lineage review");
    let rows = lineage_rows(&mut tx).await?;
    if input.relation == "copy_of" {
        ensure!(
            !ancestors(input.other_evidence_id, &rows)?.contains(&input.evidence_id),
            "source dependency cycle rejected"
        );
    }
    if input.relation == "independent" {
        let sources:Vec<String>=sqlx::query_scalar("SELECT r.source_id FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.id=ANY($1)").bind(&[input.evidence_id,input.other_evidence_id][..]).fetch_all(&mut *tx).await?;
        ensure!(
            sources.len() == 2
                && sources[0] != sources[1]
                && independence(input.evidence_id, input.other_evidence_id, &rows)?.0
                    != "shared_origin_repetition",
            "independent corroboration cannot be inferred from copies/same source"
        );
    }
    let row:Value=sqlx::query_scalar("INSERT INTO semantic_lineage_reviews(id,evidence_id,other_evidence_id,relation,supersedes,basis) VALUES($1,$2,$3,$4,$5,$6) RETURNING to_jsonb(semantic_lineage_reviews)").bind(&id).bind(input.evidence_id).bind(input.other_evidence_id).bind(&input.relation).bind(&input.supersedes).bind(&input.basis).fetch_one(&mut *tx).await?;
    let mut batch = GraphBatch::default();
    base(&mut tx, &mut batch, input.evidence_id).await?;
    base(&mut tx, &mut batch, input.other_evidence_id).await?;
    let at = known(&row, "recorded_at")?;
    batch.node(id.clone(), "SourceDependencyReview", at, row)?;
    for (evidence, role) in [
        (input.evidence_id, "observed_item"),
        (input.other_evidence_id, "dependency_item"),
    ] {
        batch.edge("REFERS_TO",&id,&format!("evidence:{evidence}"),at,json!({"evidence_id":evidence,"relation":input.relation,"role":role,"basis":"explicit_source_dependency_review"}))?;
    }
    enqueue(&mut tx, &id, &batch).await?;
    audit(
        &mut tx,
        "semantic_lineage_review",
        json!({"review_id":id,"relation":input.relation}),
    )
    .await?;
    tx.commit().await?;
    confirm_id(pool, &id).await?;
    Ok(id)
}

pub async fn correlate_runs(pool: &PgPool, left: &str, right: &str) -> Result<Vec<String>> {
    ensure!(
        left != right,
        "cross-document correlation requires different interpretations"
    );
    let mut tx = begin(pool).await?;
    let rows:Vec<(String,Uuid,Value,Option<String>,String)>=sqlx::query_as("SELECT id,evidence_id,output,supersedes,revision_reason FROM semantic_runs WHERE id=ANY($1) ORDER BY id").bind(&[left,right][..]).fetch_all(&mut *tx).await?;
    ensure!(
        rows.len() == 2 && rows[0].1 != rows[1].1,
        "two distinct observed interpretations required"
    );
    let (a, b) = (&rows[0], &rows[1]);
    let left: Interpretation = serde_json::from_value(a.2.clone())?;
    let right: Interpretation = serde_json::from_value(b.2.clone())?;
    let lineage = lineage_rows(&mut tx).await?;
    let (independence, refs) = independence(a.1, b.1, &lineage)?;
    let mut ids = Vec::new();
    for lc in &left.claims {
        for rc in &right.claims {
            let Some(mut relation) = super::resolve::correlate(lc, &left, rc, &right) else {
                continue;
            };
            if (a.3.as_deref() == Some(&b.0) && a.4 == "source_correction")
                || (b.3.as_deref() == Some(&a.0) && b.4 == "source_correction")
            {
                relation.kind = "superseded".into();
                relation
                    .reasons
                    .push("explicit_source_correction_not_inter_source_disagreement".into());
            } else if relation.kind == "equivalent" {
                if independence == "shared_origin_repetition" {
                    relation.kind = "repetition".into();
                } else if independence == "explicitly_reviewed_independent" {
                    relation.kind = "corroboration_candidate".into();
                }
            }
            relation.independence = independence.into();
            let left_id = Interpretation::object_id(&a.0, &lc.local_id)?;
            let right_id = Interpretation::object_id(&b.0, &rc.local_id)?;
            let payload = json!({"relation":relation,"left_evidence_id":a.1,"right_evidence_id":b.1,"lineage_review_ids":refs,"left_run":a.0,"right_run":b.0,"assertion_type":"inferred_hypothesis","verification":"unverified"});
            let id = stable_id(
                "semantic-correlation",
                &(
                    SCHEMA_VERSION,
                    &left_id,
                    &right_id,
                    EXTRACTOR_ID,
                    EXTRACTOR_VERSION,
                    &payload,
                ),
            )?;
            sqlx::query("INSERT INTO semantic_correlations(id,left_claim,right_claim,kind,method,version,payload) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING").bind(&id).bind(left_id).bind(right_id).bind(&relation.kind).bind(EXTRACTOR_ID).bind(EXTRACTOR_VERSION).bind(payload).execute(&mut *tx).await?;
            publication_intent(&mut tx, &id, "semantic_correlation").await?;
            ids.push(id);
            ensure!(
                ids.len() <= 1000,
                "correlation batch exceeds 1000 candidates; split the input"
            );
        }
    }
    audit(
        &mut tx,
        "semantic_correlation",
        json!({"left_run":a.0,"right_run":b.0,"correlations":ids.len(),"truth_decision":false}),
    )
    .await?;
    tx.commit().await?;
    for id in &ids {
        confirm_id(pool, id).await?;
    }
    Ok(ids)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrelationReview {
    pub correlation_id: String,
    pub decision: String,
    pub basis: String,
    pub supersedes: Option<String>,
}
pub async fn review_correlation(pool: &PgPool, input: &CorrelationReview) -> Result<String> {
    basis(&input.basis)?;
    ensure!(
        matches!(input.decision.as_str(), "approved" | "rejected"),
        "invalid correlation review"
    );
    let mut tx = begin(pool).await?;
    lock(&mut tx, &input.correlation_id).await?;
    let correlation: Value =
        sqlx::query_scalar("SELECT to_jsonb(c) FROM semantic_correlations c WHERE id=$1")
            .bind(&input.correlation_id)
            .fetch_one(&mut *tx)
            .await?;
    let id = stable_id("correlation-review", &(SCHEMA_VERSION, input))?;
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM semantic_correlation_reviews WHERE id=$1)",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await?
    {
        tx.commit().await?;
        confirm_id(pool, &id).await?;
        return Ok(id);
    }
    let prior:Option<String>=sqlx::query_scalar("SELECT id FROM semantic_correlation_reviews WHERE correlation_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(&input.correlation_id).fetch_optional(&mut *tx).await?;
    ensure!(prior == input.supersedes, "stale correlation review");
    if input.decision == "approved" {
        for run in ["left_run", "right_run"] {
            let source = correlation["payload"][run]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("correlation input missing"))?;
            let decision: Option<String> = sqlx::query_scalar("SELECT decision FROM semantic_reviews WHERE run_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1")
                .bind(source).fetch_optional(&mut *tx).await?;
            ensure!(
                decision.as_deref() == Some("approved"),
                "source interpretation approval is absent or revoked"
            );
        }
    }
    let row:Value=sqlx::query_scalar("INSERT INTO semantic_correlation_reviews(id,correlation_id,decision,supersedes,basis) VALUES($1,$2,$3,$4,$5) RETURNING to_jsonb(semantic_correlation_reviews)").bind(&id).bind(&input.correlation_id).bind(&input.decision).bind(&input.supersedes).bind(&input.basis).fetch_one(&mut *tx).await?;
    let any_approval:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM semantic_correlation_reviews WHERE correlation_id=$1 AND decision='approved')").bind(&input.correlation_id).fetch_one(&mut *tx).await?;
    if any_approval {
        let mut batch = GraphBatch::default();
        let left = correlation["payload"]["left_run"].as_str().unwrap();
        let right = correlation["payload"]["right_run"].as_str().unwrap();
        ensure!(
            run_graph(&mut tx, &mut batch, left).await?
                && run_graph(&mut tx, &mut batch, right).await?,
            "both source interpretations must be approved before graph correlation"
        );
        let first:DateTime<Utc>=sqlx::query_scalar("SELECT MIN(recorded_at) FROM semantic_correlation_reviews WHERE correlation_id=$1 AND decision='approved'").bind(&input.correlation_id).fetch_one(&mut *tx).await?;
        let at = first
            .timestamp_micros()
            .max(batch.nodes[left].known_at_us)
            .max(batch.nodes[right].known_at_us);
        let first_id:String=sqlx::query_scalar("SELECT id FROM semantic_correlation_reviews WHERE correlation_id=$1 AND decision='approved' ORDER BY recorded_at,id LIMIT 1").bind(&input.correlation_id).fetch_one(&mut *tx).await?;
        let mut projected = correlation.clone();
        projected["first_approved_id"] = json!(first_id);
        batch.node(
            input.correlation_id.clone(),
            "CorrelationCandidate",
            at,
            projected,
        )?;
        for (claim, role) in [
            (correlation["left_claim"].as_str().unwrap(), "left"),
            (correlation["right_claim"].as_str().unwrap(), "right"),
        ] {
            batch.edge("REFERS_TO",&input.correlation_id,claim,at,json!({"role":role,"evidence_ids":[correlation["payload"]["left_evidence_id"],correlation["payload"]["right_evidence_id"]],"basis":"reviewed_correlation_candidate_not_truth"}))?;
        }
        let reviewed_at = known(&row, "recorded_at")?.max(at);
        batch.node(id.clone(), "CorrelationReview", reviewed_at, row)?;
        batch.edge(
            "REVIEWS",
            &id,
            &input.correlation_id,
            reviewed_at,
            json!({"decision":input.decision,"basis":"operator_annotation_review"}),
        )?;
        enqueue(&mut tx, &id, &batch).await?;
    }
    audit(
        &mut tx,
        "semantic_correlation_review",
        json!({"review_id":id,"decision":input.decision}),
    )
    .await?;
    tx.commit().await?;
    confirm_id(pool, &id).await?;
    Ok(id)
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Review {
    Run(RunReview),
    Resolution(ResolutionReview),
    Identity(IdentityReview),
    Lineage(LineageReview),
    Correlation(CorrelationReview),
    Verification(VerificationReview),
}
pub async fn review(pool: &PgPool, input: &Review) -> Result<String> {
    match input {
        Review::Run(v) => review_run(pool, v).await,
        Review::Resolution(v) => review_resolution(pool, v).await,
        Review::Identity(v) => review_identity(pool, v).await,
        Review::Lineage(v) => review_lineage(pool, v).await,
        Review::Correlation(v) => review_correlation(pool, v).await,
        Review::Verification(v) => review_verification(pool, v).await,
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationReview {
    pub claim_id: String,
    pub state: String,
    pub correlation_id: Option<String>,
    pub basis: String,
    pub supersedes: Option<String>,
}
pub async fn review_verification(pool: &PgPool, input: &VerificationReview) -> Result<String> {
    basis(&input.basis)?;
    ensure!(
        matches!(
            input.state.as_str(),
            "uncertain" | "disputed" | "independently_verified"
        ),
        "invalid verification state"
    );
    let mut tx = begin(pool).await?;
    lock(&mut tx, &input.claim_id).await?;
    let claim: Value = sqlx::query_scalar(
        "SELECT to_jsonb(o) FROM semantic_objects o WHERE id=$1 AND kind='claim'",
    )
    .bind(&input.claim_id)
    .fetch_one(&mut *tx)
    .await?;
    let id = stable_id("semantic-verification", &(SCHEMA_VERSION, input))?;
    let current:Option<String>=sqlx::query_scalar("SELECT decision FROM semantic_reviews WHERE run_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(claim["run_id"].as_str().unwrap()).fetch_optional(&mut *tx).await?;
    ensure!(
        current.as_deref() == Some("approved"),
        "verification reviews require an approved interpretation"
    );
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM semantic_verifications WHERE id=$1)",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await?
    {
        tx.commit().await?;
        confirm_id(pool, &id).await?;
        return Ok(id);
    }
    let prior:Option<String>=sqlx::query_scalar("SELECT id FROM semantic_verifications WHERE claim_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(&input.claim_id).fetch_optional(&mut *tx).await?;
    ensure!(prior == input.supersedes, "stale verification review");
    let run = claim["run_id"].as_str().unwrap();
    let evidence: Uuid = sqlx::query_scalar("SELECT evidence_id FROM semantic_runs WHERE id=$1")
        .bind(run)
        .fetch_one(&mut *tx)
        .await?;
    let mut evidence_ids = vec![evidence];
    let mut second_run = None;
    if input.state == "independently_verified" {
        let correlation = input.correlation_id.as_deref().ok_or_else(|| {
            anyhow::anyhow!("independent verification requires a reviewed corroboration candidate")
        })?;
        let row: Value =
            sqlx::query_scalar("SELECT to_jsonb(c) FROM semantic_correlations c WHERE id=$1")
                .bind(correlation)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(
            row["kind"] == "corroboration_candidate"
                && (row["left_claim"] == input.claim_id || row["right_claim"] == input.claim_id),
            "compatible independently reviewed corroboration required"
        );
        let approved:Option<String>=sqlx::query_scalar("SELECT decision FROM semantic_correlation_reviews WHERE correlation_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(correlation).fetch_optional(&mut *tx).await?;
        ensure!(
            approved.as_deref() == Some("approved"),
            "correlation has not been approved"
        );
        let other = if row["left_claim"] == input.claim_id {
            row["right_claim"].as_str().unwrap()
        } else {
            row["left_claim"].as_str().unwrap()
        };
        let other: Value = sqlx::query_scalar(
            "SELECT to_jsonb(o) FROM semantic_objects o WHERE id=$1 AND kind='claim'",
        )
        .bind(other)
        .fetch_one(&mut *tx)
        .await?;
        let other_run = other["run_id"].as_str().unwrap();
        let other_evidence: Uuid =
            sqlx::query_scalar("SELECT evidence_id FROM semantic_runs WHERE id=$1")
                .bind(other_run)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(
            independence(evidence, other_evidence, &lineage_rows(&mut tx).await?)?.0
                == "explicitly_reviewed_independent",
            "source independence is unknown or has been superseded by a copy relationship"
        );
        for observed_run in [run, other_run] {
            let decision:Option<String>=sqlx::query_scalar("SELECT decision FROM semantic_reviews WHERE run_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(observed_run).fetch_optional(&mut *tx).await?;
            ensure!(
                decision.as_deref() == Some("approved"),
                "both interpretations must have active approvals"
            );
        }
        ensure!(
            claim["payload"]["modality"] == "asserted"
                && claim["payload"]["attribution"].is_null()
                && (!claim["payload"]["scope"]["event_time"].is_null()
                    || (!claim["payload"]["scope"]["valid_from"].is_null()
                        && !claim["payload"]["scope"]["valid_to"].is_null())),
            "uncertain attribution/modality/time cannot be independently verified by this procedure"
        );
        for field in ["subject_id", "object_id"] {
            if claim[field].is_null() {
                continue;
            }
            let left:Option<String>=sqlx::query_scalar("SELECT entity_id FROM semantic_resolutions WHERE mention_id=$1 AND decision='resolved' AND NOT EXISTS(SELECT 1 FROM semantic_resolutions newer WHERE newer.mention_id=$1 AND (newer.recorded_at,newer.id)>(semantic_resolutions.recorded_at,semantic_resolutions.id)) ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(claim[field].as_str().unwrap()).fetch_optional(&mut *tx).await?;
            let right:Option<String>=sqlx::query_scalar("SELECT entity_id FROM semantic_resolutions WHERE mention_id=$1 AND decision='resolved' AND NOT EXISTS(SELECT 1 FROM semantic_resolutions newer WHERE newer.mention_id=$1 AND (newer.recorded_at,newer.id)>(semantic_resolutions.recorded_at,semantic_resolutions.id)) ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(other[field].as_str().unwrap()).fetch_optional(&mut *tx).await?;
            ensure!(
                left.is_some() && left == right,
                "both subjects/objects require matching explicit identity reviews"
            );
        }
        evidence_ids.push(other_evidence);
        second_run = Some(other_run.to_owned());
    }
    let procedure = if input.state == "independently_verified" {
        "independent_sources_and_identity_review_v1"
    } else {
        "explicit_uncertainty_review_v1"
    };
    let row:Value=sqlx::query_scalar("INSERT INTO semantic_verifications(id,claim_id,state,procedure,correlation_id,evidence_ids,supersedes,basis) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING to_jsonb(semantic_verifications)").bind(&id).bind(&input.claim_id).bind(&input.state).bind(procedure).bind(&input.correlation_id).bind(json!(evidence_ids)).bind(&input.supersedes).bind(&input.basis).fetch_one(&mut *tx).await?;
    let mut batch = GraphBatch::default();
    if run_graph(&mut tx, &mut batch, run).await? {
        if let Some(other) = second_run {
            run_graph(&mut tx, &mut batch, &other).await?;
        }
        let at = known(&row, "recorded_at")?.max(batch.nodes[run].known_at_us);
        batch.node(id.clone(), "SemanticVerificationReview", at, row)?;
        batch.edge("ASSESSES",&id,&input.claim_id,at,json!({"evidence_ids":evidence_ids,"procedure":procedure,"state":input.state,"basis":"explicit_operator_verification_procedure_not_automatic_truth"}))?;
        for evidence in &evidence_ids {
            base(&mut tx, &mut batch, *evidence).await?;
            batch.edge(
                "SUPPORTED_BY",
                &id,
                &format!("evidence:{evidence}"),
                at,
                json!({"evidence_id":evidence,"procedure":procedure}),
            )?;
        }
        enqueue(&mut tx, &id, &batch).await?;
    }
    audit(
        &mut tx,
        "semantic_verification_review",
        json!({"review_id":id,"state":input.state,"procedure":procedure}),
    )
    .await?;
    tx.commit().await?;
    confirm_id(pool, &id).await?;
    Ok(id)
}
