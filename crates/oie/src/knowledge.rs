use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

use crate::normalize::sha256;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identifier {
    pub namespace: String,
    pub value: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MentionSpec {
    pub text: String,
    pub category: String,
    pub language: Option<String>,
    pub identifier: Option<Identifier>,
    #[serde(default)]
    pub candidates: Vec<Identifier>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Resolution {
    Unresolved,
    Ambiguous(Vec<String>),
    IdentifierAssertion(String),
}

pub trait EntityResolver: Send + Sync {
    fn resolve(&self, mention: &MentionSpec, synthetic: bool) -> Result<Resolution>;
}
pub struct IdentifierResolver;

pub fn stable_id(kind: &str, value: &impl Serialize) -> Result<String> {
    Ok(format!("{kind}:{}", sha256(&serde_json::to_vec(value)?)))
}

fn identifier_key(id: &Identifier, synthetic: bool) -> Result<String> {
    ensure!(
        !id.value.is_empty() && id.value.len() <= 256 && !id.value.chars().any(char::is_control),
        "invalid identifier value"
    );
    if id.namespace == "fixture" {
        ensure!(
            synthetic,
            "fixture identifiers require an explicitly local synthetic source"
        );
    } else {
        let url = url::Url::parse(&id.namespace)?;
        crate::config::validate_url(&url)?;
        ensure!(
            url.scheme() == "https",
            "identifier namespaces require HTTPS"
        );
    }
    stable_id("entity", &(1, &id.namespace, &id.value))
}

impl EntityResolver for IdentifierResolver {
    fn resolve(&self, mention: &MentionSpec, synthetic: bool) -> Result<Resolution> {
        if let Some(id) = &mention.identifier {
            ensure!(
                mention.candidates.is_empty(),
                "resolved identifier and ambiguity candidates cannot coexist"
            );
            return Ok(Resolution::IdentifierAssertion(identifier_key(
                id, synthetic,
            )?));
        }
        let ids = mention
            .candidates
            .iter()
            .map(|id| identifier_key(id, synthetic))
            .collect::<Result<BTreeSet<_>>>()?;
        if ids.is_empty() {
            Ok(Resolution::Unresolved)
        } else {
            Ok(Resolution::Ambiguous(ids.into_iter().collect()))
        }
    }
}

/// A future extractor returns untrusted mentions; storage still validates evidence and resolution.
pub trait MentionExtractor: Send + Sync {
    fn extract(&self, text: &str) -> Vec<MentionSpec>;
}
pub struct LiteralCatalogExtractor {
    pub catalog: Vec<MentionSpec>,
}
impl MentionExtractor for LiteralCatalogExtractor {
    fn extract(&self, text: &str) -> Vec<MentionSpec> {
        self.catalog
            .iter()
            .filter(|m| !m.text.is_empty() && text.contains(&m.text))
            .cloned()
            .collect()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceAnchor {
    pub evidence_id: Uuid,
    pub quote: String,
    #[serde(default = "supports")]
    pub stance: String,
    #[serde(default = "unknown")]
    pub independence: String,
    pub lineage_key: Option<String>,
    pub origin_evidence_id: Option<Uuid>,
    #[serde(default)]
    pub review_basis: String,
}
fn supports() -> String {
    "supports".into()
}
fn unknown() -> String {
    "unknown".into()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewSpec {
    pub state: String,
    pub basis: String,
    pub evidence_ids: Vec<Uuid>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimInput {
    pub source_id: String,
    pub external_key: String,
    pub subject: MentionSpec,
    pub predicate: String,
    pub object: MentionSpec,
    pub polarity: bool,
    #[serde(default = "reported")]
    pub assertion_type: String,
    pub method: String,
    pub event_time: Option<DateTime<Utc>>,
    pub valid_from: Option<DateTime<Utc>>,
    pub valid_to: Option<DateTime<Utc>>,
    pub supersedes: Option<String>,
    #[serde(default = "initial")]
    pub revision_reason: String,
    pub reported_event_key: Option<String>,
    pub evidence: Vec<EvidenceAnchor>,
    pub review: Option<ReviewSpec>,
}
fn reported() -> String {
    "reported_claim".into()
}
fn initial() -> String {
    "initial".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnowledgeImport {
    pub claims: Vec<ClaimInput>,
}

struct AnchorRecord {
    document_hash: String,
    source_id: String,
    synthetic: bool,
}

async fn validate_anchor(
    tx: &mut Transaction<'_, Postgres>,
    anchor: &EvidenceAnchor,
) -> Result<AnchorRecord> {
    ensure!(
        !anchor.quote.is_empty() && anchor.quote.len() <= 32768 && !anchor.quote.contains('\0'),
        "bounded exact evidence quote required"
    );
    ensure!(
        matches!(anchor.stance.as_str(), "supports" | "contradicts"),
        "invalid evidence stance"
    );
    ensure!(
        matches!(
            anchor.independence.as_str(),
            "unknown" | "reviewed_independent" | "repetition"
        ),
        "invalid independence state"
    );
    let (title,body,hash,source,url):(String,String,String,String,String)=sqlx::query_as("SELECT d.title,d.body,d.content_sha256,r.source_id,r.source_snapshot->>'url' FROM document_evidence e JOIN documents d ON d.id=e.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.id=$1 AND r.state='succeeded'")
        .bind(anchor.evidence_id).fetch_one(&mut **tx).await?;
    ensure!(
        title.contains(&anchor.quote) || body.contains(&anchor.quote),
        "evidence quote does not occur exactly in normalized v1 source material"
    );
    ensure!(
        anchor.review_basis.len() <= 2000
            && anchor
                .lineage_key
                .as_ref()
                .is_none_or(|s| !s.is_empty() && s.len() <= 256),
        "invalid evidence review metadata"
    );
    if anchor.independence != "unknown" {
        ensure!(
            !anchor.review_basis.trim().is_empty(),
            "independence decisions need a review basis"
        );
    }
    if anchor.independence == "reviewed_independent" {
        ensure!(
            anchor.lineage_key.is_some() && anchor.origin_evidence_id.is_none(),
            "reviewed independence requires a lineage key and cannot be a repetition"
        );
    }
    if anchor.independence == "repetition" {
        ensure!(
            anchor.origin_evidence_id.is_some(),
            "repetition requires an original evidence reference"
        );
    }
    if let Some(origin) = anchor.origin_evidence_id {
        ensure!(
            origin != anchor.evidence_id,
            "evidence cannot repeat itself"
        );
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM document_evidence WHERE id=$1)")
                .bind(origin)
                .fetch_one(&mut **tx)
                .await?;
        ensure!(exists, "original evidence is missing");
    }
    let url = url::Url::parse(&url)?;
    let synthetic = url.host_str().is_some_and(|h| {
        h == "localhost"
            || h.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    Ok(AnchorRecord {
        document_hash: hash,
        source_id: source,
        synthetic,
    })
}

async fn store_mention(
    tx: &mut Transaction<'_, Postgres>,
    mention: &MentionSpec,
    evidence: Uuid,
    synthetic: bool,
) -> Result<String> {
    for value in [&mention.text, &mention.category] {
        ensure!(
            !value.trim().is_empty() && value.len() <= 256 && !value.chars().any(char::is_control),
            "invalid mention text/category"
        );
    }
    ensure!(
        mention.language.as_ref().is_none_or(
            |v| v.len() <= 35 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        ) && mention.candidates.len() <= 16,
        "invalid mention language/candidate count"
    );
    let resolution = IdentifierResolver.resolve(mention, synthetic)?;
    let (entity, state, candidates) = match resolution {
        Resolution::IdentifierAssertion(entity) => {
            let key = mention.identifier.as_ref().unwrap();
            sqlx::query("INSERT INTO knowledge_entities(id,namespace,external_id,category,canonical_name,evidence_id) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
                .bind(&entity).bind(&key.namespace).bind(&key.value).bind(&mention.category).bind(&mention.text).bind(evidence).execute(&mut **tx).await?;
            let category: String =
                sqlx::query_scalar("SELECT category FROM knowledge_entities WHERE id=$1")
                    .bind(&entity)
                    .fetch_one(&mut **tx)
                    .await?;
            ensure!(
                category == mention.category,
                "identifier category conflict needs explicit review"
            );
            (Some(entity), "identifier_assertion", vec![])
        }
        Resolution::Ambiguous(ids) => (None, "ambiguous", ids),
        Resolution::Unresolved => (None, "unresolved", vec![]),
    };
    let id = stable_id("mention", &(1, evidence, mention))?;
    sqlx::query("INSERT INTO knowledge_mentions(id,evidence_id,original_text,language,entity_id,candidate_ids,resolution_state,category,method) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'explicit_identifier_or_unresolved_v1') ON CONFLICT DO NOTHING")
        .bind(&id).bind(evidence).bind(&mention.text).bind(&mention.language).bind(entity).bind(json!(candidates)).bind(state).bind(&mention.category).execute(&mut **tx).await?;
    Ok(id)
}

pub async fn import(pool: &PgPool, input: &KnowledgeImport) -> Result<Vec<String>> {
    ensure!(
        !input.claims.is_empty() && input.claims.len() <= 500,
        "import batch must contain 1..500 claims"
    );
    ensure!(
        input
            .claims
            .iter()
            .flat_map(|c| &c.evidence)
            .map(|a| a.quote.len())
            .sum::<usize>()
            <= 4 * 1024 * 1024,
        "evidence quotes exceed import memory budget"
    );
    let mut tx = pool.begin().await?;
    let mut ids = vec![];
    for claim in &input.claims {
        ensure!(
            !claim.evidence.is_empty() && claim.evidence.len() <= 16,
            "claims require 1..16 evidence anchors"
        );
        for value in [
            &claim.source_id,
            &claim.external_key,
            &claim.predicate,
            &claim.method,
        ] {
            ensure!(
                !value.trim().is_empty()
                    && value.len() <= 512
                    && !value.chars().any(char::is_control),
                "claim terms/method must be bounded nonempty text"
            );
        }
        ensure!(
            matches!(
                claim.assertion_type.as_str(),
                "reported_claim" | "inferred_relationship" | "candidate"
            ),
            "ingestion cannot create unconditional verified facts"
        );
        if let (Some(start), Some(end)) = (claim.valid_from, claim.valid_to) {
            ensure!(
                start < end,
                "validity intervals are half-open and must be nonempty"
            );
        }
        let mut anchors = BTreeMap::new();
        let mut primary = None;
        for anchor in &claim.evidence {
            let record = validate_anchor(&mut tx, anchor).await?;
            if primary.is_none()
                && record.source_id == claim.source_id
                && anchor.stance == "supports"
            {
                primary = Some((anchor, record.document_hash.clone(), record.synthetic));
            }
            ensure!(
                anchors
                    .insert((anchor.evidence_id, anchor.stance.clone()), record)
                    .is_none(),
                "duplicate evidence anchors"
            );
        }
        let (primary, revision, synthetic) = primary.ok_or_else(|| {
            anyhow::anyhow!("claim needs supporting evidence from its attributed source")
        })?;
        ensure!(
            primary.quote.contains(&claim.subject.text)
                && primary.quote.contains(&claim.object.text),
            "original subject/object mentions must occur in the primary quote"
        );
        ensure!(
            matches!(
                claim.revision_reason.as_str(),
                "initial" | "source_correction" | "analysis_revision"
            ) && (claim.supersedes.is_none()) == (claim.revision_reason == "initial"),
            "revision reason must distinguish source correction from OIE analysis revision"
        );
        let semantic = json!([
            1,
            claim.source_id,
            claim.external_key,
            revision,
            claim.subject,
            claim.predicate,
            claim.object,
            claim.polarity,
            claim.assertion_type,
            claim.method,
            claim.event_time,
            claim.valid_from,
            claim.valid_to,
            claim.supersedes,
            claim.revision_reason
        ]);
        let id = stable_id("claim", &semantic)?;
        if let Some(previous) = &claim.supersedes {
            let row: (String, String) =
                sqlx::query_as("SELECT source_id,external_key FROM knowledge_claims WHERE id=$1")
                    .bind(previous)
                    .fetch_one(&mut *tx)
                    .await?;
            ensure!(
                row == (claim.source_id.clone(), claim.external_key.clone()) && *previous != id,
                "corrections must reference an older claim from the same source/key"
            );
        }
        let subject =
            store_mention(&mut tx, &claim.subject, primary.evidence_id, synthetic).await?;
        let object = store_mention(&mut tx, &claim.object, primary.evidence_id, synthetic).await?;
        sqlx::query("INSERT INTO knowledge_claims(id,source_id,external_key,revision_key,subject_id,predicate,object_id,polarity,assertion_type,method,event_time,valid_from,valid_to,supersedes,revision_reason) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15) ON CONFLICT DO NOTHING")
            .bind(&id).bind(&claim.source_id).bind(&claim.external_key).bind(&revision).bind(&subject).bind(&claim.predicate).bind(&object).bind(claim.polarity).bind(&claim.assertion_type).bind(&claim.method).bind(claim.event_time).bind(claim.valid_from).bind(claim.valid_to).bind(&claim.supersedes).bind(&claim.revision_reason).execute(&mut *tx).await?;
        for (mention, role) in [(subject, "subject"), (object, "object")] {
            sqlx::query("INSERT INTO knowledge_claim_mentions(claim_id,mention_id,role) VALUES($1,$2,$3) ON CONFLICT DO NOTHING").bind(&id).bind(mention).bind(role).execute(&mut *tx).await?;
        }
        for anchor in &claim.evidence {
            sqlx::query("INSERT INTO knowledge_support(claim_id,evidence_id,stance,quote,independence,lineage_key,origin_evidence_id,review_basis) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING")
                .bind(&id).bind(anchor.evidence_id).bind(&anchor.stance).bind(&anchor.quote).bind(&anchor.independence).bind(&anchor.lineage_key).bind(anchor.origin_evidence_id).bind(&anchor.review_basis).execute(&mut *tx).await?;
            let old:(String,String,Option<String>,Option<Uuid>,String)=sqlx::query_as("SELECT quote,independence,lineage_key,origin_evidence_id,review_basis FROM knowledge_support WHERE claim_id=$1 AND evidence_id=$2 AND stance=$3")
                .bind(&id).bind(anchor.evidence_id).bind(&anchor.stance).fetch_one(&mut *tx).await?;
            ensure!(
                old == (
                    anchor.quote.clone(),
                    anchor.independence.clone(),
                    anchor.lineage_key.clone(),
                    anchor.origin_evidence_id,
                    anchor.review_basis.clone()
                ),
                "historical evidence annotations cannot be overwritten"
            );
        }
        let mut queued_review = None::<String>;
        if let Some(review) = &claim.review {
            ensure!(
                matches!(
                    review.state.as_str(),
                    "unverified" | "uncertain" | "disputed" | "independently_verified"
                ) && !review.basis.trim().is_empty()
                    && review.basis.len() <= 2000
                    && !review.evidence_ids.is_empty()
                    && review.evidence_ids.len() <= 16,
                "review state, basis and evidence required"
            );
            let refs: BTreeSet<_> = review.evidence_ids.iter().copied().collect();
            for evidence in &refs {
                ensure!(
                    claim.evidence.iter().any(|a| a.evidence_id == *evidence),
                    "review evidence must be an anchored claim observation"
                );
            }
            if review.state == "independently_verified" {
                let independent: Vec<_> = claim
                    .evidence
                    .iter()
                    .filter(|a| {
                        refs.contains(&a.evidence_id)
                            && a.stance == "supports"
                            && a.independence == "reviewed_independent"
                    })
                    .collect();
                let sources: BTreeSet<_> = independent
                    .iter()
                    .map(|a| &anchors[&(a.evidence_id, a.stance.clone())].source_id)
                    .collect();
                let lineages: BTreeSet<_> = independent
                    .iter()
                    .filter_map(|a| a.lineage_key.as_ref())
                    .collect();
                ensure!(
                    sources.len() >= 2 && lineages.len() >= 2,
                    "independent verification requires explicit reviews of at least two source lineages; repetition is insufficient"
                );
            }
            let review_id = stable_id("review", &(1, &id, &review.state, &review.basis, &refs))?;
            sqlx::query("INSERT INTO knowledge_reviews(id,claim_id,state,basis,evidence_ids) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(&review_id).bind(&id).bind(&review.state).bind(&review.basis).bind(json!(refs)).execute(&mut *tx).await?;
            queued_review = Some(review_id);
        }
        let mut queued_event = None::<String>;
        if let Some(key) = &claim.reported_event_key {
            ensure!(
                !key.is_empty() && key.len() <= 256 && claim.event_time.is_some(),
                "reported events need an explicit source-supported event time/key"
            );
            let event = stable_id("event", &(1, &id, key, claim.event_time))?;
            sqlx::query("INSERT INTO knowledge_events(id,claim_id,reported_key,event_time,evidence_id) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(&event).bind(&id).bind(key).bind(claim.event_time).bind(primary.evidence_id).execute(&mut *tx).await?;
            queued_event = Some(event);
        }
        sqlx::query("SELECT oie_queue_claim($1,$2,$3,$4)")
            .bind(&id)
            .bind(
                claim
                    .evidence
                    .iter()
                    .map(|a| a.evidence_id)
                    .collect::<Vec<_>>(),
            )
            .bind(queued_review)
            .bind(queued_event)
            .execute(&mut *tx)
            .await?;
        ids.push(id);
    }
    sqlx::query("INSERT INTO audit_events(id,actor,action,details) VALUES($1,current_user,'knowledge_import',$2)").bind(Uuid::new_v4()).bind(json!({"claims":ids.len()})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_never_resolve_identity_and_ambiguity_is_retained() {
        let mut mention = MentionSpec {
            text: "기관 / Organization".into(),
            category: "organization".into(),
            language: Some("ko".into()),
            identifier: None,
            candidates: vec![],
        };
        assert_eq!(
            IdentifierResolver.resolve(&mention, true).unwrap(),
            Resolution::Unresolved
        );
        mention.candidates = vec![
            Identifier {
                namespace: "fixture".into(),
                value: "org-a".into(),
            },
            Identifier {
                namespace: "fixture".into(),
                value: "org-b".into(),
            },
        ];
        assert!(
            matches!(IdentifierResolver.resolve(&mention,true).unwrap(),Resolution::Ambiguous(ids) if ids.len()==2)
        );
        assert!(IdentifierResolver.resolve(&mention, false).is_err());
        let extractor = LiteralCatalogExtractor {
            catalog: vec![mention.clone()],
        };
        assert_eq!(
            extractor.extract("기관 / Organization reports a synthetic statement")[0].text,
            mention.text
        );
    }
}
