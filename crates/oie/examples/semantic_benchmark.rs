//! CPU-only, authored CC0 workloads; repetitions measure cost, never increase gold sample size.
#[allow(dead_code)]
#[path = "../tests/common/mod.rs"]
mod common;
#[allow(dead_code)]
#[path = "../tests/graph_fixture/mod.rs"]
mod graph_fixture;

use anyhow::{Result, ensure};
use oie::{
    neo4j::Neo4jClient,
    projection,
    semantic::{
        self, SemanticExtractor,
        extract::{ClaimExtractor, RuleClaimExtractor, RuleExtractor},
        resolve, store,
    },
    storage::Repository,
};
use serde_json::{Value, json};
use std::{hint::black_box, time::Instant};
use uuid::Uuid;

fn latency(mut samples: Vec<f64>) -> Value {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    json!({"samples":n,"p50_ms":samples[(n as f64*0.5).ceil() as usize-1],"p95_ms":samples[(n as f64*0.95).ceil() as usize-1]})
}
fn measure<F: FnMut(usize) -> Result<usize>>(count: usize, mut f: F) -> Result<Value> {
    for i in 0..5 {
        black_box(f(i)?);
    }
    let mut samples = Vec::with_capacity(count);
    let mut outputs = 0;
    let total = Instant::now();
    for i in 0..count {
        let at = Instant::now();
        outputs += black_box(f(i)?);
        samples.push(at.elapsed().as_secs_f64() * 1000.);
    }
    let secs = total.elapsed().as_secs_f64();
    Ok(
        json!({"seconds":secs,"documents_per_second":count as f64/secs,"outputs":outputs,"outputs_per_second":outputs as f64/secs,"latency":latency(samples)}),
    )
}
async fn drain(pool: &sqlx::PgPool, client: &Neo4jClient, namespace: Uuid) -> Result<f64> {
    let at = Instant::now();
    while projection::project_once(pool, client, namespace, 50).await? {}
    ensure!(
        projection::health(pool, namespace).await?["pending_events"] == 0,
        "pending projection events"
    );
    Ok(at.elapsed().as_secs_f64())
}
#[tokio::main]
async fn main() -> Result<()> {
    let count: usize = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "200".into())
        .parse()?;
    ensure!(
        [200, 2000].contains(&count),
        "protocol sizes are 200 or 2000"
    );
    let config: semantic::Config =
        serde_json::from_str(include_str!("../../../config/semantics.example.json"))?;
    let cases = include_str!("../tests/fixtures/semantic/heldout.jsonl")
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let texts = cases
        .iter()
        .map(|c| c["text"].as_str().unwrap())
        .collect::<Vec<_>>();
    let prepared = texts
        .iter()
        .map(|t| RuleExtractor.extract("", t, "evaluation", true, &config))
        .collect::<Result<Vec<_>>>()?;
    let recognition = measure(count, |i| {
        Ok(semantic::extract::recognize("", texts[i % texts.len()], &config)?.len())
    })?;
    let generation = measure(count, |i| {
        Ok(resolve::generate(
            &prepared[i % prepared.len()],
            "evaluation",
            true,
            &config,
            false,
        )?
        .len())
    })?;
    let claims = measure(count, |i| {
        Ok(RuleClaimExtractor
            .claims(
                "",
                texts[i % texts.len()],
                &prepared[i % prepared.len()].mentions,
            )?
            .0
            .len())
    })?;
    let mut strategies = serde_json::Map::new();
    strategies.insert(
        "conservative".into(),
        measure(count, |i| {
            Ok(RuleExtractor
                .extract("", texts[i % texts.len()], "evaluation", true, &config)?
                .claims
                .len())
        })?,
    );
    strategies.insert(
        "alias_first".into(),
        measure(count, |i| {
            Ok(
                RuleExtractor::alias_only("", texts[i % texts.len()], "evaluation", true, &config)?
                    .claims
                    .len(),
            )
        })?,
    );
    let comparisons = cases
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c["comparison"].as_str().map(|t| (i, t)))
        .map(|(i, t)| {
            Ok((
                i,
                RuleExtractor.extract("", t, "evaluation", true, &config)?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let contradiction = measure(count, |i| {
        let (at, right) = &comparisons[i % comparisons.len()];
        let left = &prepared[*at];
        Ok(usize::from(
            left.claims
                .first()
                .zip(right.claims.first())
                .and_then(|(a, b)| resolve::correlate(a, left, b, right))
                .is_some(),
        ))
    })?;
    let client =
        Neo4jClient::from_env()?.ok_or_else(|| anyhow::anyhow!("set local NEO4J_PASSWORD"))?;
    let (repo, pool) = common::database().await?;
    let schema: String = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(&pool)
        .await?;
    let server = common::FixtureServer::start().await;
    let items = (0..count).map(|i|json!({"id":i.to_string(),"title":format!("CC0 semantic workload {i}"),"body":texts[i%texts.len()],"published_at":"2001-01-01T00:00:00Z"})).collect::<Vec<_>>();
    server.set(
        "/semantic-benchmark.json",
        vec![common::Reply::new(
            200,
            serde_json::to_vec(&json!({"items":items}))?,
        )],
    );
    let at = Instant::now();
    graph_fixture::collect(
        &repo,
        &graph_fixture::registry(&server, "semantic-benchmark", "/semantic-benchmark.json"),
    )
    .await?;
    let ingestion_secs = at.elapsed().as_secs_f64();
    let anchors: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM document_evidence ORDER BY id")
        .fetch_all(&pool)
        .await?;
    ensure!(anchors.len() == count, "evidence count mismatch");
    let mut runs = Vec::new();
    let mut writes = Vec::new();
    let at = Instant::now();
    for evidence in &anchors {
        let at = Instant::now();
        runs.push(
            store::interpret(&pool, *evidence, &config, &RuleExtractor, None, "initial").await?,
        );
        writes.push(at.elapsed().as_secs_f64() * 1000.);
    }
    let write_secs = at.elapsed().as_secs_f64();
    let at = Instant::now();
    for run in &runs {
        store::review_run(&pool,&store::RunReview{run_id:run.clone(),decision:"approved".into(),supersedes:None,
            basis:"Explicit acceptance of authored CC0 performance fixture interpretation only; no truth or identity promotion".into()}).await?;
    }
    let review_secs = at.elapsed().as_secs_f64();
    ensure!(
        repo.integrity().await?["ok"] == true,
        "semantic integrity failed"
    );
    let namespace_a =
        projection::create_target(&pool, &format!("semantic-benchmark-{count}-a")).await?;
    let projection_secs = drain(&pool, &client, namespace_a).await?;
    let first = projection::verify(&pool, &client, namespace_a).await?;
    ensure!(first["ok"] == true, "projection mismatch");
    let namespace_b =
        projection::create_target(&pool, &format!("semantic-benchmark-{count}-b")).await?;
    let rebuild_secs = drain(&pool, &client, namespace_b).await?;
    let second = projection::verify(&pool, &client, namespace_b).await?;
    ensure!(
        second["ok"] == true && first["actual"] == second["actual"],
        "rebuild mismatch"
    );
    let replay_secs = drain(&pool, &client, namespace_a).await?;
    ensure!(
        client.fingerprint(namespace_a).await? == client.fingerprint(namespace_b).await?,
        "replay introduced duplicates"
    );
    let counts: Value = sqlx::query_scalar("SELECT jsonb_build_object('runs',(SELECT COUNT(*) FROM semantic_runs),'mentions',(SELECT COUNT(*) FROM semantic_objects WHERE kind='mention'),'candidates',(SELECT COUNT(*) FROM semantic_objects WHERE kind='candidate'),'claims',(SELECT COUNT(*) FROM semantic_objects WHERE kind='claim'),'resolved_entities',(SELECT COUNT(*) FROM knowledge_entities))").fetch_one(&pool).await?;
    let bytes: i64 = sqlx::query_scalar("SELECT SUM(pg_total_relation_size(c.oid))::bigint FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=current_schema() AND c.relkind='r'").fetch_one(&pool).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"size":count,"quality_sample_size":200,"workload":"repeated heldout CC0 cases, unique document titles; not independent quality samples","schema":schema,"namespace_a":namespace_a,"namespace_b":namespace_b,
        "recognition":recognition,"candidate_generation_and_ranking":generation,"claim_extraction":claims,"full_pipeline":strategies,"correlation":contradiction,
        "ingestion_secs":ingestion_secs,"pg_write_secs":write_secs,"pg_interpretations_per_second":count as f64/write_secs,"pg_write_latency":latency(writes),"pg_review_secs":review_secs,
        "projection_secs":projection_secs,"rebuild_secs":rebuild_secs,"empty_replay_secs":replay_secs,"fingerprint":first["actual"],"rebuild_equal":first["actual"]==second["actual"],
        "nodes_per_second":first["actual"]["nodes"].as_f64().unwrap()/projection_secs,"edges_per_second":first["actual"]["edges"].as_f64().unwrap()/projection_secs,
        "counts":counts,"pg_schema_allocated_bytes":bytes,"sample_run":runs[0],"sample_evidence":anchors[0],"neo4j_logical_storage":client.storage_summary(namespace_a).await?})
        )?
    );
    Ok(())
}
