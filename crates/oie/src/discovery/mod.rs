//! Policy-scoped discovery quarantine; never inserts or activates collection sources.
pub mod parse;
pub mod store;
pub mod worker;
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub seeds: Vec<Url>,
    pub allowed_prefixes: Vec<Url>,
    pub public_access: bool,
    pub inspection_license_basis: String,
    pub access_review: String,
    pub reviewed_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub max_depth: u32,
    pub max_requests: u32,
    pub max_jobs: u32,
    pub min_interval_ms: u64,
    #[serde(default)]
    pub fixture: bool,
    #[serde(default)]
    pub directory_sitemap_only: bool,
}
impl Scope {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.public_access
                && !self.inspection_license_basis.trim().is_empty()
                && !self.access_review.trim().is_empty()
                && self.inspection_license_basis.len() <= 2000
                && self.access_review.len() <= 2000,
            "dated public discovery-inspection review required"
        );
        ensure!(
            self.reviewed_at <= Utc::now()
                && self.expires_at > Utc::now()
                && self.expires_at > self.reviewed_at
                && self.expires_at - self.reviewed_at <= chrono::Duration::days(31),
            "invalid discovery policy dates"
        );
        ensure!(
            (1..=32).contains(&self.seeds.len())
                && (1..=32).contains(&self.allowed_prefixes.len())
                && self.max_depth <= 8
                && (1..=10000).contains(&self.max_requests)
                && (1..=10000).contains(&self.max_jobs)
                && self.max_jobs as usize >= self.seeds.len()
                && self.min_interval_ms <= 120000,
            "invalid discovery limits"
        );
        ensure!(
            self.fixture || self.min_interval_ms >= 1000,
            "public discovery interval must be at least one second"
        );
        for u in self.seeds.iter().chain(&self.allowed_prefixes) {
            canonical(u.as_str(), self.fixture)?;
            if self.fixture {
                ensure!(
                    matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")),
                    "fixture policy may only authorize explicit loopback hosts"
                );
            }
            ensure!(
                u.query().is_none(),
                "seed/scope query strings are not supported"
            );
        }
        ensure!(
            self.seeds.iter().all(|u| self.allows(u)),
            "seed outside authorized inspection scope"
        );
        Ok(())
    }
    pub fn allows(&self, url: &Url) -> bool {
        self.allowed_prefixes.iter().any(|p| {
            p.origin() == url.origin()
                && (url.path() == p.path()
                    || (p.path().ends_with('/') && url.path().starts_with(p.path())))
        })
    }
}
pub fn canonical(input: &str, fixture: bool) -> Result<Url> {
    let mut url = Url::parse(input)?;
    url.set_fragment(None);
    crate::config::validate_url(&url)?;
    let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        ensure!(
            crate::policy::public_address(ip) || (fixture && ip.is_loopback()),
            "private discovery destination"
        );
    }
    ensure!(
        fixture || host != "localhost",
        "fixture host forbidden in real policy"
    );
    ensure!(
        url.port().is_none() || fixture || matches!(url.port(), Some(80 | 443)),
        "nonstandard public port requires a separate reviewed transport"
    );
    ensure!(input.len() <= 2048, "discovery URL too long");
    let path = url.path().to_ascii_lowercase();
    ensure!(
        !["%2e", "%2f", "%5c", "%25", "%00"]
            .iter()
            .any(|p| path.contains(p)),
        "ambiguous encoded path is not inspected"
    );
    ensure!(
        !path.split('/').any(|p| [
            "login", "signin", "logout", "oauth", "accounts", "profile", "profiles", "users"
        ]
        .contains(&p)),
        "personal/authentication endpoints are outside discovery"
    );
    for (key, _) in url.query_pairs() {
        let k = key.to_lowercase();
        ensure!(
            ![
                "token", "key", "password", "secret", "session", "auth", "cookie", "email"
            ]
            .iter()
            .any(|v| k.contains(v)),
            "sensitive URL parameters are not collected"
        );
    }
    Ok(url)
}
