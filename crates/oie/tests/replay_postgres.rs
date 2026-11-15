//! Opt-in dedicated PostgreSQL only. No test claims completion without DB commits.
#[allow(dead_code)]
mod common;
#[allow(dead_code)]
mod discovery_fixture;
#[allow(dead_code)]
mod graph_fixture;
#[allow(dead_code)]
mod replay_fixture;
use anyhow::Result;
use oie::{
    evaluation::{dataset::*, replay::*, replay_store::*},
    storage::Repository,
};
use replay_fixture::*;
use serde_json::json;
async fn seeded() -> Result<(oie::storage::PgRepository, sqlx::PgPool)> {
    let (repo, pool) = common::database().await?;
    let server = common::FixtureServer::start().await;
    for (id, title, body) in [
        (
            "a",
            "one",
            "Atlas acquired Beryl in 2024. CC0 replay-only document A.",
        ),
        (
            "b",
            "two",
            "Juniper Institute purchased Cedar Foundation in 2024. CC0 replay-only document B.",
        ),
    ] {
        let path = format!("/{id}.xml");
        server.set(
            &path,
            vec![common::Reply::new(200, discovery_fixture::rss(title, body))],
        );
        let mut registry = graph_fixture::registry(&server, id, &path);
        registry.sources[0].collector = oie::config::CollectorConfig::Rss;
        registry.sources[0].policy.reviewed_at = Some(chrono::Utc::now());
        graph_fixture::collect(&repo, &registry).await?;
    }
    Ok((repo, pool))
}
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; immutable v2 sealing and v1 preservation"]
async fn dataset_seal_is_immutable_and_v1_is_unchanged() -> Result<()> {
    let (_, pool) = seeded().await?;
    let before = oie::resilience::fingerprints(&mut *pool.acquire().await?).await?;
    let m = capture_and_seal(&pool, policy(), DatasetOrigin::Synthetic).await?;
    persist_dataset(&pool, &m).await?;
    assert_eq!(
        load_dataset(&pool, m.manifest_hash())
            .await?
            .manifest_hash(),
        m.manifest_hash()
    );
    assert!(
        sqlx::query(
            "UPDATE evaluation_datasets_v2 SET dataset_id='changed' WHERE manifest_hash=$1"
        )
        .bind(m.manifest_hash())
        .execute(&pool)
        .await
        .is_err()
    );
    let after = oie::resilience::fingerprints(&mut *pool.acquire().await?).await?;
    for name in [
        "evaluation_corpora",
        "evaluation_samples",
        "evaluation_predictions",
        "evaluation_annotations",
    ] {
        assert_eq!(before[name], after[name]);
    }
    assert_eq!(m.items().len(), 2);
    Ok(())
}
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; committed recovery, expired lease and idempotent publication"]
async fn interrupted_replay_resumes_from_committed_items() -> Result<()> {
    let (_, pool) = seeded().await?;
    let m = capture_and_seal(&pool, policy(), DatasetOrigin::Synthetic).await?;
    let d = definition(&m, Extractor::Baseline);
    register_replay(&pool, &m, &d).await?;
    let old = claim(&pool, d.id(), 30).await?.unwrap();
    let first = m.selected().next().unwrap().document.document_id;
    let a = execute_item(&m, &d, first)?;
    // An uncommitted result is rolled back; it must not advance recovery position.
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO evaluation_replay_results_v2(replay_id,document_id,attempt_id,fence,output_sha256,payload,canonical_payload,elapsed_ns) VALUES($1,$2,$3,$4,$5,$6,$7,1)").bind(d.id()).bind(first).bind(old.attempt_id).bind(old.fence).bind(&a.output_sha256).bind(json!(a)).bind(serde_json::to_vec(&a)?).execute(&mut *tx).await?;
    tx.rollback().await?;
    assert_eq!(pending(&pool, d.id()).await?.len(), 2);
    publish(&pool, &old, &a, 10).await?;
    sqlx::query("UPDATE evaluation_replays_v2 SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1").bind(d.id()).execute(&pool).await?;
    let new = claim(&pool, d.id(), 30).await?.unwrap();
    assert!(new.fence > old.fence);
    assert_eq!(pending(&pool, d.id()).await?.len(), 1);
    assert_eq!(
        publish(&pool, &new, &a, 10).await?,
        CommitDecision::Identical
    );
    for id in pending(&pool, d.id()).await? {
        publish(&pool, &new, &execute_item(&m, &d, id)?, 10).await?;
    }
    finish(&pool, &new).await?;
    assert!(claim(&pool, d.id(), 30).await?.is_none());
    assert_eq!(committed_results(&pool, d.id()).await?.len(), 2);
    Ok(())
}
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; stale fencing and persistent conflicting output"]
async fn stale_workers_and_conflicts_cannot_overwrite_outputs() -> Result<()> {
    let (_, pool) = seeded().await?;
    let m = capture_and_seal(&pool, policy(), DatasetOrigin::Synthetic).await?;
    let d = definition(&m, Extractor::General);
    register_replay(&pool, &m, &d).await?;
    let old = claim(&pool, d.id(), 30).await?.unwrap();
    assert!(claim(&pool, d.id(), 30).await.is_err());
    let id = m.selected().next().unwrap().document.document_id;
    let a = execute_item(&m, &d, id)?;
    publish(&pool, &old, &a, 1).await?;
    let conflicting = ReplayResult::error(&m, &d, id, ReplayError::ExtractionFailed)?;
    assert!(publish(&pool, &old, &conflicting, 1).await.is_err());
    let conflicts: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM evaluation_replay_events_v2 WHERE replay_id=$1 AND kind='conflict'",
    )
    .bind(d.id())
    .fetch_one(&pool)
    .await?;
    assert_eq!(conflicts, 1);
    assert_eq!(
        committed_results(&pool, d.id()).await?[0].output_sha256,
        a.output_sha256
    );
    sqlx::query("UPDATE evaluation_replays_v2 SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1").bind(d.id()).execute(&pool).await?;
    assert!(renew(&pool, &old, 30).await.is_err());
    let new = claim(&pool, d.id(), 30).await?.unwrap();
    assert!(publish(&pool, &old, &a, 1).await.is_err());
    renew(&pool, &new, 30).await?;
    Ok(())
}
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; complete snapshot bound and attribution integrity"]
async fn snapshot_cap_and_forged_evidence_are_rejected() -> Result<()> {
    let (_, pool) = seeded().await?;
    let mut cap = policy();
    cap.population_limit = 1;
    cap.selection_limit = 1;
    assert!(
        capture_and_seal(&pool, cap, DatasetOrigin::Synthetic)
            .await
            .is_err()
    );
    let m = capture_and_seal(&pool, policy(), DatasetOrigin::Synthetic).await?;
    let mut p = population(m.items().iter().map(|i| i.document.clone()).collect());
    p.documents[0].attributions[0].evidence_id = uuid::Uuid::from_u128(99999);
    let forged = seal(p, policy())?;
    assert!(persist_dataset(&pool, &forged).await.is_err());
    assert_eq!(
        load_dataset(&pool, m.manifest_hash()).await?.items().len(),
        2
    );
    Ok(())
}
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; v2 integrity, retention and backup fingerprint inventory"]
async fn v2_records_participate_in_preservation_diagnostics() -> Result<()> {
    let (repo, pool) = seeded().await?;
    let m = capture_and_seal(&pool, policy(), DatasetOrigin::Synthetic).await?;
    let d = definition(&m, Extractor::Baseline);
    register_replay(&pool, &m, &d).await?;
    let lease = claim(&pool, d.id(), 30).await?.unwrap();
    let id = m.selected().next().unwrap().document.document_id;
    let retry = ReplayResult::error(&m, &d, id, ReplayError::WorkerInterrupted)?;
    publish(&pool, &lease, &retry, 1).await?;
    assert_eq!(pending(&pool, d.id()).await?.len(), 2);
    assert_eq!(
        repo.integrity().await?["checks"]["evaluation_v2_integrity_errors"],
        0
    );
    let retention = repo.retention().await?;
    assert_eq!(
        retention["evaluation_v2"]["destructive_execution_enabled"],
        false
    );
    let tables = oie::resilience::fingerprints(&mut *pool.acquire().await?).await?;
    for name in TABLES {
        assert!(tables.contains_key(*name));
    }
    Ok(())
}
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; durable empty seal and empty replay completion"]
async fn empty_seal_and_replay_finalize_without_phantom_results() -> Result<()> {
    let (_, pool) = common::database().await?;
    let m = seal(population(vec![]), policy())?;
    persist_dataset(&pool, &m).await?;
    let d = definition(&m, Extractor::Baseline);
    register_replay(&pool, &m, &d).await?;
    let lease = claim(&pool, d.id(), 30).await?.unwrap();
    finish(&pool, &lease).await?;
    assert!(claim(&pool, d.id(), 30).await?.is_none());
    assert!(committed_results(&pool, d.id()).await?.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; both existing extractors replay one immutable dataset"]
async fn both_extractors_replay_and_completed_execution_is_idempotent() -> Result<()> {
    let (_, pool) = seeded().await?;
    let m = capture_and_seal(&pool, policy(), DatasetOrigin::Synthetic).await?;
    for extractor in [Extractor::Baseline, Extractor::General] {
        let d = definition(&m, extractor);
        let first = run(&pool, &m, &d).await?;
        let second = run(&pool, &m, &d).await?;
        assert_eq!(first.completed_documents, 2);
        assert_eq!(second.pending_documents, 0);
        assert_eq!(committed_results(&pool, d.id()).await?.len(), 2);
        assert_eq!(first.mentions, second.mentions);
        assert!(first.quality.is_none());
    }
    Ok(())
}
