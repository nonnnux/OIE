use std::{collections::HashSet, path::Path};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub user_agent: String,
    #[serde(default)]
    pub http: HttpSettings,
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HttpSettings {
    pub timeout_ms: u64,
    pub max_response_bytes: usize,
    pub max_attempts: u32,
    pub retry_base_ms: u64,
    pub max_retry_wait_secs: u64,
    pub max_rate_wait_ms: u64,
    pub allow_loopback_fixtures: bool,
}

impl Default for HttpSettings {
    fn default() -> Self {
        Self {
            timeout_ms: 15_000,
            max_response_bytes: 4 * 1024 * 1024,
            max_attempts: 3,
            retry_base_ms: 500,
            max_retry_wait_secs: 60,
            max_rate_wait_ms: 30_000,
            allow_loopback_fixtures: false,
        }
    }
}

impl HttpSettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=120_000).contains(&self.max_rate_wait_ms),
            "invalid rate wait budget"
        );
        ensure!(
            (10..=120_000).contains(&self.timeout_ms),
            "invalid HTTP timeout"
        );
        ensure!(
            (128..=16 * 1024 * 1024).contains(&self.max_response_bytes),
            "invalid response byte limit"
        );
        ensure!(
            (1..=5).contains(&self.max_attempts),
            "invalid retry attempts"
        );
        ensure!(
            (1..=10_000).contains(&self.retry_base_ms),
            "invalid retry backoff"
        );
        ensure!(
            (1..=3600).contains(&self.max_retry_wait_secs),
            "invalid retry wait budget"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub url: Url,
    pub enabled: bool,
    pub min_interval_ms: u64,
    pub policy: AccessPolicy,
    pub collector: CollectorConfig,
    #[serde(default = "uncategorized")]
    pub category: String,
    pub expected_update: Option<String>,
    pub schedule: Option<Schedule>,
}

fn uncategorized() -> String {
    "uncategorized".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Schedule {
    pub interval_secs: u64,
    pub freshness_secs: u64,
    pub lease_secs: u64,
    pub run_timeout_secs: u64,
    pub max_attempts: u32,
    pub retry_base_secs: u64,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            interval_secs: 3600,
            freshness_secs: 7200,
            lease_secs: 60,
            run_timeout_secs: 300,
            max_attempts: 3,
            retry_base_secs: 30,
        }
    }
}

impl Schedule {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=31_536_000).contains(&self.interval_secs),
            "invalid collection interval"
        );
        ensure!(
            (1..=31_536_000).contains(&self.freshness_secs),
            "invalid freshness expectation"
        );
        ensure!(
            (1..=600).contains(&self.lease_secs),
            "invalid lease duration"
        );
        ensure!(
            (1..=3600).contains(&self.run_timeout_secs),
            "invalid run timeout"
        );
        ensure!(
            (1..=5).contains(&self.max_attempts),
            "invalid job retry count"
        );
        ensure!(
            (1..=3600).contains(&self.retry_base_secs),
            "invalid job retry backoff"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessPolicy {
    pub public_access: bool,
    pub license: String,
    pub access_review: String,
    pub reviewed_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CollectorConfig {
    Rss,
    Json {
        items_pointer: String,
        title_pointer: String,
        body_pointer: String,
        id_pointer: Option<String>,
        url_pointer: Option<String>,
        published_at_pointer: Option<String>,
        modified_at_pointer: Option<String>,
        #[serde(default)]
        timestamp_format: TimestampFormat,
    },
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimestampFormat {
    #[default]
    Rfc3339,
    UnixMilliseconds,
}

impl Registry {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).context("cannot read registry")?;
        let registry: Self = toml::from_str(&text).map_err(|error: toml::de::Error| {
            anyhow::anyhow!(
                "invalid registry TOML at byte range {:?}; check syntax and supported fields",
                error.span()
            )
        })?;
        registry.validate()?;
        Ok(registry)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.user_agent.starts_with("OIE/") && self.user_agent.is_ascii(),
            "user_agent must identify OIE/<version>"
        );
        reqwest::header::HeaderValue::from_str(&self.user_agent).context("invalid user agent")?;
        self.http.validate()?;
        let mut ids = HashSet::new();
        for source in &self.sources {
            source.validate()?;
            ensure!(ids.insert(&source.id), "duplicate source ID");
        }
        Ok(())
    }
}

pub fn validate_url(url: &Url) -> Result<()> {
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
        "URL must be HTTP(S)"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "URL credentials are forbidden"
    );
    ensure!(url.fragment().is_none(), "URL fragments are forbidden");
    for (key, _) in url.query_pairs() {
        ensure!(
            !matches!(
                key.to_ascii_lowercase().as_str(),
                "key"
                    | "api_key"
                    | "apikey"
                    | "token"
                    | "access_token"
                    | "password"
                    | "secret"
                    | "signature"
                    | "authorization"
            ),
            "credential query parameters are forbidden"
        );
    }
    Ok(())
}

fn validate_pointer(pointer: &str) -> Result<()> {
    ensure!(
        pointer.is_empty() || pointer.starts_with('/'),
        "JSON pointers must be RFC 6901 paths"
    );
    let mut chars = pointer.chars();
    while let Some(c) = chars.next() {
        if c == '~' {
            ensure!(
                matches!(chars.next(), Some('0' | '1')),
                "invalid JSON pointer escape"
            );
        }
    }
    Ok(())
}

impl Source {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.category.trim().is_empty() && self.category.len() <= 128,
            "invalid category"
        );
        if let Some(schedule) = &self.schedule {
            schedule.validate()?;
        }
        ensure!(
            !self.id.is_empty()
                && self.id.len() <= 64
                && self
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "invalid source ID"
        );
        ensure!(!self.name.trim().is_empty(), "source name is required");
        validate_url(&self.url)?;
        ensure!(
            (1..=3_600_000).contains(&self.min_interval_ms),
            "invalid source rate interval"
        );
        ensure!(
            self.policy.public_access,
            "source must be authorized for public collection"
        );
        ensure!(
            !self.policy.license.trim().is_empty() && !self.policy.access_review.trim().is_empty(),
            "license and access review are required"
        );
        if let CollectorConfig::Json {
            items_pointer,
            title_pointer,
            body_pointer,
            id_pointer,
            url_pointer,
            published_at_pointer,
            modified_at_pointer,
            ..
        } = &self.collector
        {
            for pointer in [
                Some(items_pointer),
                Some(title_pointer),
                Some(body_pointer),
                id_pointer.as_ref(),
                url_pointer.as_ref(),
                published_at_pointer.as_ref(),
                modified_at_pointer.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                validate_pointer(pointer)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_is_valid_and_policy_is_required() {
        let registry: Registry =
            toml::from_str(include_str!("../../../config/sources.example.toml")).unwrap();
        registry.validate().unwrap();
        let mut invalid = registry.clone();
        invalid.sources[0].policy.public_access = false;
        assert!(invalid.validate().is_err());
        invalid = registry.clone();
        invalid.sources.push(invalid.sources[0].clone());
        assert!(invalid.validate().is_err());
        invalid = registry;
        invalid.http.max_attempts = 0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn rejects_credentials_and_invalid_pointers() {
        for url in [
            "https://user:pass@example.org",
            "https://example.org/?api_key=secret",
            "file:///etc/passwd",
            "https://example.org/#fragment",
        ] {
            assert!(validate_url(&Url::parse(url).unwrap()).is_err());
        }
        assert!(validate_pointer("items").is_err());
        assert!(validate_pointer("/bad~2key").is_err());
        assert!(validate_pointer("/a~1b/~0key").is_ok());
    }
}
