#[allow(dead_code)]
mod common;
#[allow(dead_code)]
mod discovery_fixture;
#[allow(dead_code)]
mod graph_fixture;
use anyhow::Result;
use oie::{
    discovery::{store, worker},
    model::RequestSlot,
    storage::Repository,
};
use serde_json::json;
use std::time::Duration;
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; preserves isolated discovery schema"]
async fn discovery_frontier_qualification_dedup_policy_and_track_independence() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let server = common::FixtureServer::start().await;
    discovery_fixture::setup(&server)?;
    let scope = store::seed(&pool, &discovery_fixture::scope(&server, false)).await?;
    loop {
        let http = discovery_fixture::http();
        let (a, b) = tokio::join!(worker::once(&pool, &http), worker::once(&pool, &http));
        if !a? && !b? {
            break;
        }
    }
    let qualified:Vec<String>=sqlx::query_scalar("SELECT DISTINCT c.canonical_url FROM discovery_candidates c JOIN discovery_observations o ON o.candidate_id=c.id WHERE o.metadata->>'valid_source'='true'").fetch_all(&pool).await?;
    assert_eq!(qualified.len(), 5);
    assert_eq!(server.hits("/denied.xml"), 0);
    assert_eq!(server.hits("/api/private"), 0);
    assert_eq!(server.hits("/feed.xml"), 1);
    let sources: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sources")
        .fetch_one(&pool)
        .await?;
    assert_eq!(sources, 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM documents")
            .fetch_one(&pool)
            .await?,
        0
    );
    let unknown:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM discovery_candidates WHERE canonical_url='https://unseen-domain.example/catalog.json')").fetch_one(&pool).await?;
    assert!(unknown);
    let candidate: String =
        sqlx::query_scalar("SELECT id FROM discovery_candidates WHERE canonical_url=$1")
            .bind(server.url("/feed.xml").as_str())
            .fetch_one(&pool)
            .await?;
    assert!(
        store::export_disabled(&pool, &candidate, oie::config::CollectorConfig::Rss)
            .await
            .is_err()
    );
    let review = store::review(
        &pool,
        &store::Review {
            candidate_id: candidate.clone(),
            decision: "collection_approved".into(),
            license: "CC0 synthetic".into(),
            access_basis: "Explicit policy fixture, export remains disabled".into(),
            reviewed_at: chrono::Utc::now(),
            supersedes: None,
        },
    )
    .await?;
    let registry =
        store::export_disabled(&pool, &candidate, oie::config::CollectorConfig::Rss).await?;
    assert!(!registry.sources[0].enabled && registry.sources[0].schedule.is_none());
    assert!(registry.sources[0].policy.access_review.contains(&review));
    let mut cfg: oie::semantic::Config =
        serde_json::from_str(include_str!("../../../config/semantics.example.json"))?;
    cfg.allow_public_persons = true;
    cfg.person_review_basis.clear();
    assert_eq!(
        store::characterize(&pool, &candidate, &cfg).await?["error_code"],
        "semantic_validation_failed"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM discovery_jobs WHERE state='succeeded'")
            .fetch_one(&pool)
            .await?,
        10
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sources")
            .fetch_one(&pool)
            .await?,
        0
    );
    assert_eq!(repo.integrity().await?["ok"], true);
    println!(
        "discovery_acceptance={}",
        json!({"scope":scope,"qualified":qualified.len(),"sources_activated":0,"private_api_requests":server.hits("/api/private"),"robots_denied_requests":server.hits("/denied.xml"),"requests":server.requests().len(),"metrics":store::read(&pool,"metrics",&store::Query::default()).await?})
    );
    Ok(())
}
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; exercises leases and shared ingestion origin reservations"]
async fn discovery_restart_concurrency_and_origin_budget_fencing() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let server = common::FixtureServer::start().await;
    discovery_fixture::setup(&server)?;
    let policy = discovery_fixture::scope(&server, false);
    store::seed(&pool, &policy).await?;
    let job = store::claim(&pool).await?.unwrap();
    assert!(store::claim(&pool).await?.is_none());
    let id = match store::reserve(&pool, &job, &job.url, "content", 2000, 0).await? {
        RequestSlot::Ready(id) => id,
        _ => panic!("expected slot"),
    };
    let registry = graph_fixture::registry(&server, "shared-origin", "/feed.xml");
    let source = &registry.sources[0];
    repo.register_source(source).await?;
    let run = repo.begin_run(source).await?;
    assert!(matches!(
        repo.reserve_request(run, &source.url, "content", 0, 2000)
            .await?,
        RequestSlot::Wait(_)
    ));
    sqlx::query(
        "UPDATE discovery_jobs SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1",
    )
    .bind(job.id)
    .execute(&pool)
    .await?;
    let recovered = store::claim(&pool).await?.unwrap();
    assert_ne!(job.token, recovered.token);
    assert!(store::finish(&pool, &job, None, None, None).await.is_err());
    assert!(!store::renew(&pool, &job).await?);
    let mut raw = discovery_fixture::http()
        .request(&job.url, Duration::ZERO, "text/html")
        .await
        .map_err(anyhow::Error::msg)?;
    raw.id = id;
    store::complete(&pool, &job, &raw, Duration::ZERO, false).await?;
    let normal = match repo
        .reserve_request(run, &source.url, "content", 0, 2000)
        .await?
    {
        RequestSlot::Ready(id) => id,
        _ => panic!("normal reservation not released"),
    };
    assert!(matches!(
        store::reserve(&pool, &recovered, &recovered.url, "content", 2000, 0).await?,
        RequestSlot::Wait(_)
    ));
    let mut response = discovery_fixture::http()
        .request(&source.url, Duration::ZERO, "application/rss+xml")
        .await
        .map_err(anyhow::Error::msg)?;
    response.id = normal;
    repo.complete_request(run, "content", &response, Duration::ZERO, false)
        .await?;
    repo.fail_run(run, "synthetic_shared_budget_test").await?;
    store::finish(&pool, &recovered, None, None, Some("test_requeued_lease")).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM discovery_observations")
            .fetch_one(&pool)
            .await?,
        0
    );
    Ok(())
}
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; actual Retry-After and restrictive robots"]
async fn discovery_retries_respect_server_delay_and_persistent_bounds() -> Result<()> {
    let (_, pool) = common::database().await?;
    let server = common::FixtureServer::start().await;
    server.set("/robots.txt", vec![common::Reply::new(404, "")]);
    server.set(
        "/index.html",
        vec![
            common::Reply::new(429, "").header("retry-after", "1"),
            common::Reply::new(200, discovery_fixture::rss("retry", "CC0")),
        ],
    );
    let mut policy = discovery_fixture::scope(&server, false);
    policy.max_depth = 0;
    policy.max_requests = 3;
    policy.max_jobs = 1;
    store::seed(&pool, &policy).await?;
    let start = std::time::Instant::now();
    assert!(worker::once(&pool, &discovery_fixture::http()).await?);
    assert!(start.elapsed() >= Duration::from_millis(950));
    assert_eq!(server.hits("/index.html"), 2);
    assert!(!worker::once(&pool, &discovery_fixture::http()).await?);
    let metrics = store::read(&pool, "metrics", &store::Query::default()).await?;
    assert_eq!(metrics["metrics"][0]["requests"], 3);
    Ok(())
}

#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; restart-safe Retry-After and ambiguous-header fail-closed behavior"]
async fn deferred_retry_survives_restart_without_ignoring_retry_after() -> Result<()> {
    let (_, pool) = common::database().await?;
    let server = common::FixtureServer::start().await;
    server.set("/robots.txt", vec![common::Reply::new(404, "")]);
    server.set(
        "/index.html",
        vec![
            common::Reply::new(429, "").header("retry-after", "3"),
            common::Reply::new(200, discovery_fixture::rss("deferred", "CC0")),
        ],
    );
    let mut policy = discovery_fixture::scope(&server, false);
    policy.max_depth = 0;
    policy.max_jobs = 1;
    store::seed(&pool, &policy).await?;
    assert!(worker::once(&pool, &discovery_fixture::http()).await?);
    assert!(!worker::once(&pool, &discovery_fixture::http()).await?);
    assert_eq!(server.hits("/index.html"), 1);
    tokio::time::sleep(Duration::from_millis(3050)).await;
    assert!(worker::once(&pool, &discovery_fixture::http()).await?);
    assert_eq!(server.hits("/index.html"), 2);
    let other = common::FixtureServer::start().await;
    other.set("/robots.txt", vec![common::Reply::new(404, "")]);
    other.set(
        "/index.html",
        vec![
            common::Reply::new(429, "")
                .header("retry-after", "0")
                .header("retry-after", "1"),
        ],
    );
    store::seed(&pool, &discovery_fixture::scope(&other, false)).await?;
    assert!(worker::once(&pool, &discovery_fixture::http()).await?);
    assert_eq!(other.hits("/index.html"), 1);
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT blocked FROM origin_budgets WHERE origin=$1")
            .bind(other.url("/").origin().ascii_serialization())
            .fetch_one(&pool)
            .await?
    );
    Ok(())
}
