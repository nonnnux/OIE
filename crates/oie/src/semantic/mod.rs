//! Evidence-bounded interpretations; candidates and reviewed decisions are separate.
pub mod extract;
pub mod read;
pub mod resolve;
pub mod store;

use crate::knowledge::{Identifier, stable_id};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SCHEMA_VERSION: u32 = 1;
pub const EXTRACTOR_ID: &str = "oie.deterministic_semantics";
pub const EXTRACTOR_VERSION: &str = "1.0.1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub field: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
}
impl Span {
    pub fn new(field: &str, text: &str, start: usize, end: usize) -> Result<Self> {
        let value = text
            .get(start..end)
            .ok_or_else(|| anyhow::anyhow!("span is not a valid UTF-8 byte range"))?;
        ensure!(start < end, "empty spans are not evidence");
        Ok(Self {
            field: field.into(),
            start,
            end,
            text: value.into(),
        })
    }
    pub fn validate(&self, title: &str, body: &str) -> Result<()> {
        let text = match self.field.as_str() {
            "title" => title,
            "body" => body,
            _ => anyhow::bail!("unsupported representation field"),
        };
        ensure!(
            text.get(self.start..self.end) == Some(self.text.as_str()) && self.start < self.end,
            "evidence span mismatch"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alias {
    pub text: String,
    pub language: Option<String>,
    pub valid_from: Option<DateTime<Utc>>,
    pub valid_to: Option<DateTime<Utc>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntity {
    pub identifier: Option<Identifier>,
    pub category: String,
    pub aliases: Vec<Alias>,
    #[serde(default)]
    pub context: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub public_person: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub revision: String,
    pub entities: Vec<CatalogEntity>,
    #[serde(default)]
    pub allow_public_persons: bool,
    #[serde(default)]
    pub person_review_basis: String,
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.revision.is_empty() && self.revision.len() <= 128 && self.entities.len() <= 256,
            "bounded catalog revision/entities required"
        );
        let mut keys = std::collections::BTreeSet::new();
        for e in &self.entities {
            ensure!(
                e.public_person || !e.category.to_lowercase().contains("person"),
                "person categories require explicit public-person classification"
            );
            ensure!(
                keys.insert(if let Some(id) = &e.identifier {
                    stable_id("catalog-id", &(&id.namespace, &id.value))?
                } else {
                    stable_id("lexicon-entry", &(&e.category, &e.aliases))?
                }),
                "duplicate catalog identity"
            );
            ensure!(
                !e.category.is_empty()
                    && e.category.len() <= 128
                    && !e.aliases.is_empty()
                    && e.aliases.len() <= 32
                    && e.context.len() <= 16
                    && e.sources.len() <= 16,
                "invalid catalog entry"
            );
            ensure!(
                !e.public_person
                    || !self.allow_public_persons
                    || !self.person_review_basis.trim().is_empty(),
                "public-person processing requires an explicit necessity/permission review"
            );
            for alias in &e.aliases {
                ensure!(
                    !alias.text.trim().is_empty()
                        && alias.text.len() <= 256
                        && !alias.text.chars().any(char::is_control),
                    "invalid catalog alias"
                );
                if let (Some(a), Some(b)) = (alias.valid_from, alias.valid_to) {
                    ensure!(a < b, "invalid historical alias interval");
                }
            }
            for text in e.context.iter().chain(&e.sources) {
                ensure!(
                    !text.is_empty() && text.len() <= 256,
                    "invalid contextual signal"
                );
            }
        }
        Ok(())
    }
    pub fn fingerprint(&self) -> Result<String> {
        Ok(crate::normalize::sha256(&serde_json::to_vec(self)?))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Mention {
    pub local_id: String,
    pub span: Span,
    pub normalized: String,
    pub context: Span,
    pub categories: Vec<String>,
    pub language: String,
    pub personal: bool,
    pub reported_identifier: Option<Span>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Candidate {
    pub local_id: String,
    pub mention_id: String,
    pub entity_key: String,
    pub identifier: Option<Identifier>,
    pub category: String,
    pub rank: usize,
    pub state: String,
    pub signals: Vec<String>,
    pub identity_span: Option<Span>,
    pub public_person: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Literal {
    pub value: String,
    pub unit: String,
    pub canonical_value: Option<String>,
    pub canonical_unit: Option<String>,
    pub context: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Scope {
    pub event_time: Option<DateTime<Utc>>,
    pub valid_from: Option<DateTime<Utc>>,
    pub valid_to: Option<DateTime<Utc>>,
    pub time_span: Option<Span>,
    pub prospective: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Claim {
    pub local_id: String,
    pub span: Span,
    pub subject: String,
    pub object: Option<String>,
    pub literal: Option<Literal>,
    pub predicate: String,
    pub polarity: bool,
    pub modality: String,
    pub modality_stack: Vec<String>,
    pub attribution: Option<String>,
    pub scope: Scope,
    pub assertion_type: String,
    pub verification: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Interpretation {
    pub mentions: Vec<Mention>,
    pub candidates: Vec<Candidate>,
    pub claims: Vec<Claim>,
    pub unsupported_sentences: usize,
}
impl Interpretation {
    pub fn validate(&self, title: &str, body: &str) -> Result<()> {
        ensure!(
            self.mentions.len() <= 128 && self.candidates.len() <= 1024 && self.claims.len() <= 128,
            "interpretation exceeds object budget"
        );
        let mut ids = std::collections::BTreeSet::new();
        for m in &self.mentions {
            m.span.validate(title, body)?;
            m.context.validate(title, body)?;
            ensure!(
                m.normalized == extract::normalized(&m.span.text),
                "mention normalization mismatch"
            );
            ensure!(
                m.context.field == m.span.field
                    && m.context.start <= m.span.start
                    && m.context.end >= m.span.end,
                "mention context mismatch"
            );
            if let Some(s) = &m.reported_identifier {
                s.validate(title, body)?;
                ensure!(
                    s.field == m.span.field && s.start == m.span.end + 1,
                    "identity marker outside mention context"
                );
            }
            ensure!(ids.insert(m.local_id.clone()), "duplicate mention ID");
        }
        let mentions = ids.clone();
        for c in &self.candidates {
            ensure!(
                mentions.contains(&c.mention_id) && ids.insert(c.local_id.clone()),
                "candidate reference/ID mismatch"
            );
            if let Some(s) = &c.identity_span {
                s.validate(title, body)?;
            }
        }
        for c in &self.claims {
            c.span.validate(title, body)?;
            ensure!(
                mentions.contains(&c.subject)
                    && c.object.as_ref().is_none_or(|id| mentions.contains(id))
                    && c.attribution
                        .as_ref()
                        .is_none_or(|id| mentions.contains(id))
                    && (c.object.is_some() != c.literal.is_some())
                    && ids.insert(c.local_id.clone()),
                "claim reference/ID mismatch"
            );
            ensure!(
                matches!(
                    c.modality.as_str(),
                    "asserted" | "intention" | "possibility" | "denial" | "rumor" | "quotation"
                ) && c.assertion_type == "reported_claim_candidate"
                    && c.verification == "unverified",
                "unsupported assertion promotion/modality"
            );
            ensure!(
                !c.modality_stack.is_empty()
                    && c.modality_stack.len() <= 3
                    && c.modality_stack.first() == Some(&c.modality)
                    && c.modality_stack.iter().all(|m| matches!(
                        m.as_str(),
                        "asserted" | "intention" | "possibility" | "denial" | "rumor" | "quotation"
                    )),
                "modality nesting must preserve attribution scope"
            );
            for id in [&c.subject]
                .into_iter()
                .chain(c.object.iter())
                .chain(c.attribution.iter())
            {
                let m = self.mentions.iter().find(|m| &m.local_id == id).unwrap();
                ensure!(
                    m.span.field == c.span.field
                        && c.span.start <= m.span.start
                        && c.span.end >= m.span.end,
                    "claim term outside evidence span"
                );
            }
            if let Some(t) = &c.scope.time_span {
                t.validate(title, body)?;
                ensure!(
                    t.field == c.span.field && t.start >= c.span.start && t.end <= c.span.end,
                    "time scope outside evidence"
                );
            }
            ensure!(extract::validate_scope(&c.scope), "unsupported time scope");
            if let Some(literal) = &c.literal {
                let canonical = extract::canonical_quantity(&literal.value, &literal.unit);
                ensure!(
                    c.span.text.contains(&literal.value)
                        && c.span.text.contains(&literal.unit)
                        && (literal.context == "employment"
                            || c.span.text.contains(&literal.context))
                        && literal.canonical_value == canonical.as_ref().map(|c| c.0.clone())
                        && literal.canonical_unit == canonical.map(|c| c.1),
                    "literal grounding/conversion mismatch"
                );
            }
        }
        Ok(())
    }
    pub fn object_id(run: &str, local: &str) -> Result<String> {
        stable_id("semantic-object", &(SCHEMA_VERSION, run, local))
    }
}

pub trait SemanticExtractor: Send + Sync {
    fn identity(&self) -> (&'static str, &'static str);
    fn extract(
        &self,
        title: &str,
        body: &str,
        source: &str,
        synthetic: bool,
        config: &Config,
    ) -> Result<Interpretation>;
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Correlation {
    pub kind: String,
    pub reasons: Vec<String>,
    pub independence: String,
    pub state: String,
}

pub fn checked_object(value: &Value, kind: &str) -> Result<()> {
    ensure!(value["kind"] == kind, "semantic object kind mismatch");
    Ok(())
}
