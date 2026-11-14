use anyhow::{Result, ensure};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationshipKind {
    ReportedClaim,
    VerifiedFact,
    InferredRelationship,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceRelationship {
    pub id: Uuid,
    pub subject: String,
    pub predicate: String,
    pub object: String,
    pub kind: RelationshipKind,
    pub evidence_ids: Vec<Uuid>,
    pub method: String,
    pub recorded_at: DateTime<Utc>,
    pub valid_from: Option<DateTime<Utc>>,
    pub valid_to: Option<DateTime<Utc>>,
}

impl EvidenceRelationship {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [&self.subject, &self.predicate, &self.object, &self.method]
                .iter()
                .all(|s| !s.trim().is_empty()),
            "relationship terms and method are required"
        );
        ensure!(
            !self.evidence_ids.is_empty(),
            "relationship evidence is required"
        );
        if let (Some(start), Some(end)) = (self.valid_from, self.valid_to) {
            ensure!(start <= end, "invalid relationship validity interval");
        }
        Ok(())
    }
}

/// Adapters must validate this contract and resolve evidence IDs before writing.
#[async_trait]
pub trait GraphStore: Send + Sync {
    async fn put_relationship(&self, relationship: &EvidenceRelationship) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relationships_need_evidence_and_consistent_times() {
        let now = Utc::now();
        let mut relationship = EvidenceRelationship {
            id: Uuid::new_v4(),
            subject: "a".into(),
            predicate: "related_to".into(),
            object: "b".into(),
            kind: RelationshipKind::InferredRelationship,
            evidence_ids: vec![],
            method: "explicit test".into(),
            recorded_at: now,
            valid_from: None,
            valid_to: None,
        };
        assert!(relationship.validate().is_err());
        relationship.evidence_ids.push(Uuid::new_v4());
        relationship.validate().unwrap();
        relationship.valid_from = Some(now);
        relationship.valid_to = Some(now - chrono::Duration::seconds(1));
        assert!(relationship.validate().is_err());
    }
}
