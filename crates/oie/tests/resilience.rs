mod common;
#[allow(dead_code)]
mod graph_fixture;

use anyhow::Result;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use oie::{
    access::ApiAccess,
    api,
    backup::{self, PgTools},
    collector::HttpCollector,
    config::Registry,
    pipeline::ingest,
    resilience::{self, RetentionConfig, RetentionRule, SourceControl},
    storage::{PgRepository, Repository},
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tower::ServiceExt;
use uuid::Uuid;

async fn seed(repo: &PgRepository) -> Result<common::FixtureServer> {
    let server = common::FixtureServer::start().await;
    let mut config: Registry =
        toml::from_str(include_str!("../../../config/sources.example.toml"))?;
    config.sources[0].url = server.url("/rss.xml");
    config.sources[1].url = server.url("/api.json");
    let http = HttpCollector::new(&config.user_agent, config.http)?;
    for source in &mut config.sources {
        source.min_interval_ms = 1;
        ingest(repo, &http, source).await?;
    }
    assert_eq!(server.hits("/api.json"), 1);
    assert!(
        server
            .requests()
            .iter()
            .all(|r| r.user_agent.starts_with("OIE/")
                && matches!(r.path.as_str(), "/robots.txt" | "/rss.xml" | "/api.json"))
    );
    Ok(server)
}

async fn get(app: &axum::Router, path: &str, token: Option<&str>) -> Result<(StatusCode, Value)> {
    let mut request = Request::builder().uri(path);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = app.clone().oneshot(request.body(Body::empty())?).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(json!(null)),
    ))
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; leaves isolated schemas"]
async fn access_controls_gate_material_metrics_and_raw_and_audit_sensitive_reads() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let _server = seed(&repo).await?;
    let reader = Uuid::new_v4().simple().to_string();
    let admin = Uuid::new_v4().simple().to_string();
    let app = api::router_with_access(
        Arc::new(repo.clone()),
        ApiAccess::new(Some(&reader), Some(&admin))?,
    );
    assert_eq!(get(&app, "/healthz", None).await?.0, StatusCode::OK);
    let public = get(&app, "/sources", None).await?.1;
    assert!(
        public["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s.get("policy").is_none() && s.get("url").is_none())
    );
    for path in ["/documents", "/metrics", "/integrity", "/retention"] {
        assert_eq!(get(&app, path, None).await?.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        get(&app, "/documents", Some(&reader)).await?.0,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, "/metrics", Some(&reader)).await?.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(get(&app, "/metrics", Some(&admin)).await?.0, StatusCode::OK);
    assert_eq!(get(&app, "/integrity", Some(&admin)).await?.1["ok"], true);
    assert_eq!(
        get(&app, "/retention", Some(&admin)).await?.1["destructive_execution_enabled"],
        false
    );
    for token in [None, Some(reader.as_str()), Some(admin.as_str())] {
        assert!(matches!(
            get(&app, "/raw", token).await?.0,
            StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED
        ));
    }
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_events WHERE actor IN ('reader','admin')")
            .fetch_one(&pool)
            .await?;
    assert!(count >= 5);
    assert_eq!(
        get(
            &common::app(Arc::new(repo.clone())),
            "/metrics",
            Some(common::admin_token())
        )
        .await?
        .0,
        StatusCode::OK
    );
    let default = api::router(Arc::new(repo));
    assert_eq!(
        get(&default, "/documents", Some(&reader)).await?.0,
        StatusCode::UNAUTHORIZED
    );
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; retention never deletes"]
async fn retention_dry_run_holds_and_shared_content_preserve_all_historical_bytes() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let _server = seed(&repo).await?;
    let mut tx = pool.begin().await?;
    let before = resilience::fingerprints(&mut tx).await?;
    tx.commit().await?;
    let config = RetentionConfig {
        rules: vec![
            RetentionRule {
                class: "standard".into(),
                resource: "raw".into(),
                keep_days: Some(0),
            },
            RetentionRule {
                class: "standard".into(),
                resource: "document".into(),
                keep_days: Some(0),
            },
        ],
        sources: vec![SourceControl {
            source_id: "fixture-rss".into(),
            retention_class: "standard".into(),
            redistribution: "restricted".into(),
            review_note: "Synthetic rights decision; availability does not grant redistribution."
                .into(),
        }],
    };
    resilience::apply_policy(&pool, &config).await?;
    let report = repo.retention().await?;
    let resources = report["resources"].as_array().unwrap();
    let due = |kind: &str| {
        resources
            .iter()
            .find(|r| r["resource"] == kind && r["lifecycle"] == "eligible_for_review")
            .unwrap()["records"]
            .as_i64()
            .unwrap()
    };
    assert_eq!(due("raw"), 2);
    assert_eq!(
        due("document"),
        1,
        "content shared with a preserve-class source cannot expire"
    );
    assert_eq!(report["destructive_execution_enabled"], false);
    resilience::preserve(&pool, Some("fixture-rss"), "Synthetic legal hold", None).await?;
    let held = repo.retention().await?;
    assert!(
        held["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["resource"] == "raw" && r["lifecycle"] == "held" && r["records"] == 2)
    );
    resilience::preserve(&pool, None, "Explicit global preservation override", None).await?;
    let held = repo.retention().await?;
    assert!(
        held["resources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["lifecycle"] == "held")
    );
    let mut tx = pool.begin().await?;
    let after = resilience::fingerprints(&mut tx).await?;
    tx.commit().await?;
    for table in resilience::EVIDENCE_TABLES {
        assert_eq!(before.get(*table), after.get(*table));
    }
    assert_eq!(repo.integrity().await?["ok"], true);
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; corrupts only newly created synthetic test rows"]
async fn diagnostics_detect_corruption_without_repairing_or_hiding_it() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let _server = seed(&repo).await?;
    assert_eq!(repo.integrity().await?["ok"], true);
    sqlx::query("UPDATE documents SET body=body||' synthetic corruption' WHERE id=(SELECT id FROM documents ORDER BY id LIMIT 1)").execute(&pool).await?;
    sqlx::query("UPDATE fetches SET body=body||'tampered'::bytea WHERE id=(SELECT id FROM fetches ORDER BY id LIMIT 1)").execute(&pool).await?;
    sqlx::query("UPDATE ingestion_runs SET source_revision_id=(SELECT revision_id FROM sources WHERE id='fixture-rss') WHERE source_id='fixture-json'").execute(&pool).await?;
    let report = repo.integrity().await?;
    assert_eq!(report["ok"], false);
    for key in [
        "document_hash_mismatch",
        "raw_hash_mismatch",
        "invalid_run_revision",
    ] {
        assert_eq!(report["checks"][key], 1);
    }
    assert!(!report["repair_plan"].as_array().unwrap().is_empty());
    let retained: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM documents WHERE body LIKE '%synthetic corruption'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(retained, 1);
    sqlx::query("UPDATE _sqlx_migrations SET checksum='tampered'::bytea WHERE version=1")
        .execute(&pool)
        .await?;
    assert_eq!(repo.integrity().await?["checks"]["migration_errors"], 1);
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and role-creation privilege; new role is transaction-local"]
async fn database_reader_role_can_read_metadata_but_cannot_read_raw_or_modify_evidence()
-> Result<()> {
    let (_repo, pool) = common::database().await?;
    let schema: String = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(&pool)
        .await?;
    let role = format!("oie_reader_{}", Uuid::new_v4().simple());
    let mut tx = pool.begin().await?;
    sqlx::QueryBuilder::<sqlx::Postgres>::new("CREATE ROLE ")
        .push(&role)
        .push(" NOLOGIN")
        .build()
        .execute(&mut *tx)
        .await?;
    sqlx::QueryBuilder::<sqlx::Postgres>::new("GRANT USAGE ON SCHEMA ")
        .push(&schema)
        .push(" TO ")
        .push(&role)
        .build()
        .execute(&mut *tx)
        .await?;
    sqlx::QueryBuilder::<sqlx::Postgres>::new(
        "GRANT SELECT ON documents,sources,source_revisions,ingestion_runs,document_evidence TO ",
    )
    .push(&role)
    .build()
    .execute(&mut *tx)
    .await?;
    sqlx::QueryBuilder::<sqlx::Postgres>::new("GRANT SELECT(id,run_id,purpose,requested_url,requested_at,received_at,status,body_sha256,body_complete,error_code) ON fetches TO ").push(&role).build().execute(&mut *tx).await?;
    // Column-level fetch metadata access deliberately excludes raw bodies.
    sqlx::QueryBuilder::<sqlx::Postgres>::new("SET LOCAL ROLE ")
        .push(&role)
        .build()
        .execute(&mut *tx)
        .await?;
    let _: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents")
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("SAVEPOINT raw_denial")
        .execute(&mut *tx)
        .await?;
    assert!(
        sqlx::query("SELECT body FROM fetches LIMIT 1")
            .execute(&mut *tx)
            .await
            .is_err()
    );
    sqlx::query("ROLLBACK TO SAVEPOINT raw_denial")
        .execute(&mut *tx)
        .await?;
    let allowed: bool =
        sqlx::query_scalar("SELECT has_table_privilege(current_user,'documents','UPDATE')")
            .fetch_one(&mut *tx)
            .await?;
    assert!(!allowed);
    tx.rollback().await?;
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL, CREATEDB and matching pg_dump/pg_restore (or BACKUP_TEST_CONTAINER)"]
async fn consistent_backup_restores_isolated_database_with_concurrent_audit_writes() -> Result<()> {
    let base = std::env::var("TEST_DATABASE_URL")?;
    let admin = PgRepository::connect(&base).await?;
    let name = format!("oie_backup_test_{}", Uuid::new_v4().simple());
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
    let (evidence_id,quote):(Uuid,String)=sqlx::query_as("SELECT e.id,d.body FROM document_evidence e JOIN documents d ON d.id=e.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE r.source_id='fixture-rss' AND d.title='Open catalog update' LIMIT 1").fetch_one(&repo.pool_for_operations()).await?;
    let mut annotation = graph_fixture::claim(
        "fixture-rss",
        "backup-claim",
        oie::knowledge::EvidenceAnchor {
            evidence_id,
            quote,
            stance: "supports".into(),
            independence: "unknown".into(),
            lineage_key: None,
            origin_evidence_id: None,
            review_basis: String::new(),
        },
    );
    annotation.subject = graph_fixture::mention("catalog", "catalog");
    annotation.object = graph_fixture::mention("datasets", "datasets");
    annotation.predicate = "added".into();
    oie::knowledge::import(
        &repo.pool_for_operations(),
        &oie::knowledge::KnowledgeImport {
            claims: vec![annotation],
        },
    )
    .await?;
    let original_target =
        oie::projection::create_target(&repo.pool_for_operations(), "backup-owner-fence").await?;
    let writer = repo.clone();
    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(async move {
        loop {
            if *stopped.borrow() {
                break;
            }
            writer
                .audit("synthetic_writer", "backup_concurrency_probe")
                .await
                .unwrap();
            tokio::select! {_=stopped.changed()=>break,_=tokio::time::sleep(Duration::from_millis(2))=>{}}
        }
    });
    let directory = std::env::temp_dir().join(format!("oie-backup-test-{}", Uuid::new_v4()));
    let tools = PgTools::new(
        url.as_str(),
        std::env::var("BACKUP_TEST_CONTAINER").ok(),
        &std::env::var("BACKUP_CONTAINER_ENGINE").unwrap_or_else(|_| "podman".into()),
    )?;
    let manifest = backup::create(&repo, &tools, &directory).await?;
    stop.send(true)?;
    task.await?;
    repo.audit("synthetic_writer", "after_backup_recovery_point")
        .await?;
    let target = format!("oie_restore_{}", Uuid::new_v4().simple());
    let restored = backup::restore(&repo, url.as_str(), &tools, &directory, &target).await?;
    assert_eq!(restored["exact_restore_match"], true);
    assert_eq!(restored["application_read_ok"], true);
    assert_eq!(manifest.tables["documents"].records, 3);
    assert_eq!(manifest.tables["knowledge_claims"].records, 1);
    let mut target_url = url.clone();
    target_url.set_path(&target);
    let recovered = PgRepository::connect(target_url.as_str()).await?;
    assert_eq!(
        oie::projection::health(&recovered.pool_for_operations(), original_target).await?["owner_matches"],
        false
    );
    assert!(
        oie::projection::claim(&recovered.pool_for_operations(), original_target, 50, 30)
            .await
            .is_err()
    );
    let marker: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events WHERE action='after_backup_recovery_point'",
    )
    .fetch_one(&recovered.pool_for_operations())
    .await?;
    assert_eq!(marker, 0);
    assert!(
        backup::restore(&repo, url.as_str(), &tools, &directory, &target)
            .await
            .is_err(),
        "existing databases must never be overwritten"
    );
    use std::io::Write;
    let corrupt = std::env::temp_dir().join(format!("oie-corrupt-archive-{}", Uuid::new_v4()));
    std::fs::create_dir(&corrupt)?;
    std::fs::copy(
        directory.join("database.dump"),
        corrupt.join("database.dump"),
    )?;
    std::fs::copy(
        directory.join("manifest.json"),
        corrupt.join("manifest.json"),
    )?;
    std::fs::OpenOptions::new()
        .append(true)
        .open(corrupt.join("database.dump"))?
        .write_all(b"synthetic archive corruption")?;
    let rejected = format!("oie_restore_{}", Uuid::new_v4().simple());
    assert!(
        backup::restore(&repo, url.as_str(), &tools, &corrupt, &rejected)
            .await
            .is_err()
    );
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname=$1)")
            .bind(&rejected)
            .fetch_one(&admin.pool_for_operations())
            .await?;
    assert!(!exists);
    eprintln!(
        "preserved backup/restore experiment: {} -> {}; backup={}, RTO={}",
        name,
        target,
        directory.display(),
        restored["rto_seconds"]
    );
    Ok(())
}
