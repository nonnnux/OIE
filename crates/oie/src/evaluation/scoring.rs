//! Pure, bounded, exact one-to-one multiset scoring; see docs/EVALUATION_V2.md.
//! Valid evidence anchors prove text grounding, never the truth of a claim.
use super::protocol_v2::{Identity::*, *};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Ratio {
    pub numerator: u64,
    pub denominator: u64,
    pub value: Option<f64>,
}
impl Ratio {
    fn new(numerator: u64, denominator: u64) -> Self {
        Self {
            numerator,
            denominator,
            value: (denominator != 0).then(|| numerator as f64 / denominator as f64),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Prf {
    pub tp: u64,
    pub fp: u64,
    #[serde(rename = "fn")]
    pub fn_count: u64,
    pub precision: Ratio,
    pub recall: Ratio,
    pub f1: Ratio,
}
impl Prf {
    fn new(tp: u64, fp: u64, fn_count: u64) -> Self {
        Self {
            tp,
            fp,
            fn_count,
            precision: Ratio::new(tp, tp + fp),
            recall: Ratio::new(tp, tp + fn_count),
            f1: Ratio::new(2 * tp, 2 * tp + fp + fn_count),
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Population {
    pub evaluable_gold: u64,
    pub negative_gold: u64,
    pub unannotated_gold: u64,
    pub undetermined_gold: u64,
    pub evaluable_predictions: u64,
    pub unannotated_predictions: u64,
    pub undetermined_predictions: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Accounting {
    pub mentions: Population,
    pub identity: Population,
    pub claims: Population,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EngineeringStatus {
    Computed,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ResearchStatus {
    Inconclusive,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HumanEvidenceStatus {
    Absent,
    UnverifiedDeclaration,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct EvaluationStatus {
    /// COMPUTED means successful calculation, not that the engineering suite ran.
    pub engineering_status: EngineeringStatus,
    /// This milestone cannot authenticate independent real-world ground truth.
    pub research_status: ResearchStatus,
    pub human_evidence_status: HumanEvidenceStatus,
    pub automatic_identity_promotion_enabled: bool,
    pub automatic_fact_verification_enabled: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Score {
    pub schema_version: u32,
    pub mentions: Prf,
    pub typed_mentions: Prf,
    pub identity_links: Prf,
    pub nil: Prf,
    /// Gold Known/NIL mentions without any grounded Known/NIL attempt / gold Known/NIL.
    pub abstention: Ratio,
    /// All unmatched evaluable Known attempts (including duplicates) / Known attempts.
    pub wrong_links: Ratio,
    pub full_claim: Prf,
    /// All submitted mention/claim/time/condition anchors, including excluded output.
    pub evidence_anchor_validity: Ratio,
    pub accounting: Accounting,
    pub status: EvaluationStatus,
}

#[derive(Default)]
struct Matching {
    gold: BTreeMap<String, u64>,
    predicted: BTreeMap<String, u64>,
}
impl Matching {
    fn gold(&mut self, key: String) {
        *self.gold.entry(key).or_default() += 1;
    }
    fn predicted(&mut self, key: String, valid: bool) {
        // A structurally accepted but ungrounded output can never consume gold.
        *self
            .predicted
            .entry(format!("{}:{key}", if valid { "valid" } else { "invalid" }))
            .or_default() += 1;
    }
    fn finish(self) -> Prf {
        let gold: u64 = self.gold.values().sum();
        let predicted: u64 = self.predicted.values().sum();
        let tp: u64 = self
            .gold
            .iter()
            .map(|(key, n)| n.min(self.predicted.get(&format!("valid:{key}")).unwrap_or(&0)))
            .sum();
        Prf::new(tp, predicted - tp, gold - tp)
    }
}
fn key(value: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}
fn known_key(m: &MentionLabel) -> Result<Option<String>> {
    match &m.identity {
        Known {
            identifier,
            kb_snapshot,
        } => Ok(Some(key(&(
            span_key(&m.anchor.span),
            &identifier.namespace,
            &identifier.value,
            kb_snapshot,
        ))?)),
        _ => Ok(None),
    }
}
fn nil_key(m: &MentionLabel) -> Result<Option<String>> {
    match &m.identity {
        Nil { kb_snapshot } => Ok(Some(key(&(span_key(&m.anchor.span), kb_snapshot))?)),
        _ => Ok(None),
    }
}
fn entity(m: &MentionLabel) -> bool {
    !matches!(m.identity, NotEntity)
}
fn attempt(m: &MentionLabel) -> bool {
    matches!(m.identity, Known { .. } | Nil { .. })
}

/// Validate gold strictly, then calculate descriptive per-document micro counts.
/// Structurally malformed predictions are errors. Bad predicted quote/range bytes
/// remain visible as invalid anchors and FP, rather than silently dropping output.
/// No database, network, clock, environment variable, random ID or LLM is read.
pub fn score(source: &EvidenceText, gold: &Gold, prediction: &Prediction) -> Result<Score> {
    gold.validate(source)?;
    prediction.validate_structure(source, false)?;
    let mut mentions = Matching::default();
    let mut typed = Matching::default();
    let mut links = Matching::default();
    let mut nil = Matching::default();
    let mut claims = Matching::default();
    let mut accounting = Accounting::default();
    let mut anchor_total = 0;
    let mut anchor_valid = 0;
    let gm: BTreeMap<_, _> = gold.mentions.iter().map(|m| (m.id.as_str(), m)).collect();
    let pm: BTreeMap<_, _> = prediction
        .mentions
        .iter()
        .map(|m| (m.id.as_str(), m))
        .collect();
    let by_span: BTreeMap<_, _> = gold
        .mentions
        .iter()
        .map(|m| (span_key(&m.anchor.span), m))
        .collect();
    let mut abstained = 0;
    let mut abstention_denominator = 0;
    for m in &gold.mentions {
        if entity(m) {
            accounting.mentions.evaluable_gold += 1;
            mentions.gold(key(&span_key(&m.anchor.span))?);
            typed.gold(key(&(span_key(&m.anchor.span), &m.category))?);
        } else {
            accounting.mentions.negative_gold += 1;
        }
        match &m.identity {
            Known { .. } | Nil { .. } => {
                accounting.identity.evaluable_gold += 1;
                abstention_denominator += 1;
                if !prediction.mentions.iter().any(|p| {
                    span_key(&p.anchor.span) == span_key(&m.anchor.span)
                        && p.anchor.validate(source).is_ok()
                        && attempt(p)
                }) {
                    abstained += 1;
                }
            }
            Undetermined => accounting.identity.undetermined_gold += 1,
            NotEntity => accounting.identity.negative_gold += 1,
        }
        if let Some(k) = known_key(m)? {
            links.gold(k);
        }
        if let Some(k) = nil_key(m)? {
            nil.gold(k);
        }
    }
    for m in &prediction.mentions {
        anchor_total += 1;
        let valid = m.anchor.validate(source).is_ok();
        anchor_valid += u64::from(valid);
        if !entity(m) {
            continue;
        }
        let label = by_span.get(&span_key(&m.anchor.span));
        let evaluable = !valid
            || label.is_some()
            || gold
                .coverage
                .mentions
                .iter()
                .any(|s| contains(s, &m.anchor.span));
        if !evaluable {
            accounting.mentions.unannotated_predictions += 1;
            accounting.identity.unannotated_predictions += 1;
            continue;
        }
        accounting.mentions.evaluable_predictions += 1;
        mentions.predicted(key(&span_key(&m.anchor.span))?, valid);
        typed.predicted(key(&(span_key(&m.anchor.span), &m.category))?, valid);
        if label.is_some_and(|g| matches!(g.identity, Undetermined)) {
            accounting.identity.undetermined_predictions += 1;
            continue;
        }
        accounting.identity.evaluable_predictions += 1;
        if let Some(k) = known_key(m)? {
            links.predicted(k, valid);
        }
        if let Some(k) = nil_key(m)? {
            nil.predicted(k, valid);
        }
    }
    for c in &gold.claims {
        match c.completeness {
            Completeness::Complete => {
                accounting.claims.evaluable_gold += 1;
                // Guaranteed by Gold::validate, with no inference of missing slots.
                if let Some(content) = c.content.as_complete() {
                    claims.gold(claim_key(&c.anchor, &content, &gm)?);
                }
            }
            Completeness::Partial => accounting.claims.unannotated_gold += 1,
            Completeness::Undetermined => accounting.claims.undetermined_gold += 1,
        }
    }
    for c in &prediction.claims {
        anchor_total += 1;
        let mut valid = c.anchor.validate(source).is_ok();
        anchor_valid += u64::from(valid);
        for s in c
            .content
            .scope
            .time_span
            .iter()
            .chain(c.content.conditions.iter())
        {
            anchor_total += 1;
            let grounded = s.validate(&source.title, &source.body).is_ok();
            anchor_valid += u64::from(grounded);
            valid &= grounded;
        }
        // A forged term quote cannot yield an exact claim through its coordinates.
        for id in std::iter::once(&c.content.subject)
            .chain(c.content.attribution.iter())
            .chain(match &c.content.object {
                ClaimObject::Mention(id) => Some(id),
                _ => None,
            })
        {
            valid &= pm[id.as_str()].anchor.validate(source).is_ok();
        }
        if valid {
            let incomplete = gold
                .claims
                .iter()
                .filter(|g| g.completeness != Completeness::Complete)
                .filter(|g| overlaps(&g.anchor.span, &c.anchor.span));
            let mut partial = false;
            let mut unknown = false;
            for g in incomplete {
                partial |= g.completeness == Completeness::Partial;
                unknown |= g.completeness == Completeness::Undetermined;
            }
            if unknown {
                accounting.claims.undetermined_predictions += 1;
                continue;
            }
            if partial {
                accounting.claims.unannotated_predictions += 1;
                continue;
            }
        }
        let evaluable = !valid
            || gold
                .coverage
                .claims
                .iter()
                .any(|s| contains(s, &c.anchor.span))
            || gold.claims.iter().any(|g| {
                g.completeness == Completeness::Complete
                    && span_key(&g.anchor.span) == span_key(&c.anchor.span)
            });
        if !evaluable {
            accounting.claims.unannotated_predictions += 1;
            continue;
        }
        accounting.claims.evaluable_predictions += 1;
        claims.predicted(claim_key(&c.anchor, &c.content, &pm)?, valid);
    }
    let identity_links = links.finish();
    let wrong_links = Ratio::new(identity_links.fp, identity_links.tp + identity_links.fp);
    Ok(Score {
        schema_version: SCHEMA_VERSION,
        mentions: mentions.finish(),
        typed_mentions: typed.finish(),
        identity_links,
        nil: nil.finish(),
        abstention: Ratio::new(abstained, abstention_denominator),
        wrong_links,
        full_claim: claims.finish(),
        evidence_anchor_validity: Ratio::new(anchor_valid, anchor_total),
        accounting,
        status: EvaluationStatus {
            engineering_status: EngineeringStatus::Computed,
            research_status: ResearchStatus::Inconclusive,
            human_evidence_status: if gold.provenance.kind == AnnotatorKind::HumanClaimed {
                HumanEvidenceStatus::UnverifiedDeclaration
            } else {
                HumanEvidenceStatus::Absent
            },
            automatic_identity_promotion_enabled: false,
            automatic_fact_verification_enabled: false,
        },
    })
}
