use std::{
    collections::BTreeMap,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use axum::{Router, extract::State, routing::get};
use oie::{
    collector::HttpCollector,
    config::{Registry, Schedule, Source},
    model::{RawResponse, RequestSlot},
    normalize::normalize,
    pipeline::ingest,
    scheduler,
    storage::{PgRepository, Repository},
};
use serde_json::json;
use sqlx::{
    ConnectOptions,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

fn payload(prefix: &str, count: usize) -> Vec<u8> {
    serde_json::to_vec(&json!({"items":(0..count).map(|i|json!({"id":format!("{prefix}-{i}"),"title":format!("Synthetic benchmark {prefix} {i}"),"body":"Synthetic CC0 fixture content. ".repeat(8)})).collect::<Vec<_>>()})).unwrap()
}

async fn observe(
    repo: &dyn Repository,
    http: &HttpCollector,
    run: Uuid,
    url: &url::Url,
    purpose: &str,
) -> Result<RawResponse> {
    let slot = loop {
        match repo
            .reserve_request(run, url, purpose, 1, http.settings.timeout_ms)
            .await?
        {
            RequestSlot::Ready(id) => break id,
            RequestSlot::Wait(wait) => {
                ensure!(
                    wait < Duration::from_secs(30),
                    "benchmark request budget unavailable"
                );
                tokio::time::sleep(wait).await;
            }
            RequestSlot::Blocked => anyhow::bail!("benchmark origin blocked"),
        }
    };
    let mut raw = http
        .request(url, Duration::ZERO, "*/*")
        .await
        .map_err(anyhow::Error::msg)?;
    raw.id = slot;
    repo.complete_request(run, purpose, &raw, Duration::ZERO, false)
        .await?;
    ensure!(
        raw.status == Some(200) && raw.body_complete && raw.error_code.is_none(),
        "benchmark fixture request failed"
    );
    Ok(raw)
}

#[tokio::main]
async fn main() -> Result<()> {
    use std::str::FromStr;
    let database = std::env::var("BENCH_DATABASE_URL")
        .map_err(|_| anyhow::anyhow!("set BENCH_DATABASE_URL to a dedicated database"))?;
    let options = PgConnectOptions::from_str(&database)?.disable_statement_logging();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let schema = format!("oie_bench_{}", Uuid::new_v4().simple());
    sqlx::QueryBuilder::<sqlx::Postgres>::new("CREATE SCHEMA ")
        .push(&schema)
        .build()
        .execute(&admin)
        .await?;
    admin.close().await;
    let mut scoped = url::Url::parse(&database)?;
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let repo = PgRepository::connect(scoped.as_str()).await?;
    repo.migrate().await?;
    let count = 500;
    let bytes = Arc::new(RwLock::new(payload("warmup", count)));
    let app = Router::new()
        .route("/robots.txt", get(|| async { "User-agent: *\nAllow: /\n" }))
        .route(
            "/data",
            get(|State(bytes): State<Arc<RwLock<Vec<u8>>>>| async move {
                bytes.read().unwrap().clone()
            }),
        )
        .with_state(bytes.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let mut registry: Registry =
        toml::from_str(include_str!("../../../config/sources.example.toml"))?;
    let mut source: Source = registry.sources.remove(1);
    source.id = "synthetic-benchmark".into();
    source.name = "Synthetic CC0 benchmark".into();
    source.url = format!("http://{address}/data").parse()?;
    source.min_interval_ms = 1;
    let http = HttpCollector::new(&registry.user_agent, registry.http)?;
    let input = bytes.read().unwrap().clone();
    for _ in 0..5 {
        std::hint::black_box(normalize(&source, &input)?);
    }
    let start = Instant::now();
    for _ in 0..100 {
        std::hint::black_box(normalize(&source, &input)?);
    }
    let normalization_secs = start.elapsed().as_secs_f64();
    let mut samples = Vec::new();
    for repetition in 0..3 {
        *bytes.write().unwrap() = payload(&format!("pipeline-{repetition}"), count);
        let start = Instant::now();
        let first = ingest(&repo, &http, &source).await?;
        let first_secs = start.elapsed().as_secs_f64();
        let start = Instant::now();
        let repeat = ingest(&repo, &http, &source).await?;
        let repeat_secs = start.elapsed().as_secs_f64();
        ensure!(
            first.inserted == count && repeat.inserted == 0 && repeat.duplicates == count,
            "dedup benchmark invariant failed"
        );
        *bytes.write().unwrap() = payload(&format!("write-{repetition}"), count);
        let run = repo.begin_run(&source).await?;
        let robots = source.url.join("/robots.txt")?;
        observe(&repo, &http, run, &robots, "robots").await?;
        let raw = observe(&repo, &http, run, &source.url, "content").await?;
        let docs = normalize(&source, &raw.body)?;
        let start = Instant::now();
        let written = repo.commit_run(run, &raw, &docs).await?;
        let write_secs = start.elapsed().as_secs_f64();
        ensure!(
            written.inserted == count,
            "write benchmark must insert new content"
        );
        let run = repo.begin_run(&source).await?;
        observe(&repo, &http, run, &robots, "robots").await?;
        let raw = observe(&repo, &http, run, &source.url, "content").await?;
        let docs = normalize(&source, &raw.body)?;
        let start = Instant::now();
        let duplicated = repo.commit_run(run, &raw, &docs).await?;
        let dedup_secs = start.elapsed().as_secs_f64();
        ensure!(
            duplicated.inserted == 0 && duplicated.duplicates == count,
            "write dedup benchmark invariant failed"
        );
        samples.push(json!({"repetition":repetition,"documents":count,"pipeline_new_secs":first_secs,"pipeline_new_docs_per_sec":count as f64/first_secs,"pipeline_duplicate_secs":repeat_secs,"write_commit_secs":write_secs,"write_docs_per_sec":count as f64/write_secs,"duplicate_commit_secs":dedup_secs}));
    }
    let (_sender, receiver) = tokio::sync::watch::channel(false);
    let start = Instant::now();
    for _ in 0..100 {
        ensure!(
            !scheduler::tick(&repo, &http, receiver.clone()).await?,
            "benchmark should have no scheduled jobs"
        );
    }
    let scheduler_secs = start.elapsed().as_secs_f64();
    source.id = "synthetic-expiry-probe".into();
    source.schedule = Some(Schedule {
        lease_secs: 1,
        ..Default::default()
    });
    let abandoned = repo.begin_run(&source).await?;
    let start = Instant::now();
    tokio::time::sleep(Duration::from_millis(1050)).await;
    ensure!(repo.recover_expired().await? == 1, "expiry recovery failed");
    let recovery_secs = start.elapsed().as_secs_f64();
    ensure!(
        !repo.renew_lease(abandoned, 1).await?,
        "expired owner was resurrected"
    );
    let metrics = repo.metrics().await?;
    ensure!(
        metrics["storage"]["documents"] == 3000,
        "unexpected document total"
    );
    server.abort();
    let report = json!({"kind":"synthetic local fixture benchmark; not real-world throughput","profile":if cfg!(debug_assertions){"debug"}else{"release"},"schema":schema,"documents_per_batch":count,"repetitions":3,"normalization":{"documents":count*100,"seconds":normalization_secs,"documents_per_second":(count*100)as f64/normalization_secs},"samples":samples,"scheduler_empty_ticks":{"ticks":100,"seconds":scheduler_secs,"mean_tick_ms":scheduler_secs*10.0},"lease_expiry_recovery":{"seconds":recovery_secs,"lease_secs":1,"injected_wait_secs":1.05,"correct":true},"storage":metrics["storage"],"notes":BTreeMap::from([("pipeline","includes leases, robots, DNS/IP checks, local HTTP, normalization and transactional persistence"),("write_commit","excludes prefetch and normalization; includes content/evidence/lease completion transaction"),("resources","measure whole application CPU and peak RSS externally; PostgreSQL is separate")])});
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
