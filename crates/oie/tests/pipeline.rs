mod common;

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use oie::{
    collector::HttpCollector,
    config::{HttpSettings, Registry, Source},
    model::SearchQuery,
    normalize::{normalize, sha256},
    pipeline::ingest,
    storage::Repository,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;
use uuid::Uuid;

use common::{FixtureServer, Reply, database};

fn http(mut settings: HttpSettings) -> HttpCollector {
    settings.allow_loopback_fixtures = true;
    HttpCollector::new("OIE/0.1 (synthetic tests)", settings).unwrap()
}

fn settings() -> HttpSettings {
    HttpSettings {
        timeout_ms: 1000,
        retry_base_ms: 1,
        ..HttpSettings::default()
    }
}

fn sources(server: &FixtureServer) -> Vec<Source> {
    let mut registry: Registry =
        toml::from_str(include_str!("../../../config/sources.example.toml")).unwrap();
    registry.sources[0].url = server.url("/rss.xml");
    registry.sources[1].url = server.url("/api.json");
    for source in &mut registry.sources {
        source.min_interval_ms = 1;
    }
    registry.sources
}

async fn count(pool: &PgPool, table: &str) -> i64 {
    let sql = match table {
        "documents" => "SELECT COUNT(*) FROM documents",
        "fetches" => "SELECT COUNT(*) FROM fetches",
        "document_evidence" => "SELECT COUNT(*) FROM document_evidence",
        "ingestion_runs" => "SELECT COUNT(*) FROM ingestion_runs",
        _ => panic!("unknown test table"),
    };
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

async fn api_get(app: &axum::Router, uri: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .header("authorization", format!("Bearer {}", common::admin_token()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({"non_json": true})),
    )
}

#[test]
fn cli_validation_is_database_free_and_parse_errors_do_not_echo_secrets() {
    let binary = env!("CARGO_BIN_EXE_oie");
    let config =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/sources.example.toml");
    let valid = std::process::Command::new(binary)
        .env_remove("DATABASE_URL")
        .arg("validate")
        .arg("--config")
        .arg(config)
        .output()
        .unwrap();
    assert!(valid.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&valid.stdout).unwrap()["valid"],
        true
    );
    let invalid =
        std::env::temp_dir().join(format!("oie-invalid-registry-{}.toml", Uuid::new_v4()));
    std::fs::write(
        &invalid,
        "unexpected_password = 'SECRET_SENTINEL'\ninvalid = [",
    )
    .unwrap();
    let failed = std::process::Command::new(binary)
        .env_remove("DATABASE_URL")
        .arg("validate")
        .arg("--config")
        .arg(&invalid)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    let error = String::from_utf8(failed.stderr).unwrap();
    assert!(error.contains("invalid registry TOML"));
    assert!(!error.contains("SECRET_SENTINEL"));
}

#[tokio::test]
async fn http_bounds_bytes_and_does_not_follow_redirects() {
    let server = FixtureServer::start().await;
    server.set("/large", vec![Reply::new(200, vec![b'x'; 256])]);
    server.set(
        "/redirect",
        vec![Reply::new(302, "moved").header("location", server.url("/api.json").as_str())],
    );
    let http = http(HttpSettings {
        max_response_bytes: 128,
        ..settings()
    });
    let large = http
        .request(
            &server.url("/large"),
            Duration::from_millis(1),
            "application/json",
        )
        .await
        .unwrap();
    assert_eq!(large.body, vec![b'x'; 128]);
    assert_eq!(large.body_sha256, sha256(&large.body));
    assert!(!large.body_complete);
    assert_eq!(large.error_code, Some("response_too_large"));
    let redirect = http
        .request(
            &server.url("/redirect"),
            Duration::from_millis(1),
            "application/json",
        )
        .await
        .unwrap();
    assert_eq!(redirect.status, Some(302));
    assert_eq!(server.hits("/api.json"), 0);
    assert!(server.requests().iter().any(|r| r.path == "/large"));
    assert!(
        server
            .requests()
            .iter()
            .all(|r| r.user_agent.starts_with("OIE/"))
    );
}

#[tokio::test]
async fn timeout_covers_the_response_body_not_just_headers() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0];
        stream.read_exact(&mut request).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nprefix")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
    });
    let http = http(HttpSettings {
        timeout_ms: 200,
        ..settings()
    });
    let response = http
        .request(
            &format!("http://{address}/body").parse().unwrap(),
            Duration::ZERO,
            "text/plain",
        )
        .await
        .unwrap();
    assert_eq!(response.status, Some(200), "{response:?}");
    assert_eq!(response.body, b"prefix");
    assert!(!response.body_complete);
    assert_eq!(response.error_code, Some("timeout"));
    task.abort();
}

#[tokio::test]
async fn encoded_entity_bytes_are_preserved_without_silent_decoding() {
    let server = FixtureServer::start().await;
    let bytes = vec![0x1f, 0x8b, 0x08, 0, 1, 2, 3];
    server.set(
        "/encoded",
        vec![Reply::new(200, bytes.clone()).header("content-encoding", "gzip")],
    );
    let response = http(settings())
        .request(&server.url("/encoded"), Duration::ZERO, "application/json")
        .await
        .unwrap();
    assert_eq!(response.body, bytes);
    assert!(response.body_complete);
    assert_eq!(response.error_code, Some("unsupported_content_encoding"));
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; creates and preserves an isolated schema"]
async fn postgres_pipeline_deduplication_provenance_revisions_and_search() -> Result<()> {
    let (repository, pool) = database().await?;
    let server = FixtureServer::start().await;
    let mut sources = sources(&server);
    let http = http(settings());
    let rss = ingest(&repository, &http, &sources[0]).await?;
    let json = ingest(&repository, &http, &sources[1]).await?;
    assert_eq!((rss.seen, rss.inserted, rss.duplicates), (2, 2, 0));
    assert_eq!((json.seen, json.inserted, json.duplicates), (2, 1, 1));
    assert_eq!(count(&pool, "documents").await, 3);
    for source in &sources {
        let repeat = ingest(&repository, &http, source).await?;
        assert_eq!((repeat.inserted, repeat.duplicates), (0, 2));
    }
    assert_eq!(count(&pool, "documents").await, 3);
    assert_eq!(count(&pool, "document_evidence").await, 8);
    assert_eq!(count(&pool, "fetches").await, 8);
    let raw: Vec<u8> = sqlx::query_scalar(
        "SELECT body FROM fetches WHERE purpose='content' ORDER BY requested_at LIMIT 1",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(raw, include_bytes!("fixtures/rss.xml"));
    let hashes: Vec<(Vec<u8>, String)> = sqlx::query_as("SELECT body, body_sha256 FROM fetches")
        .fetch_all(&pool)
        .await?;
    assert!(hashes.iter().all(|(body, hash)| sha256(body) == *hash));
    let cookie_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM fetches WHERE response_headers ? 'set-cookie'")
            .fetch_one(&pool)
            .await?;
    assert_eq!(cookie_count, 0);
    let missing_provenance: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents d WHERE NOT EXISTS (SELECT 1 FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.document_id=d.id AND r.source_snapshot->>'id'=r.source_id)").fetch_one(&pool).await?;
    assert_eq!(missing_provenance, 0);
    let app = common::app(Arc::new(repository.clone()));
    assert_eq!(api_get(&app, "/healthz").await.0, StatusCode::OK);
    assert_eq!(
        api_get(&app, "/sources").await.1["sources"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let (status, result) = api_get(&app, "/documents?q=catalog").await;
    assert_eq!(status, StatusCode::OK);
    let documents = result["documents"].as_array().unwrap();
    assert_eq!(documents.len(), 1);
    assert_eq!(documents[0]["epistemic_status"], "reported_claim");
    assert_eq!(documents[0]["evidence_count"], 4);
    let attribution = documents[0]["provenance"].as_array().unwrap();
    assert!(attribution.iter().any(|p| p["source_id"] == "fixture-rss"));
    assert!(attribution.iter().any(|p| p["source_id"] == "fixture-json"));
    assert!(
        attribution
            .iter()
            .all(|p| p["raw_body_sha256"].as_str().unwrap().len() == 64)
    );
    assert_eq!(
        api_get(
            &app,
            &format!("/documents/{}", documents[0]["id"].as_str().unwrap())
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        api_get(&app, &format!("/documents/{}", Uuid::new_v4()))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        api_get(&app, "/documents?limit=0").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        api_get(&app, "/documents?offset=10001").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        api_get(&app, "/documents?q=%00").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        api_get(&app, "/documents?source=bad%00source").await.0,
        StatusCode::BAD_REQUEST
    );
    assert!(
        api_get(&app, "/documents?q=%25").await.1["documents"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        api_get(&app, "/documents?q=%27%20OR%201%3D1--").await.1["documents"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        api_get(&app, "/documents?source=fixture-json").await.1["documents"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        api_get(&app, "/documents?limit=1&offset=1").await.1["documents"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let post = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/documents")
                .header("authorization", format!("Bearer {}", common::admin_token()))
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);

    // A metadata edit is another observation, not a new content version.
    sources[1].name = "Reviewed renamed JSON source".into();
    let changed_time =
        include_str!("fixtures/api.json").replace("2026-10-27T10:00:00Z", "2026-10-28T10:00:00Z");
    server.set("/api.json", vec![Reply::new(200, changed_time.clone())]);
    assert_eq!(ingest(&repository, &http, &sources[1]).await?.inserted, 0);
    let retained = repository
        .search(&SearchQuery {
            q: "catalog".into(),
            ..Default::default()
        })
        .await?;
    assert!(
        retained[0]
            .provenance
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["source_snapshot"]["name"] == "Synthetic public JSON API fixture")
    );
    server.set(
        "/api.json",
        vec![Reply::new(
            200,
            changed_time.replace("an open event", "a revised open event"),
        )],
    );
    assert_eq!(ingest(&repository, &http, &sources[1]).await?.inserted, 1);
    assert_eq!(count(&pool, "documents").await, 4);

    server.set(
        "/concurrent",
        vec![Reply::new(
            200,
            br#"{"items":[{"title":"Concurrent unique document","body":"Race fixture"}]}"#.to_vec(),
        )],
    );
    let mut first = sources[1].clone();
    first.id = "race-a".into();
    first.url = server.url("/concurrent");
    let mut second = first.clone();
    second.id = "race-b".into();
    let (a, b) = tokio::join!(
        ingest(&repository, &http, &first),
        ingest(&repository, &http, &second)
    );
    assert_eq!(a?.inserted + b?.inserted, 1);
    assert_eq!(count(&pool, "documents").await, 5);
    let race = repository
        .search(&SearchQuery {
            q: "Concurrent unique".into(),
            ..Default::default()
        })
        .await?;
    assert_eq!(race.len(), 1);
    assert_eq!(race[0].evidence_count, 2);

    pool.close().await;
    let (status, error) = api_get(&app, "/documents").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error, json!({"error": "database_unavailable"}));
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; creates and preserves an isolated schema"]
async fn postgres_failures_preserve_records_and_transactions_are_atomic() -> Result<()> {
    let (repository, pool) = database().await?;
    let server = FixtureServer::start().await;
    let sources = sources(&server);
    ingest(&repository, &http(settings()), &sources[0]).await?;
    let before: Value =
        sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(d) ORDER BY id) FROM documents d")
            .fetch_one(&pool)
            .await?;

    let mut bad = sources[1].clone();
    bad.url = server.url("/bad");
    server.set(
        "/bad",
        vec![Reply::new(
            200,
            include_bytes!("fixtures/invalid_batch.json").to_vec(),
        )],
    );
    assert!(ingest(&repository, &http(settings()), &bad).await.is_err());
    let failure: (String, String, Vec<u8>) = sqlx::query_as("SELECT r.state, r.error_code, f.body FROM ingestion_runs r JOIN fetches f ON f.run_id=r.id WHERE r.source_id='fixture-json' AND f.purpose='content'").fetch_one(&pool).await?;
    assert_eq!(
        (failure.0.as_str(), failure.1.as_str()),
        ("failed", "schema_changed")
    );
    assert_eq!(failure.2, include_bytes!("fixtures/invalid_batch.json"));
    assert!(
        repository
            .search(&SearchQuery {
                q: "Atomic batch sentinel".into(),
                ..Default::default()
            })
            .await?
            .is_empty()
    );

    let run_id = repository.begin_run(&sources[1]).await?;
    let raw = http(settings())
        .request(&server.url("/api.json"), Duration::ZERO, "application/json")
        .await
        .unwrap();
    repository.record_fetch(run_id, "content", &raw).await?;
    let mut parsed = normalize(&sources[1], &raw.body)?;
    // A late unique violation must undo documents inserted earlier in the transaction.
    parsed[1].item_locator = parsed[0].item_locator.clone();
    assert!(repository.commit_run(run_id, &raw, &parsed).await.is_err());
    repository
        .fail_run(run_id, "test_transaction_failure")
        .await?;
    let inserted_evidence: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM document_evidence WHERE fetch_id=$1")
            .bind(raw.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(inserted_evidence, 0);
    let after: Value =
        sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(d) ORDER BY id) FROM documents d")
            .fetch_one(&pool)
            .await?;
    assert_eq!(before, after);
    assert_eq!(
        ingest(&repository, &http(settings()), &sources[1])
            .await?
            .inserted,
        1
    );
    assert_eq!(count(&pool, "documents").await, 3);
    let running: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM ingestion_runs WHERE state='running'")
            .fetch_one(&pool)
            .await?;
    assert_eq!(running, 0);
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; creates and preserves an isolated schema"]
async fn postgres_robots_retries_rate_policies_and_http_failures() -> Result<()> {
    let (repository, pool) = database().await?;
    let server = FixtureServer::start().await;
    let source = sources(&server).remove(1);
    server.set(
        "/robots.txt",
        vec![Reply::new(200, "User-agent: OIE\nDisallow: /api.json\n")],
    );
    assert!(
        ingest(&repository, &http(settings()), &source)
            .await
            .is_err()
    );
    assert_eq!(server.hits("/api.json"), 0);
    for status in [401, 403, 302] {
        server.set("/robots.txt", vec![Reply::new(status, "restricted robots")]);
        assert!(
            ingest(&repository, &http(settings()), &source)
                .await
                .is_err()
        );
        assert_eq!(server.hits("/robots.txt"), 1);
        assert_eq!(server.hits("/api.json"), 0);
    }
    server.set(
        "/robots.txt",
        vec![Reply::new(200, "<html>not a robots policy</html>")],
    );
    assert!(
        ingest(&repository, &http(settings()), &source)
            .await
            .is_err()
    );
    assert_eq!(server.hits("/api.json"), 0);
    server.set("/robots.txt", vec![Reply::new(404, "absent")]);
    let date = httpdate::fmt_http_date(std::time::SystemTime::now());
    server.set(
        "/api.json",
        vec![
            Reply::new(503, "temporary").header("retry-after", "0"),
            Reply::new(429, "limited").header("retry-after", &date),
            Reply::new(200, include_bytes!("fixtures/api.json").to_vec()),
        ],
    );
    assert_eq!(
        ingest(&repository, &http(settings()), &source)
            .await?
            .inserted,
        2
    );
    assert_eq!(server.hits("/api.json"), 3);
    let statuses: Vec<i32> = sqlx::query_scalar(
        "SELECT status FROM fetches WHERE purpose='content' ORDER BY requested_at",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(statuses, vec![503, 429, 200]);
    let baseline = count(&pool, "documents").await;
    server.set("/robots.txt", vec![Reply::new(410, "absent")]);
    for status in [401, 403, 404, 302, 500] {
        server.set("/api.json", vec![Reply::new(status, "failure fixture")]);
        assert!(
            ingest(&repository, &http(settings()), &source)
                .await
                .is_err()
        );
        assert_eq!(server.hits("/api.json"), if status == 500 { 3 } else { 1 });
        assert_eq!(count(&pool, "documents").await, baseline);
    }
    server.set(
        "/api.json",
        vec![Reply::new(429, "long cooldown").header("retry-after", "120")],
    );
    assert!(
        ingest(
            &repository,
            &http(HttpSettings {
                max_retry_wait_secs: 1,
                ..settings()
            }),
            &source
        )
        .await
        .is_err()
    );
    assert_eq!(server.hits("/api.json"), 1);
    let bad_header_http = http(settings());
    let remaining:f64=sqlx::query_scalar("SELECT EXTRACT(EPOCH FROM cooldown_until-clock_timestamp())::double precision FROM origin_budgets WHERE origin=$1").bind(source.url.origin().ascii_serialization()).fetch_one(&pool).await?;
    assert!(remaining > 100.0);
    // Independent fixture cases expire their simulated cooldown only after checking persistence.
    sqlx::query("UPDATE origin_budgets SET cooldown_until=clock_timestamp() WHERE origin=$1")
        .bind(source.url.origin().ascii_serialization())
        .execute(&pool)
        .await?;
    server.set(
        "/api.json",
        vec![Reply::new(429, "invalid cooldown").header("retry-after", "invalid")],
    );
    assert!(
        ingest(&repository, &bad_header_http, &source)
            .await
            .is_err()
    );
    assert_eq!(server.hits("/api.json"), 1);
    assert_eq!(
        bad_header_http
            .request(&server.url("/another"), Duration::ZERO, "text/plain")
            .await
            .unwrap_err(),
        "origin_blocked"
    );
    let blocked: bool = sqlx::query_scalar("SELECT blocked FROM origin_budgets WHERE origin=$1")
        .bind(source.url.origin().ascii_serialization())
        .fetch_one(&pool)
        .await?;
    assert!(blocked);
    sqlx::query("UPDATE origin_budgets SET blocked=false WHERE origin=$1")
        .bind(source.url.origin().ascii_serialization())
        .execute(&pool)
        .await?;
    server.set("/api.json", vec![Reply::new(200, vec![b'x'; 256])]);
    assert!(
        ingest(
            &repository,
            &http(HttpSettings {
                max_response_bytes: 128,
                ..settings()
            }),
            &source
        )
        .await
        .is_err()
    );
    let partial: (i64, bool, String) = sqlx::query_as("SELECT octet_length(body)::bigint, body_complete, error_code FROM fetches WHERE error_code='response_too_large'").fetch_one(&pool).await?;
    assert_eq!(partial, (128, false, "response_too_large".into()));
    let mut delayed = Reply::new(200, include_bytes!("fixtures/api.json").to_vec());
    delayed.delay = Duration::from_millis(500);
    server.set("/api.json", vec![delayed]);
    assert!(
        ingest(
            &repository,
            &http(HttpSettings {
                timeout_ms: 100,
                max_attempts: 2,
                ..settings()
            }),
            &source
        )
        .await
        .is_err()
    );
    assert_eq!(server.hits("/api.json"), 2);
    let timeouts: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM fetches WHERE error_code='timeout' AND NOT body_complete",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(timeouts, 2);
    assert_eq!(count(&pool, "documents").await, baseline);
    assert!(
        server
            .requests()
            .iter()
            .all(|r| r.user_agent.starts_with("OIE/"))
    );
    pool.close().await;
    Ok(())
}
