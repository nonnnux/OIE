#[allow(dead_code)]
mod common;
#[allow(dead_code)]
mod graph_fixture;
#[allow(dead_code)]
mod semantic_fixture;

use anyhow::Result;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::{DateTime, Utc};
use oie::{
    access::ApiAccess,
    api,
    neo4j::Neo4jClient,
    projection,
    semantic::{
        self, SemanticExtractor,
        extract::RuleExtractor,
        read::{self, Query},
        store::{self, CorrelationReview, IdentityReview, LineageReview, VerificationReview},
    },
    storage::Repository,
};
use semantic_fixture::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tower::ServiceExt;
use uuid::Uuid;

async fn get(app: &axum::Router, path: &str, token: Option<&str>) -> Result<(StatusCode, Value)> {
    let mut r = Request::builder().uri(path);
    if let Some(t) = token {
        r = r.header("authorization", format!("Bearer {t}"));
    }
    let response = app.clone().oneshot(r.body(Body::empty())?).await?;
    let status = response.status();
    let data = to_bytes(response.into_body(), 4 * 1024 * 1024).await?;
    Ok((status, serde_json::from_slice(&data).unwrap_or(json!(null))))
}
async fn drain(pool: &sqlx::PgPool, client: &Neo4jClient, namespace: Uuid) -> Result<()> {
    while projection::project_once(pool, client, namespace, 50).await? {}
    assert_eq!(
        projection::health(pool, namespace).await?["pending_events"],
        0
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires dedicated TEST_DATABASE_URL; preserves new fixture schema"]
async fn quantified_semantic_temporal_acceptance() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let server = common::FixtureServer::start().await;
    let before: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&pool)
        .await?;
    let path = "/semantic-temporal.json";
    let bodies = [
        "Atlas [id=fixture|atlas-org] acquired Beryl [id=fixture|beryl] on 2024-01-01.",
        "Atlas [id=fixture|atlas-org] acquired Beryl [id=fixture|beryl] on 2025-01-01.",
        "Atlas [id=fixture|atlas-org] acquired Beryl [id=fixture|beryl] in 2024.",
    ];
    let items = bodies.iter().enumerate().map(|(i,body)|json!({"id":i.to_string(),"title":format!("Temporal fixture {i}"),"body":body,"published_at":"2001-01-01T00:00:00Z"})).collect::<Vec<_>>();
    server.set(
        path,
        vec![common::Reply::new(
            200,
            serde_json::to_vec(&json!({"items":items}))?,
        )],
    );
    let registry = graph_fixture::registry(&server, "semantic-temporal", path);
    graph_fixture::collect(&repo, &registry).await?;
    let anchors: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM document_evidence ORDER BY source_item_key")
            .fetch_all(&pool)
            .await?;
    let mut runs = Vec::new();
    for e in &anchors {
        runs.push(store::interpret(&pool, *e, &config(), &RuleExtractor, None, "initial").await?);
    }
    let after: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&pool)
        .await?;
    let mut counts = serde_json::Map::<String, Value>::new();
    let mut check = |kind: &str, correct: bool| {
        let entry = counts
            .entry(kind.to_string())
            .or_insert(json!({"numerator":0,"denominator":0}));
        entry["denominator"] = json!(entry["denominator"].as_u64().unwrap() + 1);
        entry["numerator"] = json!(entry["numerator"].as_u64().unwrap() + u64::from(correct));
        assert!(correct, "temporal check failed: {kind}");
    };
    for cutoff in [before, "2001-01-01T00:00:00Z".parse()?] {
        let rows = read::read(
            &pool,
            "runs",
            None,
            &Query {
                as_of: Some(cutoff),
                ..Default::default()
            },
        )
        .await?;
        check(
            "backfill_leakage",
            rows["runs"].as_array().unwrap().is_empty(),
        );
    }
    check(
        "knowledge_as_of",
        read::read(
            &pool,
            "runs",
            None,
            &Query {
                as_of: Some(after),
                ..Default::default()
            },
        )
        .await?["runs"]
            .as_array()
            .unwrap()
            .len()
            == 3,
    );
    let first: Value = sqlx::query_scalar("SELECT output FROM semantic_runs WHERE id=$1")
        .bind(&runs[0])
        .fetch_one(&pool)
        .await?;
    let upgraded = store::interpret(
        &pool,
        anchors[0],
        &config(),
        &FutureFixture,
        Some(&runs[0]),
        "extractor_revision",
    )
    .await?;
    check(
        "knowledge_as_of",
        read::read(
            &pool,
            "runs",
            Some(&upgraded),
            &Query {
                as_of: Some(after),
                ..Default::default()
            },
        )
        .await?["runs"]
            .as_array()
            .unwrap()
            .is_empty(),
    );
    check(
        "revision_reconstruction",
        read::read(
            &pool,
            "runs",
            Some(&runs[0]),
            &Query {
                as_of: Some(after),
                ..Default::default()
            },
        )
        .await?["runs"]
            .as_array()
            .unwrap()
            .len()
            == 1,
    );
    let difference = read::read(
        &pool,
        "revisions",
        None,
        &Query {
            run_id: Some(runs[0].clone()),
            compare_with: Some(upgraded),
            ..Default::default()
        },
    )
    .await?;
    check(
        "revision_reconstruction",
        difference["difference"]["claims"]["added"] == 0
            && difference["difference"]["claims"]["removed"] == 0,
    );
    for (from, to, expected) in [
        ("2024-01-01T00:00:00Z", "2025-01-01T00:00:00Z", 2), // both versions of the same dated evidence remain visible
        ("2025-01-01T00:00:00Z", "2026-01-01T00:00:00Z", 1),
        ("2023-01-01T00:00:00Z", "2024-01-01T00:00:00Z", 0),
        ("2024-01-02T00:00:00Z", "2025-01-01T00:00:00Z", 0),
    ] {
        let rows = read::read(
            &pool,
            "claims",
            None,
            &Query {
                event_from: Some(from.parse()?),
                event_to: Some(to.parse()?),
                ..Default::default()
            },
        )
        .await?;
        check(
            "event_time_filtering",
            rows["claims"].as_array().unwrap().len() == expected,
        );
    }
    let before_correction: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&pool)
        .await?;
    server.set(path,vec![common::Reply::new(200,serde_json::to_vec(&json!({"items":[{"id":"0","title":"Temporal corrected fixture","body":"Atlas [id=fixture|atlas-org] did not acquire Beryl [id=fixture|beryl] on 2024-01-01.","published_at":"2001-01-01T00:00:00Z"}]}))?)]);
    graph_fixture::collect(&repo, &registry).await?;
    let correction: Uuid = sqlx::query_scalar("SELECT e.id FROM document_evidence e JOIN documents d ON d.id=e.document_id WHERE d.title='Temporal corrected fixture'").fetch_one(&pool).await?;
    let corrected = store::interpret(
        &pool,
        correction,
        &config(),
        &RuleExtractor,
        Some(&runs[0]),
        "source_correction",
    )
    .await?;
    check(
        "knowledge_as_of",
        read::read(
            &pool,
            "runs",
            Some(&corrected),
            &Query {
                as_of: Some(before_correction),
                ..Default::default()
            },
        )
        .await?["runs"]
            .as_array()
            .unwrap()
            .is_empty(),
    );
    let preserved: Value = sqlx::query_scalar("SELECT output FROM semantic_runs WHERE id=$1")
        .bind(&runs[0])
        .fetch_one(&pool)
        .await?;
    check("revision_reconstruction", preserved == first);
    check(
        "revision_reconstruction",
        read::read(&pool, "runs", Some(&corrected), &Query::default()).await?["runs"]
            .as_array()
            .unwrap()
            .len()
            == 1,
    );
    assert_eq!(repo.integrity().await?["ok"], true);
    println!(
        "semantic_temporal_metrics={}",
        json!({"categories":counts,"scope":"fixed deterministic DB acceptance cases, not population accuracy"})
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL, CREATEDB, and PostgreSQL backup tools/container"]
async fn semantic_backup_restores_decisions_publications_and_owner_fence() -> Result<()> {
    use oie::{
        backup::{self, PgTools},
        storage::PgRepository,
    };
    let base = std::env::var("TEST_DATABASE_URL")?;
    let admin = PgRepository::connect(&base).await?;
    let name = format!("oie_semantic_backup_{}", Uuid::new_v4().simple());
    sqlx::QueryBuilder::<sqlx::Postgres>::new("CREATE DATABASE ")
        .push(&name)
        .build()
        .execute(&admin.pool_for_operations())
        .await?;
    let mut url = url::Url::parse(&base)?;
    url.set_path(&name);
    let repo = PgRepository::connect(url.as_str()).await?;
    repo.migrate().await?;
    let _server = seed(&repo).await?;
    let pool = repo.pool_for_operations();
    let run = interpret(&pool, "a").await?;
    approve(&pool, &run).await?;
    resolve_all(&pool, &run).await?;
    let old_target = projection::create_target(&pool, "semantic-backup-owner").await?;
    let directory = std::env::temp_dir().join(format!("oie-semantic-backup-{}", Uuid::new_v4()));
    let tools = PgTools::new(
        url.as_str(),
        std::env::var("BACKUP_TEST_CONTAINER").ok(),
        &std::env::var("BACKUP_CONTAINER_ENGINE").unwrap_or_else(|_| "podman".into()),
    )?;
    let manifest = backup::create(&repo, &tools, &directory).await?;
    assert_eq!(manifest.tables["semantic_runs"].records, 1);
    assert!(manifest.tables["semantic_publications"].records >= 4);
    assert_eq!(manifest.tables["semantic_resolutions"].records, 2);
    let target = format!("oie_restore_{}", Uuid::new_v4().simple());
    let restored = backup::restore(&repo, url.as_str(), &tools, &directory, &target).await?;
    assert_eq!(restored["exact_restore_match"], true);
    url.set_path(&target);
    let recovered = PgRepository::connect(url.as_str()).await?;
    let pool = recovered.pool_for_operations();
    assert_eq!(recovered.integrity().await?["ok"], true);
    assert_eq!(
        read::read(&pool, "runs", None, &Query::default()).await?["runs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        read::read(&pool, "resolutions", None, &Query::default()).await?["resolutions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(projection::claim(&pool, old_target, 50, 30).await.is_err());
    println!(
        "semantic_backup_metrics={}",
        json!({"source_database":name,"restore_database":target,"backup_directory":directory,"restore":restored,"semantic_publications":manifest.tables["semantic_publications"].records})
    );
    Ok(())
}
struct FutureFixture;
impl SemanticExtractor for FutureFixture {
    fn identity(&self) -> (&'static str, &'static str) {
        ("fixture.version_boundary", "test-v2")
    }
    fn extract(
        &self,
        title: &str,
        body: &str,
        source: &str,
        synthetic: bool,
        cfg: &semantic::Config,
    ) -> Result<semantic::Interpretation> {
        RuleExtractor.extract(title, body, source, synthetic, cfg)
    }
}
struct InvalidSpan;
struct UnversionedDrift;
impl SemanticExtractor for UnversionedDrift {
    fn identity(&self) -> (&'static str, &'static str) {
        RuleExtractor.identity()
    }
    fn extract(
        &self,
        title: &str,
        body: &str,
        source: &str,
        synthetic: bool,
        cfg: &semantic::Config,
    ) -> Result<semantic::Interpretation> {
        let mut out = RuleExtractor.extract(title, body, source, synthetic, cfg)?;
        out.unsupported_sentences += 1;
        Ok(out)
    }
}
impl SemanticExtractor for InvalidSpan {
    fn identity(&self) -> (&'static str, &'static str) {
        ("fixture.invalid_span", "test-v1")
    }
    fn extract(
        &self,
        title: &str,
        body: &str,
        source: &str,
        synthetic: bool,
        cfg: &semantic::Config,
    ) -> Result<semantic::Interpretation> {
        let mut out = RuleExtractor.extract(title, body, source, synthetic, cfg)?;
        out.mentions[0].span.end = body.len() + 100;
        Ok(out)
    }
}

#[tokio::test]
#[ignore = "requires dedicated TEST_DATABASE_URL; preserves isolated semantic fixture schema"]
async fn semantic_transactions_idempotence_versions_and_commit_confirmed_history() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let server = seed(&repo).await?;
    let evidence = evidence(&pool, "a").await?;
    let (a, b, c) = tokio::join!(
        interpret(&pool, "a"),
        interpret(&pool, "a"),
        interpret(&pool, "a")
    );
    let a = a?;
    assert_eq!(a, b?);
    assert_eq!(a, c?);
    assert!(
        store::interpret(
            &pool,
            evidence,
            &config(),
            &UnversionedDrift,
            None,
            "initial"
        )
        .await
        .is_err()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM semantic_runs")
            .fetch_one(&pool)
            .await?,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM semantic_objects WHERE kind='mention'")
            .fetch_one(&pool)
            .await?,
        2
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM graph_outbox WHERE kind='semantic'")
            .fetch_one(&pool)
            .await?,
        0
    );
    assert!(
        store::interpret(&pool, evidence, &config(), &InvalidSpan, None, "initial")
            .await
            .is_err()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM semantic_runs")
            .fetch_one(&pool)
            .await?,
        1
    );
    let old = read::read(
        &pool,
        "runs",
        None,
        &Query {
            as_of: Some("2020-01-01T00:00:00Z".parse()?),
            ..Default::default()
        },
    )
    .await?;
    assert!(old["runs"].as_array().unwrap().is_empty());
    // Simulate interruption after committed authority but before publication confirmation.
    sqlx::query("UPDATE semantic_publications SET confirmed_at=NULL WHERE id=$1")
        .bind(&a)
        .execute(&pool)
        .await?;
    let cutoff: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&pool)
        .await?;
    assert!(
        read::read(&pool, "runs", None, &Query::default()).await?["runs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(store::confirm_pending(&pool, 100).await?, 1);
    assert!(
        read::read(
            &pool,
            "runs",
            None,
            &Query {
                as_of: Some(cutoff),
                ..Default::default()
            }
        )
        .await?["runs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        read::read(&pool, "runs", None, &Query::default()).await?["runs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let raw: DateTime<Utc> =
        sqlx::query_scalar("SELECT recorded_at FROM semantic_runs WHERE id=$1")
            .bind(&a)
            .fetch_one(&pool)
            .await?;
    assert!(
        read::read(
            &pool,
            "mentions",
            None,
            &Query {
                as_of: Some(raw),
                ..Default::default()
            }
        )
        .await?["mentions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let future = store::interpret(
        &pool,
        evidence,
        &config(),
        &FutureFixture,
        Some(&a),
        "extractor_revision",
    )
    .await?;
    assert_ne!(a, future);
    let diff = read::read(
        &pool,
        "revisions",
        None,
        &Query {
            run_id: Some(a.clone()),
            compare_with: Some(future),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(diff["difference"]["claims"]["added"], 0);
    assert_eq!(diff["difference"]["mentions"]["removed"], 0);
    let before =
        sqlx::query_scalar::<_, String>("SELECT output_sha256 FROM semantic_runs WHERE id=$1")
            .bind(&a)
            .fetch_one(&pool)
            .await?;
    server.set("/semantic-a.json",vec![common::Reply::new(200,serde_json::to_vec(&json!({"items":[{"id":"notice","title":"Synthetic corrected notice","body":NEGATIVE,"published_at":"1999-01-01T00:00:00Z"}]}))?)]);
    graph_fixture::collect(
        &repo,
        &graph_fixture::registry(&server, "semantic-a", "/semantic-a.json"),
    )
    .await?;
    let correction = store::interpret(
        &pool,
        semantic_fixture::evidence(&pool, "a").await?,
        &config(),
        &RuleExtractor,
        Some(&a),
        "source_correction",
    )
    .await?;
    assert_ne!(correction, a);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT output_sha256 FROM semantic_runs WHERE id=$1")
            .bind(&a)
            .fetch_one(&pool)
            .await?,
        before
    );
    assert_eq!(repo.integrity().await?["ok"], true);
    assert!(repo.retention().await?["semantic_derivatives"].is_object());
    eprintln!(
        "semantic temporal acceptance: backdated publication excluded; 3 pre-confirmation cutoffs excluded; two revisions preserved"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires dedicated TEST_DATABASE_URL; exercises explicit reviews and source dependencies"]
async fn semantic_review_lineage_verification_and_reversible_identity_decisions() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let _server = seed(&repo).await?;
    let a = interpret(&pool, "a").await?;
    let b = interpret(&pool, "b").await?;
    let c = interpret(&pool, "c").await?;
    let d = interpret(&pool, "d").await?;
    let conflict = store::correlate_runs(&pool, &a, &b).await?;
    assert_eq!(conflict.len(), 1);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT kind FROM semantic_correlations WHERE id=$1")
            .bind(&conflict[0])
            .fetch_one(&pool)
            .await?,
        "contradiction_candidate"
    );
    for run in [&a, &b, &c, &d] {
        approve(&pool, run).await?;
    }
    let ac = store::correlate_runs(&pool, &a, &c).await?;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT kind FROM semantic_correlations WHERE id=$1")
            .bind(&ac[0])
            .fetch_one(&pool)
            .await?,
        "equivalent"
    );
    let (ae, ce, de) = (
        evidence(&pool, "a").await?,
        evidence(&pool, "c").await?,
        evidence(&pool, "d").await?,
    );
    store::review_lineage(
        &pool,
        &LineageReview {
            evidence_id: ce,
            other_evidence_id: ae,
            relation: "copy_of".into(),
            basis: "Synthetic c is explicitly a syndicated copy of a".into(),
            supersedes: None,
        },
    )
    .await?;
    assert!(
        store::review_lineage(
            &pool,
            &LineageReview {
                evidence_id: ae,
                other_evidence_id: ce,
                relation: "copy_of".into(),
                basis: "Cycle must fail".into(),
                supersedes: None
            }
        )
        .await
        .is_err()
    );
    assert!(
        store::review_lineage(
            &pool,
            &LineageReview {
                evidence_id: ae,
                other_evidence_id: ce,
                relation: "independent".into(),
                basis: "Copies must not count independently".into(),
                supersedes: None
            }
        )
        .await
        .is_err()
    );
    let ac2 = store::correlate_runs(&pool, &a, &c).await?;
    assert_ne!(ac, ac2);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT kind FROM semantic_correlations WHERE id=$1")
            .bind(&ac2[0])
            .fetch_one(&pool)
            .await?,
        "repetition"
    );
    store::review_lineage(
        &pool,
        &LineageReview {
            evidence_id: ae,
            other_evidence_id: de,
            relation: "independent".into(),
            basis: "Authored fixture a and d are independently originated synthetic statements"
                .into(),
            supersedes: None,
        },
    )
    .await?;
    let ad = store::correlate_runs(&pool, &a, &d).await?;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT kind FROM semantic_correlations WHERE id=$1")
            .bind(&ad[0])
            .fetch_one(&pool)
            .await?,
        "corroboration_candidate"
    );
    let claim = object(&pool, &a, "claim").await?;
    let verify = VerificationReview {
        claim_id: claim["id"].as_str().unwrap().into(),
        state: "independently_verified".into(),
        correlation_id: Some(ad[0].clone()),
        basis: "Explicit test procedure, never an automatic truth claim".into(),
        supersedes: None,
    };
    assert!(store::review_verification(&pool, &verify).await.is_err());
    resolve_all(&pool, &a).await?;
    resolve_all(&pool, &d).await?;
    store::review_correlation(
        &pool,
        &CorrelationReview {
            correlation_id: ad[0].clone(),
            decision: "approved".into(),
            basis: "Review matching fixture identity, temporal scope and distinct source lineage"
                .into(),
            supersedes: None,
        },
    )
    .await?;
    store::review_verification(&pool, &verify).await?;
    let rows = read::read(
        &pool,
        "claims",
        Some(verify.claim_id.as_str()),
        &Query::default(),
    )
    .await?;
    assert_eq!(
        rows["claims"][0]["verification_review"]["state"],
        "independently_verified"
    );
    assert_eq!(rows["claims"][0]["payload"]["verification"], "unverified");
    let prior: String = sqlx::query_scalar(
        "SELECT id FROM semantic_reviews WHERE run_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1",
    )
    .bind(&a)
    .fetch_one(&pool)
    .await?;
    store::review_run(
        &pool,
        &store::RunReview {
            run_id: a.clone(),
            decision: "rejected".into(),
            basis: "Withdraw the synthetic interpretation approval; retain history".into(),
            supersedes: Some(prior),
        },
    )
    .await?;
    let prior: String = sqlx::query_scalar("SELECT id FROM semantic_correlation_reviews WHERE correlation_id=$1 ORDER BY recorded_at DESC,id DESC LIMIT 1").bind(&ad[0]).fetch_one(&pool).await?;
    assert!(
        store::review_correlation(
            &pool,
            &CorrelationReview {
                correlation_id: ad[0].clone(),
                decision: "approved".into(),
                basis: "A new approval must fail after its source interpretation is rejected"
                    .into(),
                supersedes: Some(prior)
            }
        )
        .await
        .is_err()
    );
    let mut cfg = config();
    let mut alternate = cfg.entities[0].clone();
    alternate.identifier.as_mut().unwrap().value = "atlas-org-alt".into();
    alternate.aliases = vec![semantic::Alias {
        text: "Atlas Annex".into(),
        language: Some("en".into()),
        valid_from: None,
        valid_to: None,
    }];
    cfg.entities.push(alternate);
    cfg.revision = "synthetic-alternate-registry".into();
    let e = store::interpret(
        &pool,
        evidence(&pool, "e").await?,
        &cfg,
        &RuleExtractor,
        None,
        "initial",
    )
    .await?;
    resolve_all(&pool, &e).await?;
    approve(&pool, &e).await?;
    let left = semantic::resolve::entity_key(&cfg.entities[0], true)?;
    let right = semantic::resolve::entity_key(cfg.entities.last().unwrap(), true)?;
    let before: Value =
        sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(o) ORDER BY id) FROM semantic_objects o")
            .fetch_one(&pool)
            .await?;
    let merge=store::review_identity(&pool,&IdentityReview{left_entity:left.clone(),right_entity:right.clone(),action:"merge".into(),evidence_ids:vec![ae,evidence(&pool,"e").await?],basis:"Fixture explicitly declares two registry identifiers for one fictional organization".into(),supersedes:None}).await?;
    let merged_at: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&pool)
        .await?;
    store::review_identity(
        &pool,
        &IdentityReview {
            left_entity: left.clone(),
            right_entity: right,
            action: "undo".into(),
            evidence_ids: vec![ae],
            basis: "Reversibility test: retract the reviewed link without rewriting mentions"
                .into(),
            supersedes: Some(merge),
        },
    )
    .await?;
    let history = read::read(
        &pool,
        "identity-history",
        None,
        &Query {
            entity_id: Some(left.clone()),
            as_of: Some(merged_at),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(history["identity-history"].as_array().unwrap().len(), 1);
    assert_eq!(history["identity-history"][0]["action"], "merge");
    let current = read::read(&pool, "entities", Some(&left), &Query::default()).await?;
    assert_eq!(
        current["entities"][0]["identity_reviews"][0]["active_link"],
        false
    );
    assert_eq!(
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_agg(to_jsonb(o) ORDER BY id) FROM semantic_objects o"
        )
        .fetch_one(&pool)
        .await?,
        before
    );
    assert_eq!(repo.integrity().await?["ok"], true);
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL + Neo4j; semantic projection crash/outage/replay and authorization"]
async fn semantic_projection_crash_outage_rebuild_and_api_authorization() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let _server = seed(&repo).await?;
    let a = interpret(&pool, "a").await?;
    let approval = approve(&pool, &a).await?;
    resolve_all(&pool, &a).await?;
    let client = Neo4jClient::from_env()?.ok_or_else(|| anyhow::anyhow!("set NEO4J_PASSWORD"))?;
    let ns = projection::create_target(&pool, "phase25-crash-window").await?;
    let lease = projection::claim(&pool, ns, 100, 1).await?.unwrap();
    assert!(
        lease
            .batch
            .nodes
            .values()
            .any(|n| n.kind == "SemanticClaim")
    );
    client.apply(ns, &lease.owner, &lease.batch).await?;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(projection::acknowledge(&pool, &lease).await.is_err());
    let replay = projection::claim(&pool, ns, 100, 30).await?.unwrap();
    client.apply(ns, &replay.owner, &replay.batch).await?;
    projection::acknowledge(&pool, &replay).await?;
    drain(&pool, &client, ns).await?;
    let before = client.fingerprint(ns).await?;
    assert_eq!(projection::verify(&pool, &client, ns).await?["ok"], true);
    let early: DateTime<Utc> =
        sqlx::query_scalar("SELECT recorded_at FROM semantic_reviews WHERE id=$1")
            .bind(approval)
            .fetch_one(&pool)
            .await?;
    assert!(
        client.traverse(ns, &a, 3, 40, Some(early)).await?["nodes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let ns2 = projection::create_target(&pool, "phase25-rebuild-b").await?;
    drain(&pool, &client, ns2).await?;
    assert_eq!(client.fingerprint(ns2).await?, before);
    drain(&pool, &client, ns).await?;
    assert_eq!(client.fingerprint(ns).await?, before);
    let offline = Neo4jClient::new(
        "http://127.0.0.1:9",
        "fixture",
        "not-a-real-credential",
        "neo4j",
    )?;
    let outage = projection::create_target(&pool, "phase25-outage").await?;
    assert!(
        projection::project_once(&pool, &offline, outage, 50)
            .await
            .is_err()
    );
    let _b = interpret(&pool, "b").await?;
    assert_eq!(repo.integrity().await?["ok"], true);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    drain(&pool, &client, outage).await?;
    let reader = Uuid::new_v4().simple().to_string();
    let admin = Uuid::new_v4().simple().to_string();
    let app = api::router_with_graph(
        Arc::new(repo.clone()),
        ApiAccess::new(Some(&reader), Some(&admin))?,
        Some(client),
        Some(ns),
    );
    for path in [
        "/semantic/mentions",
        "/semantic/candidates",
        "/semantic/entities",
        "/semantic/claims",
        "/semantic/versions",
        "/semantic/correlations",
        "/semantic/resolutions",
        "/semantic/identity-history",
        "/semantic/lineage",
        "/semantic/verifications",
    ] {
        assert_eq!(get(&app, path, None).await?.0, StatusCode::UNAUTHORIZED);
        assert_eq!(get(&app, path, Some(&reader)).await?.0, StatusCode::OK);
    }
    let result = get(&app, &format!("/semantic/claims?run_id={a}"), Some(&reader))
        .await?
        .1;
    assert_eq!(result["claims"][0]["payload"]["modality"], "asserted");
    assert!(result["claims"][0]["evidence_id"].is_string());
    for path in [
        "/semantic/claims?sql=SELECT",
        "/semantic/mentions?limit=101",
        "/semantic/mentions?event_from=2024-01-01T00:00:00Z",
    ] {
        assert_eq!(
            get(&app, path, Some(&reader)).await?.0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        get(
            &app,
            "/semantic/claims?q=%27%20OR%201%3D1%20--",
            Some(&reader)
        )
        .await?
        .1["claims"],
        json!([])
    );
    assert_eq!(
        get(&app, "/projection/health", Some(&reader)).await?.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get(&app, "/documents", Some(&reader)).await?.0,
        StatusCode::OK
    );
    Ok(())
}
