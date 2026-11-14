//! In-memory v2 contract. No legacy inference, persistence, extraction or promotion.
use crate::{
    knowledge::Identifier,
    semantic::{Literal, Scope, Span},
};
use anyhow::{Result, ensure};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{DeserializeOwned, Error},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const SCHEMA_VERSION: u32 = 2;

/// Exact stored representation, supplied by the caller; never renormalized here.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceText {
    pub document_id: Uuid,
    pub evidence_id: Uuid,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceAnchor {
    pub document_id: Uuid,
    pub evidence_id: Uuid,
    pub span: Span,
}
impl EvidenceAnchor {
    pub fn validate(&self, source: &EvidenceText) -> Result<()> {
        self.validate_binding(source)?;
        self.span.validate(&source.title, &source.body)
    }
    fn validate_binding(&self, source: &EvidenceText) -> Result<()> {
        ensure!(
            self.document_id == source.document_id && self.evidence_id == source.evidence_id,
            "anchor document/evidence mismatch"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Identity {
    Known {
        identifier: Identifier,
        kb_snapshot: String,
    },
    Nil {
        kb_snapshot: String,
    },
    Undetermined,
    NotEntity,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MentionLabel {
    pub id: String,
    pub anchor: EvidenceAnchor,
    /// None exactly when the annotation explicitly says NotEntity.
    pub category: Option<String>,
    pub identity: Identity,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AnnotatorKind {
    Assistant,
    Model,
    HumanClaimed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationProvenance {
    pub actor_id: String,
    pub kind: AnnotatorKind,
    pub method: String,
    pub version: String,
    pub independent_of_implementation: bool,
    /// An opaque declaration, never evidence of verified human identity by itself.
    pub attestation_reference: Option<String>,
}

/// Only these regions assert exhaustive annotation. Explicit positive/negative
/// labels outside them remain evaluable; other predictions are unannotated.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    pub mentions: Vec<Span>,
    pub claims: Vec<Span>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Completeness {
    Complete,
    Partial,
    Undetermined,
}

#[derive(Clone, Debug, Serialize)]
#[serde(
    tag = "state",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Annotation<T> {
    Value(T),
    Unannotated,
    Undetermined,
}
impl<'de, T: DeserializeOwned> Deserialize<'de> for Annotation<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let state = v
            .get("state")
            .and_then(Value::as_str)
            .ok_or_else(|| D::Error::custom("annotation state required"))?;
        match state {
            "value" => {
                exact_fields(&v, &["state", "value"]).map_err(D::Error::custom)?;
                serde_json::from_value(v["value"].clone())
                    .map(Self::Value)
                    .map_err(D::Error::custom)
            }
            "unannotated" | "undetermined" => {
                exact_fields(&v, &["state"]).map_err(D::Error::custom)?;
                Ok(if state == "unannotated" {
                    Self::Unannotated
                } else {
                    Self::Undetermined
                })
            }
            _ => Err(D::Error::custom("unsupported annotation state")),
        }
    }
}
impl<T> Annotation<T> {
    fn value(&self) -> Option<&T> {
        match self {
            Self::Value(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Modality {
    Asserted,
    Intention,
    Possibility,
    Denial,
    Rumor,
    Quotation,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ClaimObject {
    Mention(String),
    Literal(#[serde(deserialize_with = "deserialize_literal")] Literal),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimContent {
    pub subject: String,
    pub predicate: String,
    pub object: ClaimObject,
    pub polarity: bool,
    /// Ordered outer-to-inner stack, not a set.
    pub modality: Vec<Modality>,
    #[serde(deserialize_with = "required_nullable")]
    pub attribution: Option<String>,
    #[serde(deserialize_with = "deserialize_scope")]
    pub scope: Scope,
    /// Exact source spans; conditions are an unordered conjunction.
    pub conditions: Vec<Span>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimAnnotation {
    pub subject: Annotation<String>,
    pub predicate: Annotation<String>,
    pub object: Annotation<ClaimObject>,
    pub polarity: Annotation<bool>,
    pub modality: Annotation<Vec<Modality>>,
    /// Value(None) is explicitly unattributed, distinct from an unknown speaker.
    pub attribution: Annotation<Option<String>>,
    #[serde(deserialize_with = "deserialize_annotated_scope")]
    pub scope: Annotation<Scope>,
    /// Value([]) explicitly annotates absence of conditions.
    pub conditions: Annotation<Vec<Span>>,
}
impl ClaimAnnotation {
    pub fn complete(c: ClaimContent) -> Self {
        Self {
            subject: Annotation::Value(c.subject),
            predicate: Annotation::Value(c.predicate),
            object: Annotation::Value(c.object),
            polarity: Annotation::Value(c.polarity),
            modality: Annotation::Value(c.modality),
            attribution: Annotation::Value(c.attribution),
            scope: Annotation::Value(c.scope),
            conditions: Annotation::Value(c.conditions),
        }
    }
    pub fn as_complete(&self) -> Option<ClaimContent> {
        Some(ClaimContent {
            subject: self.subject.value()?.clone(),
            predicate: self.predicate.value()?.clone(),
            object: self.object.value()?.clone(),
            polarity: *self.polarity.value()?,
            modality: self.modality.value()?.clone(),
            attribution: self.attribution.value()?.clone(),
            scope: self.scope.value()?.clone(),
            conditions: self.conditions.value()?.clone(),
        })
    }
    fn all_undetermined(&self) -> bool {
        matches!(self.subject, Annotation::Undetermined)
            && matches!(self.predicate, Annotation::Undetermined)
            && matches!(self.object, Annotation::Undetermined)
            && matches!(self.polarity, Annotation::Undetermined)
            && matches!(self.modality, Annotation::Undetermined)
            && matches!(self.attribution, Annotation::Undetermined)
            && matches!(self.scope, Annotation::Undetermined)
            && matches!(self.conditions, Annotation::Undetermined)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimLabel {
    pub id: String,
    pub anchor: EvidenceAnchor,
    pub completeness: Completeness,
    pub content: ClaimAnnotation,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gold {
    pub schema_version: u32,
    pub document_id: Uuid,
    pub evidence_id: Uuid,
    pub provenance: AnnotationProvenance,
    pub coverage: Coverage,
    pub mentions: Vec<MentionLabel>,
    pub claims: Vec<ClaimLabel>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PredictedClaim {
    pub id: String,
    pub anchor: EvidenceAnchor,
    pub content: ClaimContent,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prediction {
    pub schema_version: u32,
    pub document_id: Uuid,
    pub evidence_id: Uuid,
    pub method: String,
    pub version: String,
    pub mentions: Vec<MentionLabel>,
    pub claims: Vec<PredictedClaim>,
}

// Keep existing semantic DTOs and their frozen source bytes intact, while v2
// requires every nested field (including explicit nulls) and rejects misspellings.
fn exact_fields(value: &Value, fields: &[&str]) -> std::result::Result<(), &'static str> {
    let object = value.as_object().ok_or("contract object required")?;
    if object.len() != fields.len() || !fields.iter().all(|k| object.contains_key(*k)) {
        return Err("missing or unknown contract field");
    }
    Ok(())
}
fn scope_value(value: Value) -> std::result::Result<Scope, String> {
    exact_fields(
        &value,
        &[
            "event_time",
            "valid_from",
            "valid_to",
            "time_span",
            "prospective",
        ],
    )
    .map_err(str::to_owned)?;
    serde_json::from_value(value).map_err(|_| "invalid scope contract".into())
}
fn deserialize_scope<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Scope, D::Error> {
    scope_value(Value::deserialize(d)?).map_err(D::Error::custom)
}
fn deserialize_annotated_scope<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Annotation<Scope>, D::Error> {
    match Annotation::<Value>::deserialize(d)? {
        Annotation::Value(v) => scope_value(v)
            .map(Annotation::Value)
            .map_err(D::Error::custom),
        Annotation::Unannotated => Ok(Annotation::Unannotated),
        Annotation::Undetermined => Ok(Annotation::Undetermined),
    }
}
fn deserialize_literal<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Literal, D::Error> {
    let value = Value::deserialize(d)?;
    exact_fields(
        &value,
        &[
            "value",
            "unit",
            "canonical_value",
            "canonical_unit",
            "context",
        ],
    )
    .map_err(D::Error::custom)?;
    serde_json::from_value(value).map_err(|_| D::Error::custom("invalid literal contract"))
}
fn required_nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}

fn text(value: &str, max: usize) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control),
        "invalid bounded contract metadata"
    );
    Ok(())
}
fn envelope(source: &EvidenceText, schema: u32, document: Uuid, evidence: Uuid) -> Result<()> {
    ensure!(
        schema == SCHEMA_VERSION,
        "unsupported evaluation schema version"
    );
    ensure!(
        !source.document_id.is_nil()
            && !source.evidence_id.is_nil()
            && source.document_id == document
            && source.evidence_id == evidence,
        "evaluation document/evidence mismatch"
    );
    ensure!(
        source.title.len() <= 1024 * 1024 && source.body.len() <= 1024 * 1024 - source.title.len(),
        "evaluation text exceeds 1 MiB"
    );
    Ok(())
}
pub(crate) fn span_key(span: &Span) -> (String, usize, usize) {
    (span.field.clone(), span.start, span.end)
}
pub(crate) fn contains(outer: &Span, inner: &Span) -> bool {
    outer.field == inner.field && outer.start <= inner.start && inner.end <= outer.end
}
pub(crate) fn overlaps(a: &Span, b: &Span) -> bool {
    a.field == b.field && a.start < b.end && b.start < a.end
}
fn regions(source: &EvidenceText, spans: &[Span]) -> Result<()> {
    ensure!(spans.len() <= 256, "too many annotation regions");
    for (i, s) in spans.iter().enumerate() {
        s.validate(&source.title, &source.body)?;
        ensure!(
            !spans[..i].iter().any(|p| overlaps(p, s)),
            "overlapping annotation regions"
        );
    }
    Ok(())
}
fn mentions<'a>(
    source: &EvidenceText,
    labels: &'a [MentionLabel],
    ids: &mut BTreeSet<String>,
    strict: bool,
) -> Result<BTreeMap<&'a str, &'a MentionLabel>> {
    ensure!(labels.len() <= 128, "too many evaluation mentions");
    let mut map = BTreeMap::new();
    for m in labels {
        text(&m.id, 128)?;
        ensure!(ids.insert(m.id.clone()), "duplicate local object ID");
        m.anchor.validate_binding(source)?;
        if strict {
            m.anchor.validate(source)?;
        }
        match (&m.identity, &m.category) {
            (Identity::NotEntity, None) => {}
            (Identity::NotEntity, Some(_)) | (_, None) => {
                anyhow::bail!("identity/category contradiction")
            }
            (_, Some(c)) => text(c, 128)?,
        }
        match &m.identity {
            Identity::Known {
                identifier,
                kb_snapshot,
            } => {
                text(&identifier.namespace, 2048)?;
                text(&identifier.value, 256)?;
                text(kb_snapshot, 256)?;
            }
            Identity::Nil { kb_snapshot } => text(kb_snapshot, 256)?,
            _ => {}
        }
        map.insert(m.id.as_str(), m);
    }
    Ok(map)
}
fn term(id: &str, anchor: &EvidenceAnchor, mentions: &BTreeMap<&str, &MentionLabel>) -> Result<()> {
    let m = mentions
        .get(id)
        .ok_or_else(|| anyhow::anyhow!("claim references unknown mention"))?;
    ensure!(
        !matches!(m.identity, Identity::NotEntity),
        "claim references non-entity"
    );
    ensure!(
        contains(&anchor.span, &m.anchor.span),
        "claim term outside evidence anchor"
    );
    Ok(())
}
fn scope(s: &Scope) -> Result<()> {
    if let (Some(start), Some(end)) = (s.valid_from, s.valid_to) {
        ensure!(start < end, "invalid temporal interval");
    }
    if let Some(event) = s.event_time {
        ensure!(
            s.valid_from.is_none_or(|a| a <= event) && s.valid_to.is_none_or(|b| event < b),
            "event outside temporal interval"
        );
    }
    ensure!(
        s.time_span.is_some()
            || (s.event_time.is_none() && s.valid_from.is_none() && s.valid_to.is_none()),
        "temporal value requires an evidence span"
    );
    Ok(())
}
fn literal(l: &Literal) -> Result<()> {
    text(&l.value, 1024)?;
    ensure!(
        l.unit.len() <= 128
            && l.context.len() <= 1024
            && l.canonical_value.is_some() == l.canonical_unit.is_some(),
        "invalid literal/canonical quantity"
    );
    if let (Some(v), Some(u)) = (&l.canonical_value, &l.canonical_unit) {
        text(v, 1024)?;
        text(u, 128)?;
    }
    Ok(())
}
fn annotation(
    source: &EvidenceText,
    a: &EvidenceAnchor,
    c: &ClaimAnnotation,
    ms: &BTreeMap<&str, &MentionLabel>,
    strict: bool,
) -> Result<()> {
    a.validate_binding(source)?;
    if strict {
        a.validate(source)?;
    }
    if let Some(id) = c.subject.value() {
        term(id, a, ms)?;
    }
    if let Some(p) = c.predicate.value() {
        text(p, 128)?;
    }
    if let Some(object) = c.object.value() {
        match object {
            ClaimObject::Mention(id) => term(id, a, ms)?,
            ClaimObject::Literal(l) => literal(l)?,
        }
    }
    if let Some(m) = c.modality.value() {
        ensure!(!m.is_empty() && m.len() <= 8, "invalid modality stack");
    }
    if let Some(Some(id)) = c.attribution.value() {
        term(id, a, ms)?;
    }
    let mut spans = vec![];
    if let Some(s) = c.scope.value() {
        scope(s)?;
        spans.extend(s.time_span.iter());
    }
    if let Some(conditions) = c.conditions.value() {
        ensure!(conditions.len() <= 32, "too many conditions");
        let mut seen = BTreeSet::new();
        for s in conditions {
            ensure!(seen.insert(span_key(s)), "duplicate condition");
            spans.push(s);
        }
    }
    for s in spans {
        ensure!(contains(&a.span, s), "claim scope/condition outside anchor");
        if strict {
            s.validate(&source.title, &source.body)?;
        }
    }
    Ok(())
}
/// Canonical claim content references span coordinates, never caller-local IDs.
pub(crate) fn claim_key(
    a: &EvidenceAnchor,
    c: &ClaimContent,
    ms: &BTreeMap<&str, &MentionLabel>,
) -> Result<String> {
    let mut conditions = c.conditions.clone();
    conditions.sort_by_key(span_key);
    let term_key = |id: &str| -> Result<_> {
        let m = ms
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("unknown claim reference"))?;
        Ok(span_key(&m.anchor.span))
    };
    let object = match &c.object {
        ClaimObject::Mention(id) => serde_json::json!({"mention":term_key(id)?}),
        ClaimObject::Literal(l) => serde_json::json!({"literal":l}),
    };
    Ok(serde_json::to_string(&(
        span_key(&a.span),
        term_key(&c.subject)?,
        &c.predicate,
        object,
        c.polarity,
        &c.modality,
        c.attribution.as_deref().map(term_key).transpose()?,
        &c.scope,
        conditions,
    ))?)
}
impl Gold {
    pub fn validate(&self, source: &EvidenceText) -> Result<()> {
        envelope(
            source,
            self.schema_version,
            self.document_id,
            self.evidence_id,
        )?;
        text(&self.provenance.actor_id, 128)?;
        text(&self.provenance.method, 256)?;
        text(&self.provenance.version, 128)?;
        if let Some(a) = &self.provenance.attestation_reference {
            text(a, 2000)?;
        }
        regions(source, &self.coverage.mentions)?;
        regions(source, &self.coverage.claims)?;
        let mut ids = BTreeSet::new();
        let ms = mentions(source, &self.mentions, &mut ids, true)?;
        let mut unique = BTreeSet::new();
        for m in &self.mentions {
            ensure!(
                unique.insert(span_key(&m.anchor.span)),
                "multiple gold labels at one mention span; adjudication required"
            );
        }
        ensure!(self.claims.len() <= 128, "too many gold claims");
        let mut unique_claims = BTreeSet::new();
        for c in &self.claims {
            text(&c.id, 128)?;
            ensure!(ids.insert(c.id.clone()), "duplicate local object ID");
            annotation(source, &c.anchor, &c.content, &ms, true)?;
            match c.completeness {
                Completeness::Complete => {
                    let content = c
                        .content
                        .as_complete()
                        .ok_or_else(|| anyhow::anyhow!("incomplete claim marked complete"))?;
                    ensure!(
                        unique_claims.insert(claim_key(&c.anchor, &content, &ms)?),
                        "duplicate equivalent gold claim"
                    );
                }
                Completeness::Partial => ensure!(
                    c.content.as_complete().is_none() && !c.content.all_undetermined(),
                    "partial claim must preserve incomplete annotation"
                ),
                Completeness::Undetermined => ensure!(
                    c.content.all_undetermined(),
                    "undetermined claim has contradictory values"
                ),
            }
        }
        // A partial/unknown region cannot also promise exhaustive claim labels.
        for c in self
            .claims
            .iter()
            .filter(|c| c.completeness != Completeness::Complete)
        {
            ensure!(
                !self
                    .claims
                    .iter()
                    .any(|full| full.completeness == Completeness::Complete
                        && overlaps(&full.anchor.span, &c.anchor.span)),
                "complete and incomplete claim anchors overlap; split annotation scope"
            );
        }
        Ok(())
    }
}
impl Prediction {
    pub fn validate(&self, source: &EvidenceText) -> Result<()> {
        self.validate_structure(source, true)
    }
    /// Scoring accepts invalid quotes as observable prediction errors, never gold.
    pub(crate) fn validate_structure(&self, source: &EvidenceText, strict: bool) -> Result<()> {
        envelope(
            source,
            self.schema_version,
            self.document_id,
            self.evidence_id,
        )?;
        text(&self.method, 256)?;
        text(&self.version, 128)?;
        let mut ids = BTreeSet::new();
        let ms = mentions(source, &self.mentions, &mut ids, strict)?;
        ensure!(self.claims.len() <= 128, "too many predicted claims");
        for c in &self.claims {
            text(&c.id, 128)?;
            ensure!(ids.insert(c.id.clone()), "duplicate local object ID");
            annotation(
                source,
                &c.anchor,
                &ClaimAnnotation::complete(c.content.clone()),
                &ms,
                strict,
            )?;
        }
        Ok(())
    }
}
