//! CC0 deterministic synthetic fixtures. Requires dedicated TEST_DATABASE_URL and local Neo4j.
#[allow(dead_code)]
#[path = "../tests/common/mod.rs"]
mod common;
#[allow(dead_code)]
#[path = "../tests/graph_fixture/mod.rs"]
mod graph_fixture;

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use oie::{
    graph_read::{self, GraphQuery, ReadKind},
    knowledge::{self, Identifier, KnowledgeImport, ReviewSpec},
    neo4j::Neo4jClient,
    projection,
    storage::Repository,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};
use uuid::Uuid;

fn base(i: usize) -> usize {
    match i % 20 {
        1 | 3 => i - i % 20,
        4 => i - 2,
        _ => i,
    }
}
fn terms(i: usize) -> (String, String) {
    let b = base(i);
    (
        if i.is_multiple_of(5) {
            format!("대상 {b}")
        } else {
            format!("Actor {b}")
        },
        if b % 5 < 4 {
            format!("Hub {}", (b / 5) % 10)
        } else {
            format!("Target {b}")
        },
    )
}
fn negative(i: usize) -> bool {
    matches!(i % 20, 1 | 3 | 4)
}
fn body(i: usize) -> String {
    let (s, o) = terms(i);
    format!(
        "Synthetic CC0 only: {s} {} {o}; fixture {i}.{}",
        if negative(i) {
            "does not link"
        } else {
            "links"
        },
        if i.is_multiple_of(10) {
            " Explicit reported event 2024-01-01."
        } else {
            ""
        }
    )
}
fn latency(mut samples: Vec<f64>) -> Value {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    json!({"samples":n,"p50_ms":samples[(n as f64*0.50).ceil() as usize-1],"p95_ms":samples[(n as f64*0.95).ceil() as usize-1],"min_ms":samples[0],"max_ms":samples[n-1]})
}
async fn storage(pool: &sqlx::PgPool) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('allocated_schema_bytes',COALESCE(SUM(pg_total_relation_size(c.oid)),0),'relations',COALESCE(jsonb_object_agg(c.relname,pg_total_relation_size(c.oid)),'{}')) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=current_schema() AND c.relkind='r'").fetch_one(pool).await?)
}
async fn drain(pool: &sqlx::PgPool, client: &Neo4jClient, ns: Uuid) -> Result<f64> {
    let start = Instant::now();
    while projection::project_once(pool, client, ns, 50).await? {}
    ensure!(
        projection::health(pool, ns).await?["pending_events"] == 0,
        "projection still pending"
    );
    Ok(start.elapsed().as_secs_f64())
}

#[tokio::main]
async fn main() -> Result<()> {
    let count = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "500".into())
        .parse::<usize>()?;
    ensure!(
        [500, 5000].contains(&count),
        "protocol sizes are 500 and 5000"
    );
    let client = Neo4jClient::from_env()?.ok_or_else(|| anyhow::anyhow!("set NEO4J_PASSWORD"))?;
    let (repo, pool) = common::database().await?;
    let schema: String = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(&pool)
        .await?;
    let server = common::FixtureServer::start().await;
    let start = Instant::now();
    for parity in [0, 1] {
        let path = format!("/bench-{parity}.json");
        let items=(0..count).filter(|i|i%2==parity).map(|i|json!({"id":i.to_string(),"title":format!("Synthetic graph fixture {i}"),"body":body(i),"published_at":"2025-02-01T00:00:00Z","modified_at":if i%20==4{Some("2025-02-02T00:00:00Z")}else{None}})).collect::<Vec<_>>();
        server.set(
            &path,
            vec![common::Reply::new(
                200,
                serde_json::to_vec(&json!({"items":items}))?,
            )],
        );
        graph_fixture::collect(
            &repo,
            &graph_fixture::registry(&server, &format!("bench-{parity}"), &path),
        )
        .await?;
    }
    let ingestion_secs = start.elapsed().as_secs_f64();
    let before_annotations = storage(&pool).await?;
    let anchors: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT e.source_item_key,e.id FROM document_evidence e")
            .fetch_all(&pool)
            .await?;
    let anchors = anchors.into_iter().collect::<BTreeMap<_, _>>();
    ensure!(anchors.len() == count, "fixture evidence count mismatch");
    let mut ids = BTreeMap::<usize, String>::new();
    let mut prepared = Vec::new();
    let start = Instant::now();
    for i in 0..count {
        // Correction IDs depend on earlier committed claims; flush before that dependency.
        if i % 20 == 4 && !prepared.is_empty() {
            let inputs = std::mem::take(&mut prepared);
            let keys = inputs.iter().map(|(i, _)| *i).collect::<Vec<_>>();
            let claims = inputs.into_iter().map(|(_, c)| c).collect();
            for (key, id) in keys
                .into_iter()
                .zip(knowledge::import(&pool, &KnowledgeImport { claims }).await?)
            {
                ids.insert(key, id);
            }
        }
        let b = base(i);
        let (s, o) = terms(i);
        let mut anchor = oie::knowledge::EvidenceAnchor {
            evidence_id: anchors[&i.to_string()],
            quote: body(i),
            stance: "supports".into(),
            independence: "unknown".into(),
            lineage_key: None,
            origin_evidence_id: None,
            review_basis: String::new(),
        };
        if i % 20 == 3 {
            anchor.independence = "repetition".into();
            anchor.origin_evidence_id = Some(anchors[&(i - 2).to_string()]);
            anchor.review_basis = "Synthetic text repeats the preceding negative assertion".into();
        }
        let mut claim =
            graph_fixture::claim(&format!("bench-{}", i % 2), &format!("thread-{b}"), anchor);
        claim.predicate = "links".into();
        claim.subject = graph_fixture::mention(&s, &format!("actor-{b}"));
        claim.subject.language = Some(if i % 5 == 0 { "ko" } else { "en" }.into());
        claim.object = graph_fixture::mention(&o, &format!("object-{o}"));
        claim.polarity = !negative(i);
        if i % 10 == 0 {
            claim.event_time = Some("2024-01-01T00:00:00Z".parse()?);
            claim.valid_from = claim.event_time;
            claim.valid_to = Some("2024-02-01T00:00:00Z".parse()?);
            claim.reported_event_key = Some(format!("event-{b}"));
        }
        if i % 20 == 4 {
            claim.supersedes = Some(ids[&(i - 2)].clone());
            claim.revision_reason = "source_correction".into();
        }
        if i % 10 == 6 {
            claim.subject.identifier = None;
            claim.subject.candidates = vec![
                Identifier {
                    namespace: "fixture".into(),
                    value: format!("candidate-{b}-a"),
                },
                Identifier {
                    namespace: "fixture".into(),
                    value: format!("candidate-{b}-b"),
                },
            ];
        }
        if i % 10 == 7 {
            claim.subject.identifier = None;
        }
        prepared.push((i, claim));
        if prepared.len() >= 100 || i + 1 == count {
            let inputs = std::mem::take(&mut prepared);
            let keys = inputs.iter().map(|(i, _)| *i).collect::<Vec<_>>();
            let claims = inputs.into_iter().map(|(_, c)| c).collect();
            for (key, id) in keys
                .into_iter()
                .zip(knowledge::import(&pool, &KnowledgeImport { claims }).await?)
            {
                ids.insert(key, id);
            }
        }
    }
    // Explicit opposing evidence is appended to the positive claim; both assertions survive.
    for i in (0..count).step_by(20) {
        let mut first = graph_fixture::claim(
            "bench-0",
            &format!("thread-{i}"),
            oie::knowledge::EvidenceAnchor {
                evidence_id: anchors[&i.to_string()],
                quote: body(i),
                stance: "supports".into(),
                independence: "unknown".into(),
                lineage_key: None,
                origin_evidence_id: None,
                review_basis: String::new(),
            },
        );
        first.predicate = "links".into();
        let (s, o) = terms(i);
        first.subject = graph_fixture::mention(&s, &format!("actor-{i}"));
        first.subject.language = Some("ko".into());
        first.object = graph_fixture::mention(&o, &format!("object-{o}"));
        first.event_time = Some("2024-01-01T00:00:00Z".parse()?);
        first.valid_from = first.event_time;
        first.valid_to = Some("2024-02-01T00:00:00Z".parse()?);
        first.reported_event_key = Some(format!("event-{i}"));
        let mut contra = first.evidence[0].clone();
        contra.evidence_id = anchors[&(i + 1).to_string()];
        contra.quote = body(i + 1);
        contra.stance = "contradicts".into();
        first.evidence.push(contra);
        first.review = Some(ReviewSpec {
            state: "disputed".into(),
            basis: "Explicit synthetic opposing-source fixture; no truth decision".into(),
            evidence_ids: first.evidence.iter().map(|a| a.evidence_id).collect(),
        });
        ensure!(
            knowledge::import(
                &pool,
                &KnowledgeImport {
                    claims: vec![first]
                }
            )
            .await?[0]
                == ids[&i],
            "dispute changed immutable claim identity"
        );
    }
    let annotation_secs = start.elapsed().as_secs_f64();
    let annotation_storage = storage(&pool).await?;
    ensure!(
        repo.integrity().await?["ok"] == true,
        "benchmark evidence integrity failed"
    );
    let entities: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM knowledge_entities")
        .fetch_one(&pool)
        .await?;
    let claims: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM knowledge_claims")
        .fetch_one(&pool)
        .await?;
    ensure!(claims == count as i64, "claim count mismatch");
    let ns = projection::create_target(&pool, &format!("benchmark-{count}-a")).await?;
    let projection_secs = drain(&pool, &client, ns).await?;
    let verify_start = Instant::now();
    let verified = projection::verify(&pool, &client, ns).await?;
    ensure!(verified["ok"] == true, "graph fingerprint mismatch");
    let verification_secs = verify_start.elapsed().as_secs_f64();
    let ns2 = projection::create_target(&pool, &format!("benchmark-{count}-b")).await?;
    let rebuild_secs = drain(&pool, &client, ns2).await?;
    let second = projection::verify(&pool, &client, ns2).await?;
    ensure!(
        second["ok"] == true && verified["actual"] == second["actual"],
        "rebuild fingerprints differ"
    );
    let replay_secs = drain(&pool, &client, ns).await?;
    ensure!(
        client.fingerprint(ns).await? == client.fingerprint(ns2).await?,
        "replay introduced duplicates"
    );
    let known: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&pool)
        .await?;
    let mut temporal = Vec::new();
    let mut traversal = Vec::new();
    let mut evidence = Vec::new();
    let mut truncated = 0;
    let hub = knowledge::stable_id("entity", &(1, "fixture", "object-Hub 0"))?;
    for sample in 0..105 {
        let at = Instant::now();
        let temporal_query = graph_read::read(
            &pool,
            ReadKind::Claims,
            None,
            &GraphQuery {
                as_of: Some(known),
                event_from: Some("2024-01-01T00:00:00Z".parse()?),
                event_to: Some("2024-02-01T00:00:00Z".parse()?),
                limit: Some(20),
                ..Default::default()
            },
        )
        .await?;
        ensure!(
            !temporal_query["claims"].as_array().unwrap().is_empty(),
            "temporal query returned no event claims"
        );
        let t = at.elapsed().as_secs_f64() * 1000.;
        let at = Instant::now();
        let material = graph_read::read(
            &pool,
            ReadKind::Evidence,
            Some(&anchors[&(sample * 47 % count).to_string()].to_string()),
            &GraphQuery::default(),
        )
        .await?;
        ensure!(!material["evidence"].is_null(), "evidence lookup failed");
        let e = at.elapsed().as_secs_f64() * 1000.;
        let at = Instant::now();
        let view = client.traverse(ns, &hub, 3, 40, Some(known)).await?;
        ensure!(
            !view["nodes"].as_array().unwrap().is_empty(),
            "traversal root missing"
        );
        let g = at.elapsed().as_secs_f64() * 1000.;
        if sample >= 5 {
            temporal.push(t);
            evidence.push(e);
            traversal.push(g);
            if view["truncated"] == true {
                truncated += 1;
            }
        }
    }
    let logical_nodes: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(length(payload::text)),0)::bigint FROM graph_outbox",
    )
    .fetch_one(&pool)
    .await?;
    let docs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents")
        .fetch_one(&pool)
        .await?;
    ensure!(docs == count as i64, "document count mismatch");
    let nodes = verified["actual"]["nodes"].as_f64().unwrap();
    let edges = verified["actual"]["edges"].as_f64().unwrap();
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"dataset":"deterministic synthetic CC0, never real-world intelligence","size":count,"schema":schema,"namespace_a":ns,"namespace_b":ns2,"documents":docs,"claims":claims,"entities":entities,"ingestion_secs":ingestion_secs,"annotation_secs":annotation_secs,"entity_creation_per_second_including_annotation_work":entities as f64/annotation_secs,"projection_secs":projection_secs,"nodes_per_second":nodes/projection_secs,"relationships_per_second":edges/projection_secs,"verification_secs":verification_secs,"rebuild_secs":rebuild_secs,"replay_pending_secs":replay_secs,"fingerprint":verified["actual"],"rebuild_equal":verified["actual"]==second["actual"],"temporal_queries":latency(temporal),"evidence_lookups":latency(evidence),"three_hop_traversals":latency(traversal),"truncated_traversal_samples":truncated,"pg_before_annotations":before_annotations,"pg_after_annotations":annotation_storage,"pg_final":storage(&pool).await?,"pg_outbox_json_text_bytes":logical_nodes,"neo4j_logical_storage":client.storage_summary(ns).await?,"projection_health":projection::health(&pool,ns).await?,"integrity":repo.integrity().await?})
        )?
    );
    Ok(())
}
