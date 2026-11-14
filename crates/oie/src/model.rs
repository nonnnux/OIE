use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct RawResponse {
    pub id: Uuid,
    pub url: String,
    pub requested_at: DateTime<Utc>,
    pub received_at: DateTime<Utc>,
    pub status: Option<u16>,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    pub body_sha256: String,
    pub body_complete: bool,
    pub error_code: Option<&'static str>,
    pub remote_addr: Option<String>,
}

#[derive(Debug)]
pub enum RequestSlot {
    Ready(Uuid),
    Wait(std::time::Duration),
    Blocked,
}

#[derive(Debug)]
pub struct LeasedRun {
    pub id: Uuid,
    pub source: crate::config::Source,
}

#[derive(Debug, Clone)]
pub struct NormalizedDocument {
    pub title: String,
    pub body: String,
    pub content_sha256: String,
    pub item_locator: String,
    pub source_item_key: Option<String>,
    pub reported_url: Option<String>,
    pub reported_published_at: Option<DateTime<Utc>>,
    pub reported_modified_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IngestStats {
    pub seen: usize,
    pub inserted: usize,
    pub duplicates: usize,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct DocumentView {
    pub id: Uuid,
    pub title: String,
    pub body: String,
    pub content_sha256: String,
    pub normalization_version: i16,
    pub epistemic_status: String,
    pub first_ingested_at: DateTime<Utc>,
    pub evidence_count: i64,
    pub provenance: serde_json::Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchQuery {
    #[serde(default)]
    pub q: String,
    pub source: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

impl SearchQuery {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.q.chars().count() <= 256, "query is too long");
        anyhow::ensure!(!self.q.contains('\0'), "query contains NUL");
        anyhow::ensure!(
            (1..=100).contains(&self.limit.unwrap_or(20)),
            "limit must be 1..100"
        );
        anyhow::ensure!(
            (0..=10_000).contains(&self.offset.unwrap_or(0)),
            "offset must be 0..10000"
        );
        if let Some(source) = &self.source {
            anyhow::ensure!(
                !source.is_empty()
                    && source.len() <= 64
                    && source
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                "invalid source filter"
            );
        }
        Ok(())
    }
}
