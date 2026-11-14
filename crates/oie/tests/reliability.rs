mod common;

use std::{
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use common::{FixtureServer, Reply, database};
use oie::{
    collector::HttpCollector,
    config::{CollectorConfig, HttpSettings, Registry, Schedule},
    model::RequestSlot,
    normalize::normalize,
    pipeline::ingest,
    scheduler,
    storage::{PgRepository, Repository},
};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

fn registry(server: &FixtureServer, id: &str, scheduled: bool) -> Registry {
    let mut registry: Registry =
        toml::from_str(include_str!("../../../config/sources.example.toml")).unwrap();
    let mut source = registry.sources.remove(1);
    source.id = id.into();
    source.url = server.url("/api.json");
    source.min_interval_ms = 1;
    source.schedule = scheduled.then_some(Schedule {
        interval_secs: 60,
        freshness_secs: 60,
        lease_secs: 1,
        run_timeout_secs: 20,
        max_attempts: 2,
        retry_base_secs: 1,
    });
    registry.sources = vec![source];
    registry.http = HttpSettings {
        allow_loopback_fixtures: true,
        timeout_ms: 1000,
        retry_base_ms: 1,
        max_attempts: 1,
        ..Default::default()
    };
    registry
}

fn http(registry: &Registry) -> HttpCollector {
    HttpCollector::new(&registry.user_agent, registry.http.clone()).unwrap()
}

async fn completed(pool: &PgPool, source: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(*) FROM ingestion_runs WHERE source_id=$1 AND state='succeeded'",
    )
    .bind(source)
    .fetch_one(pool)
    .await?)
}

async fn wait_success(pool: &PgPool, source: &str) -> Result<()> {
    let started = Instant::now();
    while completed(pool, source).await? == 0 {
        ensure!(
            started.elapsed() < Duration::from_secs(18),
            "worker did not complete; inspect the preserved worker log"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

async fn wait_request(server: &FixtureServer, path: &str) -> Result<()> {
    let started = Instant::now();
    while server.hits(path) == 0 {
        ensure!(
            started.elapsed() < Duration::from_secs(5),
            "worker did not contact fixture"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok(())
}

struct WorkerChild(Child);
impl Drop for WorkerChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn child_worker(pool: &PgPool, registry: &Registry) -> Result<WorkerChild> {
    let schema: String = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(pool)
        .await?;
    let mut url = url::Url::parse(&std::env::var("TEST_DATABASE_URL")?)?;
    url.query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let path = std::env::temp_dir().join(format!("oie-worker-{}.toml", Uuid::new_v4()));
    std::fs::write(&path, toml::to_string_pretty(registry)?)?;
    let log = path.with_extension("stderr");
    eprintln!("preserved worker log: {}", log.display());
    let child = Command::new(env!("CARGO_BIN_EXE_oie"))
        .env("DATABASE_URL", url.as_str())
        .env("RUST_LOG", "oie=info")
        .arg("worker")
        .arg("--config")
        .arg(path)
        .arg("--poll-ms")
        .arg("20")
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(log)?))
        .spawn()?;
    Ok(WorkerChild(child))
}

#[test]
fn unauthenticated_api_cannot_bind_publicly() {
    let output = Command::new(env!("CARGO_BIN_EXE_oie"))
        .env_remove("DATABASE_URL")
        .args(["serve", "--listen", "0.0.0.0:3000"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("loopback")
    );
}

#[tokio::test]
async fn connection_failure_and_truncation_are_observable_and_private_targets_blocked() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let settings = HttpSettings {
        allow_loopback_fixtures: true,
        timeout_ms: 300,
        ..Default::default()
    };
    let http = HttpCollector::new("OIE/0.1", settings).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut first = [0];
        stream.read_exact(&mut first).await.unwrap();
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\npartial",
            )
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
    });
    let raw = http
        .request(
            &format!("http://{address}/").parse().unwrap(),
            Duration::ZERO,
            "text/plain",
        )
        .await
        .unwrap();
    task.await.unwrap();
    assert_eq!(raw.body, b"partial");
    assert!(!raw.body_complete);
    assert_eq!(raw.error_code, Some("body_read_error"));
    let failed = http
        .request(
            &format!("http://{address}/").parse().unwrap(),
            Duration::ZERO,
            "text/plain",
        )
        .await
        .unwrap();
    assert_eq!(failed.error_code, Some("connection_error"));
    let public = HttpCollector::new("OIE/0.1", HttpSettings::default()).unwrap();
    let blocked = public
        .request(
            &"http://169.254.169.254/latest/meta-data/".parse().unwrap(),
            Duration::ZERO,
            "text/plain",
        )
        .await
        .unwrap();
    assert_eq!(blocked.error_code, Some("ssrf_blocked"));
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; preserves isolated schema"]
async fn origin_budget_is_atomic_across_collectors_and_duplicate_runs_are_rejected() -> Result<()> {
    let (repo, pool) = database().await?;
    let server = FixtureServer::start().await;
    let mut a = registry(&server, "budget-a", false);
    a.sources[0].min_interval_ms = 75;
    let mut b = a.clone();
    b.sources[0].id = "budget-b".into();
    for source in [&a.sources[0], &b.sources[0]] {
        repo.register_source(source).await?;
    }
    let first = http(&a);
    let second = http(&b);
    let other = PgRepository::from_pool(pool.clone());
    let (x, y) = tokio::join!(
        ingest(&repo, &first, &a.sources[0]),
        ingest(&other, &second, &b.sources[0])
    );
    assert_eq!(x?.inserted + y?.inserted, 2);
    let gap:f64=sqlx::query_scalar("SELECT MIN(EXTRACT(EPOCH FROM requested_at-previous)*1000)::double precision FROM (SELECT requested_at,LAG(received_at) OVER(ORDER BY requested_at) AS previous FROM fetches) f").fetch_one(&pool).await?;
    assert!(gap >= 70.0, "observed request gap {gap} ms");
    assert_eq!(server.requests().len(), 4);
    assert!(
        server
            .requests()
            .iter()
            .all(|r| r.user_agent.starts_with("OIE/") && !r.path.is_empty())
    );
    let id = repo.begin_run(&a.sources[0]).await?;
    assert!(
        other
            .begin_run(&a.sources[0])
            .await
            .unwrap_err()
            .to_string()
            .contains("source_busy")
    );
    repo.fail_run(id, "test_completed").await?;
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; preserves isolated schema"]
async fn cooldown_and_unknown_responses_survive_new_clients_and_database_failures() -> Result<()> {
    let (repo, pool) = database().await?;
    let server = FixtureServer::start().await;
    let mut config = registry(&server, "cooldown", false);
    config.http.max_attempts = 2;
    config.http.max_retry_wait_secs = 1;
    config.http.max_rate_wait_ms = 30;
    server.set(
        "/api.json",
        vec![Reply::new(429, "limited").header("retry-after", "2")],
    );
    assert!(
        ingest(&repo, &http(&config), &config.sources[0])
            .await
            .is_err()
    );
    let hits = server.requests().len();
    let other = PgRepository::from_pool(pool.clone());
    assert!(
        ingest(&other, &http(&config), &config.sources[0])
            .await
            .is_err()
    );
    assert_eq!(server.requests().len(), hits);
    let wait:f64=sqlx::query_scalar("SELECT EXTRACT(EPOCH FROM cooldown_until-clock_timestamp())::double precision FROM origin_budgets").fetch_one(&pool).await?;
    assert!(wait > 1.0);
    let successful = FixtureServer::start().await;
    let mut success_config = registry(&successful, "successful-cooldown", false);
    success_config.http.max_rate_wait_ms = 30;
    successful.set(
        "/api.json",
        vec![
            Reply::new(200, br#"{"items":[{"id":"cooldown","title":"Synthetic cooldown","body":"Successful response pacing"}]}"#.to_vec())
                .header("retry-after", "2"),
        ],
    );
    assert_eq!(
        ingest(&repo, &http(&success_config), &success_config.sources[0])
            .await?
            .inserted,
        1
    );
    let before = successful.requests().len();
    assert!(
        ingest(&other, &http(&success_config), &success_config.sources[0])
            .await
            .is_err()
    );
    assert_eq!(
        successful.requests().len(),
        before,
        "successful responses also persist server pacing"
    );
    let independent = FixtureServer::start().await;
    let fresh = registry(&independent, "independent", false);
    assert_eq!(
        ingest(&repo, &http(&fresh), &fresh.sources[0])
            .await?
            .inserted,
        2
    );
    let lease = repo.begin_run(&fresh.sources[0]).await?;
    let slot = repo
        .reserve_request(lease, &fresh.sources[0].url, "content", 1, 1000)
        .await?;
    // Wait out the previous real request spacing, then leave an intentionally unobserved request intent.
    let slot = match slot {
        RequestSlot::Wait(wait) => {
            tokio::time::sleep(wait).await;
            repo.reserve_request(lease, &fresh.sources[0].url, "content", 1, 1000)
                .await?
        }
        other => other,
    };
    assert!(matches!(slot, RequestSlot::Ready(_)));
    let same = repo
        .reserve_request(lease, &fresh.sources[0].url, "content", 1, 1000)
        .await?;
    assert!(matches!(same,RequestSlot::Wait(wait) if wait>Duration::from_secs(5)));
    repo.fail_run(lease, "simulated_crash").await?;
    let unknown: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM fetches WHERE error_code='response_unobserved'")
            .fetch_one(&pool)
            .await?;
    assert_eq!(unknown, 1);
    pool.close().await;
    let before = independent.requests().len();
    assert!(
        ingest(&repo, &http(&fresh), &fresh.sources[0])
            .await
            .is_err()
    );
    assert_eq!(independent.requests().len(), before);
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; preserves isolated schema"]
async fn metrics_match_records_and_failure_categories_without_internet_completeness() -> Result<()>
{
    let (repo, pool) = database().await?;
    let server = FixtureServer::start().await;
    let mut config = registry(&server, "metrics-good", true);
    config.sources[0].schedule.as_mut().unwrap().freshness_secs = 1;
    let good = config.sources[0].clone();
    repo.register_source(&good).await?;
    assert!(
        repo.claim_due().await?.is_none(),
        "one-shot registration must not arm schedules"
    );
    assert_eq!(ingest(&repo, &http(&config), &good).await?.inserted, 2);
    assert_eq!(ingest(&repo, &http(&config), &good).await?.duplicates, 2);
    assert!(
        repo.claim_due().await?.is_none(),
        "one-shot completion must not arm schedules"
    );
    let mut bad = good.clone();
    bad.id = "metrics-bad".into();
    bad.url = server.url("/bad");
    bad.schedule = None;
    for body in [
        br#"{"items":[{"body":"missing title"}]}"#.as_slice(),
        br#"{"items":{}}"#.as_slice(),
        b"broken json".as_slice(),
    ] {
        server.set("/bad", vec![Reply::new(200, body.to_vec())]);
        assert!(ingest(&repo, &http(&config), &bad).await.is_err());
    }
    let mut rss = bad.clone();
    rss.id = "metrics-rss".into();
    rss.collector = CollectorConfig::Rss;
    server.set("/bad", vec![Reply::new(200, "<rss>broken")]);
    assert!(ingest(&repo, &http(&config), &rss).await.is_err());
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let metrics = repo.metrics().await?;
    assert_eq!(metrics["reliability"]["attempts"], 6);
    assert_eq!(metrics["reliability"]["succeeded"], 2);
    assert_eq!(metrics["reliability"]["failed"], 4);
    assert_eq!(metrics["coverage"]["registered_sources"], 3);
    assert_eq!(metrics["coverage"]["enabled_sources"], 3);
    assert_eq!(metrics["coverage"]["successful_enabled_sources"], 1);
    assert_eq!(metrics["coverage"]["missing_data_enabled_sources"], 2);
    assert_eq!(metrics["coverage"]["stale_enabled_sources"], 1);
    assert_eq!(metrics["storage"]["documents"], 2);
    assert_eq!(metrics["storage"]["evidence"], 4);
    let sources = metrics["sources"].as_array().unwrap();
    let b = sources
        .iter()
        .find(|s| s["source_id"] == "metrics-bad")
        .unwrap();
    for code in [
        "missing_required_fields",
        "schema_changed",
        "malformed_json",
    ] {
        assert_eq!(b["failure_categories"][code], 1);
    }
    let a = sources
        .iter()
        .find(|s| s["source_id"] == "metrics-good")
        .unwrap();
    assert_eq!(a["new_unique_documents"], 2);
    assert_eq!(a["duplicate_observations"], 2);
    assert_eq!(a["publication_delay_samples"], 1);
    let mut edited = good.clone();
    edited.name = "Reviewed revision".into();
    repo.register_source(&edited).await?;
    let revisions: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM source_revisions WHERE source_id=$1")
            .bind(&good.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(revisions, 2);
    let snapshot:String=sqlx::query_scalar("SELECT source_snapshot->>'name' FROM ingestion_runs WHERE source_id=$1 ORDER BY started_at LIMIT 1").bind(&good.id).fetch_one(&pool).await?;
    assert_eq!(snapshot, good.name);
    let response = common::app(Arc::new(repo))
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("authorization", format!("Bearer {}", common::admin_token()))
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; spawns controlled worker processes"]
async fn two_worker_processes_do_not_duplicate_one_scheduled_source() -> Result<()> {
    let (repo, pool) = database().await?;
    let server = FixtureServer::start().await;
    let config = registry(&server, "worker-shared", true);
    let first = child_worker(&pool, &config).await?;
    let second = child_worker(&pool, &config).await?;
    wait_success(&pool, "worker-shared").await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let runs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ingestion_runs")
        .fetch_one(&pool)
        .await?;
    assert_eq!(runs, 1);
    assert_eq!(server.hits("/api.json"), 1);
    drop(first);
    drop(second);
    assert_eq!(repo.metrics().await?["reliability"]["succeeded"], 1);
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; checks persistent retry and enable state"]
async fn scheduled_retry_cycles_are_bounded_and_disabled_sources_cannot_run() -> Result<()> {
    let (repo, pool) = database().await?;
    let server = FixtureServer::start().await;
    let config = registry(&server, "retry-cycle", true);
    let source = &config.sources[0];
    repo.register_source(source).await?;
    assert!(repo.claim_due().await?.is_none());
    repo.configure_schedule(&source.id, true).await?;
    let first = repo.claim_due().await?.unwrap();
    assert!(repo.claim_due().await?.is_none());
    repo.fail_run(first.id, "http_status").await?;
    let (retry, streak, delay): (i32, i32, f64) = sqlx::query_as("SELECT retry_attempt,failure_streak,EXTRACT(EPOCH FROM next_due_at-r.finished_at)::double precision FROM source_state s JOIN ingestion_runs r ON r.id=$1 WHERE s.source_id=$2")
        .bind(first.id).bind(&source.id).fetch_one(&pool).await?;
    assert_eq!((retry, streak), (1, 1));
    assert!((0.49..=1.05).contains(&delay), "first retry delay {delay}");
    sqlx::query("UPDATE source_state SET next_due_at=clock_timestamp()-interval '1 second' WHERE source_id=$1").bind(&source.id).execute(&pool).await?;
    let second = repo.claim_due().await?.unwrap();
    repo.fail_run(second.id, "malformed_json").await?;
    let (retry, streak, delay): (i32, i32, f64) = sqlx::query_as("SELECT retry_attempt,failure_streak,EXTRACT(EPOCH FROM next_due_at-r.finished_at)::double precision FROM source_state s JOIN ingestion_runs r ON r.id=$1 WHERE s.source_id=$2")
        .bind(second.id).bind(&source.id).fetch_one(&pool).await?;
    assert_eq!((retry, streak), (0, 2));
    assert!(
        (59.9..=60.1).contains(&delay),
        "regular interval after attempt limit {delay}"
    );
    assert!(repo.claim_due().await?.is_none());
    assert_eq!(ingest(&repo, &http(&config), source).await?.inserted, 2);
    let streak: i32 =
        sqlx::query_scalar("SELECT failure_streak FROM source_state WHERE source_id=$1")
            .bind(&source.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(streak, 0);
    let revoked = repo.begin_run(source).await?;
    let mut disabled = source.clone();
    disabled.enabled = false;
    repo.register_source(&disabled).await?;
    assert!(repo.claim_due().await?.is_none());
    assert!(repo.begin_run(&disabled).await.is_err());
    repo.register_source(source).await?;
    assert!(
        repo.claim_due().await?.is_none(),
        "one-shot re-enabling must not rearm a disabled schedule"
    );
    assert!(
        !repo.renew_lease(revoked, 1).await?,
        "re-enabling must not resurrect a revoked owner"
    );
    let state: String = sqlx::query_scalar("SELECT error_code FROM ingestion_runs WHERE id=$1")
        .bind(revoked)
        .fetch_one(&pool)
        .await?;
    assert_eq!(state, "source_disabled");
    assert_eq!(repo.metrics().await?["reliability"]["attempts"], 4);
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; kills and restarts a controlled worker"]
async fn killed_worker_recovers_after_expiry_without_forged_success_or_duplicate_documents()
-> Result<()> {
    let (repo, pool) = database().await?;
    let server = FixtureServer::start().await;
    let config = registry(&server, "crash-source", true);
    let mut delayed = Reply::new(200, include_bytes!("fixtures/api.json").to_vec());
    delayed.delay = Duration::from_secs(10);
    server.set(
        "/api.json",
        vec![
            delayed,
            Reply::new(200, include_bytes!("fixtures/api.json").to_vec()),
        ],
    );
    let mut first = child_worker(&pool, &config).await?;
    wait_request(&server, "/api.json").await?;
    assert!(first.0.try_wait()?.is_none());
    first.0.kill()?;
    first.0.wait()?;
    let started = Instant::now();
    let second = child_worker(&pool, &config).await?;
    wait_success(&pool, "crash-source").await?;
    let duration = started.elapsed();
    eprintln!(
        "actual crash recovery seconds: {:.3}",
        duration.as_secs_f64()
    );
    assert!(duration >= Duration::from_secs(4));
    let metrics = repo.metrics().await?;
    assert_eq!(metrics["reliability"]["succeeded"], 1);
    assert_eq!(metrics["reliability"]["failed"], 1);
    assert_eq!(metrics["storage"]["documents"], 2);
    let recovered: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM ingestion_runs WHERE error_code='lease_expired'")
            .fetch_one(&pool)
            .await?;
    assert_eq!(recovered, 1);
    let unknown: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM fetches WHERE error_code='response_unobserved'")
            .fetch_one(&pool)
            .await?;
    assert_eq!(unknown, 1);
    let old: Uuid = sqlx::query_scalar("SELECT id FROM ingestion_runs WHERE state='failed'")
        .fetch_one(&pool)
        .await?;
    assert!(!repo.renew_lease(old, 1).await?);
    drop(second);
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; preserves interrupted request intent"]
async fn graceful_shutdown_audits_cancellation_and_expired_owners_cannot_publish() -> Result<()> {
    let (repo, pool) = database().await?;
    let server = FixtureServer::start().await;
    let config = registry(&server, "graceful", true);
    let mut delayed = Reply::new(200, include_bytes!("fixtures/api.json").to_vec());
    delayed.delay = Duration::from_secs(10);
    server.set("/api.json", vec![delayed]);
    let (sender, receiver) = tokio::sync::watch::channel(false);
    let shared: Arc<dyn Repository> = Arc::new(repo.clone());
    let task = tokio::spawn(scheduler::worker(
        shared,
        config.clone(),
        Duration::from_millis(10),
        receiver,
    ));
    wait_request(&server, "/api.json").await?;
    sender.send(true)?;
    tokio::time::timeout(Duration::from_secs(3), task).await???;
    let cancelled: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ingestion_runs WHERE error_code='cancelled' AND state='failed'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(cancelled, 1);
    let other = FixtureServer::start().await;
    let manual = registry(&other, "expired-owner", false);
    let source = &manual.sources[0];
    let old = repo.begin_run(source).await?;
    let raw = http(&manual)
        .request(&source.url, Duration::ZERO, "application/json")
        .await
        .unwrap();
    repo.record_fetch(old, "content", &raw).await?;
    sqlx::query("UPDATE source_state SET lease_until=clock_timestamp()-interval '1 second' WHERE active_run_id=$1").bind(old).execute(&pool).await?;
    assert_eq!(repo.recover_expired().await?, 1);
    let next = repo.begin_run(source).await?;
    assert!(
        repo.commit_run(old, &raw, &normalize(source, &raw.body)?)
            .await
            .is_err()
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    repo.fail_run(next, "test_completed").await?;
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; preserves a seeded Phase 1 schema"]
async fn migration_preserves_phase1_bytes_snapshots_ids_and_deduplication() -> Result<()> {
    use sqlx::{
        ConnectOptions,
        postgres::{PgConnectOptions, PgPoolOptions},
    };
    use std::str::FromStr;
    let original = std::env::var("TEST_DATABASE_URL")?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&original)
        .await?;
    let schema = format!("oie_legacy_{}", Uuid::new_v4().simple());
    sqlx::QueryBuilder::<sqlx::Postgres>::new("CREATE SCHEMA ")
        .push(&schema)
        .build()
        .execute(&admin)
        .await?;
    admin.close().await;
    let mut url = url::Url::parse(&original)?;
    url.query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let options = PgConnectOptions::from_str(url.as_str())?.disable_statement_logging();
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    let directory = std::env::temp_dir().join(format!("oie-v1-migrations-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&directory)?;
    std::fs::write(
        directory.join("0001_initial.sql"),
        include_str!("../migrations/0001_initial.sql"),
    )?;
    sqlx::migrate::Migrator::new(directory.as_path())
        .await?
        .run(&pool)
        .await?;
    let server = FixtureServer::start().await;
    let config = registry(&server, "phase1-source", false);
    let source = &config.sources[0];
    let mut snapshot = serde_json::to_value(source)?;
    for key in ["category", "expected_update", "schedule"] {
        snapshot.as_object_mut().unwrap().remove(key);
    }
    snapshot["policy"]
        .as_object_mut()
        .unwrap()
        .remove("reviewed_at");
    snapshot["collector"]
        .as_object_mut()
        .unwrap()
        .remove("timestamp_format");
    sqlx::query("INSERT INTO sources(id,config) VALUES($1,$2)")
        .bind(&source.id)
        .bind(&snapshot)
        .execute(&pool)
        .await?;
    let run = Uuid::new_v4();
    sqlx::query("INSERT INTO ingestion_runs(id,source_id,source_snapshot) VALUES($1,$2,$3)")
        .bind(run)
        .bind(&source.id)
        .bind(&snapshot)
        .execute(&pool)
        .await?;
    let raw = http(&config)
        .request(&source.url, Duration::ZERO, "application/json")
        .await
        .unwrap();
    sqlx::query("INSERT INTO fetches(id,run_id,purpose,requested_url,requested_at,received_at,status,response_headers,body,body_sha256,body_complete) VALUES($1,$2,'content',$3,$4,$5,200,'{}',$6,$7,true)")
        .bind(raw.id).bind(run).bind(&raw.url).bind(raw.requested_at).bind(raw.received_at).bind(&raw.body).bind(&raw.body_sha256).execute(&pool).await?;
    for doc in normalize(source, &raw.body)? {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO documents(id,content_sha256,normalization_version,title,body) VALUES($1,$2,1,$3,$4)").bind(id).bind(&doc.content_sha256).bind(&doc.title).bind(&doc.body).execute(&pool).await?;
        sqlx::query("INSERT INTO document_evidence(id,document_id,fetch_id,item_locator,observed_at) VALUES($1,$2,$3,$4,$5)").bind(Uuid::new_v4()).bind(id).bind(raw.id).bind(&doc.item_locator).bind(raw.received_at).execute(&pool).await?;
    }
    sqlx::query("UPDATE ingestion_runs SET state='succeeded',finished_at=clock_timestamp(),documents_seen=2,documents_inserted=2 WHERE id=$1").bind(run).execute(&pool).await?;
    let before: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM documents ORDER BY id")
        .fetch_all(&pool)
        .await?;
    let repo = PgRepository::from_pool(pool.clone());
    repo.migrate().await?;
    let bytes: Vec<u8> = sqlx::query_scalar("SELECT body FROM fetches WHERE id=$1")
        .bind(raw.id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(bytes, raw.body);
    let saved: serde_json::Value =
        sqlx::query_scalar("SELECT source_snapshot FROM ingestion_runs WHERE id=$1")
            .bind(run)
            .fetch_one(&pool)
            .await?;
    assert_eq!(saved, snapshot);
    let revision: Uuid =
        sqlx::query_scalar("SELECT source_revision_id FROM ingestion_runs WHERE id=$1")
            .bind(run)
            .fetch_one(&pool)
            .await?;
    assert!(!revision.is_nil());
    assert_eq!(ingest(&repo, &http(&config), source).await?.inserted, 0);
    let after: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM documents ORDER BY id")
        .fetch_all(&pool)
        .await?;
    assert_eq!(before, after);
    eprintln!("preserved migrated Phase 1 schema: {schema}");
    pool.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; injects client outage and terminates its own DB transaction"]
async fn database_outage_and_interrupted_transaction_recover_without_publishing_partial_data()
-> Result<()> {
    let (repo, pool) = database().await?;
    let schema: String = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(&pool)
        .await?;
    let mut url = url::Url::parse(&std::env::var("TEST_DATABASE_URL")?)?;
    url.query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let recovery = PgRepository::connect(url.as_str()).await?;
    let server = FixtureServer::start().await;
    let config = registry(&server, "database-outage", true);
    let mut delayed = Reply::new(200, include_bytes!("fixtures/api.json").to_vec());
    delayed.delay = Duration::from_millis(200);
    server.set("/api.json", vec![delayed]);
    let source = config.sources[0].clone();
    let collector = http(&config);
    let owned = repo.clone();
    let task = tokio::spawn(async move { ingest(&owned, &collector, &source).await });
    wait_request(&server, "/api.json").await?;
    pool.close().await;
    assert!(task.await?.is_err());
    assert_eq!(recovery.metrics().await?["reliability"]["succeeded"], 0);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(recovery.recover_expired().await?, 1);
    let connection = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(url.as_str())
        .await?;
    let mut transaction = connection.begin().await?;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *transaction)
        .await?;
    let doc = normalize(&config.sources[0], include_bytes!("fixtures/api.json"))?.remove(0);
    sqlx::query("INSERT INTO documents(id,content_sha256,normalization_version,title,body) VALUES($1,$2,1,$3,$4)").bind(Uuid::new_v4()).bind(doc.content_sha256).bind(doc.title).bind(doc.body).execute(&mut *transaction).await?;
    let killed: bool = sqlx::query_scalar("SELECT pg_terminate_backend($1)")
        .bind(pid)
        .fetch_one(&connection)
        .await?;
    assert!(killed);
    assert!(transaction.commit().await.is_err());
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents")
        .fetch_one(&connection)
        .await?;
    assert_eq!(count, 0);
    server.set(
        "/api.json",
        vec![Reply::new(
            200,
            include_bytes!("fixtures/api.json").to_vec(),
        )],
    );
    assert_eq!(
        ingest(&recovery, &http(&config), &config.sources[0])
            .await?
            .inserted,
        2
    );
    assert_eq!(recovery.metrics().await?["storage"]["documents"], 2);
    connection.close().await;
    Ok(())
}
