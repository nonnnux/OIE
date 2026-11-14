use anyhow::Result;
use oie::{
    semantic::{self, extract::RuleExtractor, store},
    storage::PgRepository,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

pub const POSITIVE: &str =
    "Atlas [id=fixture|atlas-org] acquired Beryl [id=fixture|beryl] in 2024.";
pub const NEGATIVE: &str =
    "Atlas [id=fixture|atlas-org] did not acquire Beryl [id=fixture|beryl] in 2024.";
pub fn config() -> semantic::Config {
    serde_json::from_str(include_str!("../../../../config/semantics.example.json")).unwrap()
}
pub async fn seed(repo: &PgRepository) -> Result<crate::common::FixtureServer> {
    let server = crate::common::FixtureServer::start().await;
    for (source, body) in [
        ("a", POSITIVE),
        ("b", NEGATIVE),
        ("c", POSITIVE),
        ("d", POSITIVE),
        (
            "e",
            "Atlas Annex [id=fixture|atlas-org-alt] acquired Beryl [id=fixture|beryl] in 2024.",
        ),
        (
            "f",
            "Mira Vale [id=fixture|mira-vale] links Beryl [id=fixture|beryl].",
        ),
    ] {
        let path = format!("/semantic-{source}.json");
        server.set(&path,vec![crate::common::Reply::new(200,serde_json::to_vec(&json!({"items":[{"id":"notice","title":format!("Synthetic notice {source}"),"body":body,"published_at":"2001-01-01T00:00:00Z"}]}))?)]);
        crate::graph_fixture::collect(
            repo,
            &crate::graph_fixture::registry(&server, &format!("semantic-{source}"), &path),
        )
        .await?;
    }
    Ok(server)
}
pub async fn evidence(pool: &PgPool, source: &str) -> Result<Uuid> {
    Ok(sqlx::query_scalar("SELECT e.id FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE r.source_id=$1 ORDER BY e.observed_at DESC LIMIT 1").bind(format!("semantic-{source}")).fetch_one(pool).await?)
}
pub async fn interpret(pool: &PgPool, source: &str) -> Result<String> {
    store::interpret(
        pool,
        evidence(pool, source).await?,
        &config(),
        &RuleExtractor,
        None,
        "initial",
    )
    .await
}
pub async fn approve(pool: &PgPool, run: &str) -> Result<String> {
    store::review_run(
        pool,
        &store::RunReview {
            run_id: run.into(),
            decision: "approved".into(),
            basis:
                "Accept the exact synthetic fixture interpretation; no real-world truth is asserted"
                    .into(),
            supersedes: None,
        },
    )
    .await
}
pub async fn resolve_all(pool: &PgPool, run: &str) -> Result<Vec<String>> {
    let candidates:Vec<(String,String)>=sqlx::query_as("SELECT id,parent_id FROM semantic_objects WHERE run_id=$1 AND kind='candidate' AND payload->>'state'='candidate' ORDER BY id").bind(run).fetch_all(pool).await?;
    let mut ids = Vec::new();
    for (candidate, mention) in candidates {
        ids.push(
            store::review_resolution(
                pool,
                &store::ResolutionReview {
                    mention_id: mention,
                    candidate_id: Some(candidate),
                    decision: "resolved".into(),
                    basis: "Authored synthetic identifier/evidence fixture reviewed explicitly"
                        .into(),
                    supersedes: None,
                },
            )
            .await?,
        );
    }
    Ok(ids)
}
pub async fn object(pool: &PgPool, run: &str, kind: &str) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT to_jsonb(o) FROM semantic_objects o WHERE run_id=$1 AND kind=$2 ORDER BY id LIMIT 1").bind(run).bind(kind).fetch_one(pool).await?)
}
