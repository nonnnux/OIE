use anyhow::Result;
use oie::{
    collector::HttpCollector,
    config::Registry,
    knowledge::{ClaimInput, EvidenceAnchor, Identifier, MentionSpec},
    pipeline::ingest,
    storage::PgRepository,
};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

pub fn registry(server: &crate::common::FixtureServer, id: &str, path: &str) -> Registry {
    let mut registry: Registry =
        toml::from_str(include_str!("../../../../config/sources.example.toml")).unwrap();
    let mut source = registry.sources.remove(1);
    source.id = id.into();
    source.name = format!("CC0 synthetic {id}");
    source.url = server.url(path);
    source.min_interval_ms = 1;
    registry.sources = vec![source];
    registry.http.max_attempts = 1;
    registry.http.retry_base_ms = 1;
    registry
}
pub async fn collect(repo: &PgRepository, registry: &Registry) -> Result<()> {
    let http = HttpCollector::new(&registry.user_agent, registry.http.clone())?;
    ingest(repo, &http, &registry.sources[0]).await?;
    Ok(())
}
pub async fn seed(repo: &PgRepository) -> Result<crate::common::FixtureServer> {
    let server = crate::common::FixtureServer::start().await;
    for (source, items) in [
        (
            "a",
            vec![
                (
                    "initial",
                    "Synthetic CC0: 알파 Alpha supplies Beta on 2024-01-01; status yes.",
                ),
                (
                    "correction",
                    "Synthetic CC0: 알파 Alpha does not supply Beta; source correction.",
                ),
                (
                    "ambiguous",
                    "Synthetic CC0: Shared links Beta; identity ambiguous.",
                ),
            ],
        ),
        (
            "b",
            vec![
                (
                    "opposite",
                    "Synthetic CC0: Alpha does not supply Beta; status no.",
                ),
                (
                    "repeat",
                    "Synthetic CC0: Alpha supplies Beta; repetition of source A.",
                ),
                (
                    "independent",
                    "Synthetic CC0: Alpha supplies Beta; separately authored original observation.",
                ),
            ],
        ),
    ] {
        let data = json!({"items":items.into_iter().map(|(id,body)|json!({"id":id,"title":format!("Synthetic {source} {id}"),"body":body,"published_at":"2025-01-01T00:00:00Z"})).collect::<Vec<_>>()});
        let path = format!("/{source}.json");
        server.set(
            &path,
            vec![crate::common::Reply::new(200, serde_json::to_vec(&data)?)],
        );
        collect(repo, &registry(&server, source, &path)).await?;
    }
    Ok(server)
}
pub async fn anchor(pool: &PgPool, source: &str, key: &str) -> Result<EvidenceAnchor> {
    let (id,body):(Uuid,String)=sqlx::query_as("SELECT e.id,d.body FROM document_evidence e JOIN documents d ON d.id=e.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE r.source_id=$1 AND e.source_item_key=$2 ORDER BY e.observed_at DESC LIMIT 1")
        .bind(source).bind(key).fetch_one(pool).await?;
    Ok(EvidenceAnchor {
        evidence_id: id,
        quote: body,
        stance: "supports".into(),
        independence: "unknown".into(),
        lineage_key: None,
        origin_evidence_id: None,
        review_basis: String::new(),
    })
}
pub fn mention(name: &str, id: &str) -> MentionSpec {
    MentionSpec {
        text: name.into(),
        category: "synthetic_organization".into(),
        language: Some("en".into()),
        identifier: Some(Identifier {
            namespace: "fixture".into(),
            value: id.into(),
        }),
        candidates: vec![],
    }
}
pub fn claim(source: &str, key: &str, anchor: EvidenceAnchor) -> ClaimInput {
    ClaimInput {
        source_id: source.into(),
        external_key: key.into(),
        subject: mention("Alpha", "alpha"),
        predicate: "supplies".into(),
        object: mention("Beta", "beta"),
        polarity: true,
        assertion_type: "reported_claim".into(),
        method: "explicit_synthetic_fixture_v1".into(),
        event_time: None,
        valid_from: None,
        valid_to: None,
        supersedes: None,
        revision_reason: "initial".into(),
        reported_event_key: None,
        evidence: vec![anchor],
        review: None,
    }
}
