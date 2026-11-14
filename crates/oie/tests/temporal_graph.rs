#[allow(dead_code)]
mod common;
mod graph_fixture;

use anyhow::Result;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::{DateTime, Utc};
use graph_fixture::*;
use oie::{
    access::ApiAccess,
    api,
    graph_read::{self, GraphQuery, ReadKind},
    knowledge::{self, Identifier, KnowledgeImport, ReviewSpec},
    neo4j::Neo4jClient,
    projection, resilience,
    storage::Repository,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tower::ServiceExt;
use uuid::Uuid;

fn graph() -> Result<Neo4jClient> {
    Neo4jClient::from_env()?
        .ok_or_else(|| anyhow::anyhow!("set NEO4J_PASSWORD for isolated graph tests"))
}
async fn add(pool: &sqlx::PgPool, claim: knowledge::ClaimInput) -> Result<String> {
    Ok(knowledge::import(
        pool,
        &KnowledgeImport {
            claims: vec![claim],
        },
    )
    .await?
    .remove(0))
}
async fn drain(pool: &sqlx::PgPool, client: &Neo4jClient, ns: Uuid) -> Result<()> {
    while projection::project_once(pool, client, ns, 50).await? {}
    assert_eq!(projection::health(pool, ns).await?["pending_events"], 0);
    Ok(())
}
async fn get(app: &axum::Router, path: &str, token: Option<&str>) -> Result<(StatusCode, Value)> {
    let mut request = Request::builder().uri(path);
    if let Some(token) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let result = app.clone().oneshot(request.body(Body::empty())?).await?;
    let status = result.status();
    let body = to_bytes(result.into_body(), 4 * 1024 * 1024).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(json!(null))))
}

#[tokio::test]
#[ignore = "requires dedicated TEST_DATABASE_URL; preserves isolated synthetic schema"]
async fn evidence_anchored_claims_preserve_corrections_ambiguity_and_independent_times()
-> Result<()> {
    let (repo, pool) = common::database().await?;
    let server = seed(&repo).await?;
    let initial = anchor(&pool, "a", "initial").await?;
    let opposite = anchor(&pool, "b", "opposite").await?;
    let mut first = claim("a", "supply", initial.clone());
    first.event_time = Some("2024-01-01T00:00:00Z".parse()?);
    first.valid_from = first.event_time;
    first.valid_to = Some("2024-02-01T00:00:00Z".parse()?);
    first.reported_event_key = Some("synthetic-supply-2024".into());
    let first_id = add(&pool, first.clone()).await?;
    let known: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&pool)
        .await?;
    assert_eq!(add(&pool, first.clone()).await?, first_id);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM knowledge_claims")
            .fetch_one(&pool)
            .await?,
        1
    );
    let before = graph_read::read(
        &pool,
        ReadKind::Claims,
        None,
        &GraphQuery {
            as_of: Some(known),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(before["claims"][0]["verification"]["state"], "unverified");
    assert_eq!(before["claims"][0]["support"][0]["source_id"], "a");
    assert!(before["claims"][0]["support"][0]["source_snapshot"].is_object());
    let mut negative = claim("b", "negative", opposite.clone());
    negative.polarity = false;
    let negative_id = add(&pool, negative).await?;
    let mut disagree = first.clone();
    let mut contra = opposite.clone();
    contra.stance = "contradicts".into();
    disagree.evidence.push(contra);
    disagree.review = Some(ReviewSpec {
        state: "disputed".into(),
        basis: "Synthetic sources explicitly disagree; no truth decision".into(),
        evidence_ids: vec![initial.evidence_id, opposite.evidence_id],
    });
    assert_eq!(add(&pool, disagree).await?, first_id);
    let contradictions = graph_read::read(
        &pool,
        ReadKind::Contradictions,
        Some(&first_id),
        &GraphQuery::default(),
    )
    .await?;
    assert_eq!(
        contradictions["contradictions"][0]["related_claim_ids"][0],
        negative_id
    );
    let mut correction = claim("a", "supply", anchor(&pool, "a", "correction").await?);
    correction.polarity = false;
    correction.subject.text = "알파".into();
    correction.subject.language = Some("ko".into());
    correction.supersedes = Some(first_id.clone());
    correction.revision_reason = "source_correction".into();
    let corrected = add(&pool, correction.clone()).await?;
    let historical = graph_read::read(
        &pool,
        ReadKind::Claims,
        None,
        &GraphQuery {
            as_of: Some(known),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(historical["claims"].as_array().unwrap().len(), 1);
    assert_eq!(historical["claims"][0]["superseded_as_of"], false);
    assert_eq!(
        historical["claims"][0]["verification"]["state"],
        "unverified"
    );
    let now = graph_read::read(&pool, ReadKind::Claims, None, &GraphQuery::default()).await?;
    let old = now["claims"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == first_id)
        .unwrap();
    assert_eq!(old["superseded_as_of"], true);
    assert_eq!(old["verification"]["state"], "disputed");
    let corrected_row = now["claims"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == corrected)
        .unwrap();
    assert!(corrected_row["event_time"].is_null());
    assert!(corrected_row["valid_from"].is_null());
    let event = graph_read::read(
        &pool,
        ReadKind::Claims,
        None,
        &GraphQuery {
            event_from: first.event_time,
            event_to: first.valid_to,
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(event["claims"].as_array().unwrap().len(), 1);
    assert!(
        graph_read::read(
            &pool,
            ReadKind::Claims,
            None,
            &GraphQuery {
                valid_at: first.valid_to,
                ..Default::default()
            }
        )
        .await?["claims"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let entities =
        graph_read::read(&pool, ReadKind::Entities, None, &GraphQuery::default()).await?;
    assert_eq!(entities["entities"].as_array().unwrap().len(), 2);
    assert!(
        entities["entities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["aliases"].as_array().unwrap().len() == 2)
    );
    assert!(
        !serde_json::to_string(
            &graph_read::read(
                &pool,
                ReadKind::Entities,
                None,
                &GraphQuery {
                    as_of: Some(known),
                    ..Default::default()
                }
            )
            .await?
        )?
        .contains("알파")
    );
    let mut ambiguous = claim("a", "ambiguous", anchor(&pool, "a", "ambiguous").await?);
    ambiguous.subject.text = "Shared".into();
    ambiguous.subject.identifier = None;
    ambiguous.subject.candidates = vec![
        Identifier {
            namespace: "fixture".into(),
            value: "x".into(),
        },
        Identifier {
            namespace: "fixture".into(),
            value: "y".into(),
        },
    ];
    let amb_id = add(&pool, ambiguous.clone()).await?;
    assert_eq!(
        graph_read::read(
            &pool,
            ReadKind::Claim,
            Some(&amb_id),
            &GraphQuery::default()
        )
        .await?["claims"][0]["subject"]["resolution_state"],
        "ambiguous"
    );
    ambiguous.external_key = "unresolved".into();
    ambiguous.subject.candidates.clear();
    add(&pool, ambiguous).await?;
    let mut fabricated = first.clone();
    fabricated.external_key = "bad".into();
    fabricated.evidence[0].quote = "invented quote".into();
    assert!(add(&pool, fabricated).await.is_err());
    let mut unverified = first.clone();
    unverified.review = Some(ReviewSpec {
        state: "independently_verified".into(),
        basis: "This intentionally insufficient test must be rejected".into(),
        evidence_ids: vec![initial.evidence_id],
    });
    assert!(add(&pool, unverified).await.is_err());
    let repeated = anchor(&pool, "b", "repeat").await?;
    let mut repetition = claim("b", "repeat", repeated);
    repetition.evidence[0].independence = "repetition".into();
    repetition.evidence[0].origin_evidence_id = Some(initial.evidence_id);
    repetition.evidence[0].review_basis = "Synthetic fixture explicitly repeats A".into();
    add(&pool, repetition.clone()).await?;
    repetition.evidence.push(initial.clone());
    repetition.review = Some(ReviewSpec {
        state: "independently_verified".into(),
        basis: "Two articles include repetition, so this must fail".into(),
        evidence_ids: repetition.evidence.iter().map(|a| a.evidence_id).collect(),
    });
    assert!(add(&pool, repetition).await.is_err());
    let mut reviewed = claim("a", "reviewed", initial.clone());
    reviewed
        .evidence
        .push(anchor(&pool, "b", "independent").await?);
    for (index, anchor) in reviewed.evidence.iter_mut().enumerate() {
        anchor.independence = "reviewed_independent".into();
        anchor.lineage_key = Some(format!("synthetic-original-{index}"));
        anchor.review_basis =
            "Fixture declares separately authored source lineages; operator attestation only"
                .into();
    }
    let reviewed_id = add(&pool, reviewed.clone()).await?;
    assert_eq!(
        graph_read::read(
            &pool,
            ReadKind::Claim,
            Some(&reviewed_id),
            &GraphQuery::default()
        )
        .await?["claims"][0]["verification"]["state"],
        "unverified"
    );
    reviewed.review = Some(ReviewSpec {
        state: "independently_verified".into(),
        basis: "Explicit operator attestation over two reviewed synthetic source lineages".into(),
        evidence_ids: reviewed.evidence.iter().map(|a| a.evidence_id).collect(),
    });
    assert_eq!(add(&pool, reviewed).await?, reviewed_id);
    let verified = graph_read::read(
        &pool,
        ReadKind::Claim,
        Some(&reviewed_id),
        &GraphQuery::default(),
    )
    .await?;
    assert_eq!(
        verified["claims"][0]["verification"]["state"],
        "independently_verified"
    );
    assert_eq!(verified["claims"][0]["assertion_type"], "reported_claim");
    collect(&repo, &registry(&server, "a", "/a.json")).await?;
    let mut repeated_observation = first.clone();
    repeated_observation.evidence = vec![anchor(&pool, "a", "initial").await?];
    assert_eq!(add(&pool, repeated_observation).await?, first_id);
    assert_eq!(
        graph_read::read(
            &pool,
            ReadKind::Claim,
            Some(&first_id),
            &GraphQuery::default()
        )
        .await?["claims"][0]["support_count"],
        3
    );
    let changes = graph_read::read(
        &pool,
        ReadKind::Changes,
        None,
        &GraphQuery {
            from: Some(known),
            to: Some(Utc::now()),
            ..Default::default()
        },
    )
    .await?;
    assert!(!changes["changes"].as_array().unwrap().is_empty());
    assert_eq!(repo.integrity().await?["ok"], true);
    assert!(repo.retention().await?["graph_and_annotations"].is_object());
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL + Neo4j; preserves isolated schema and graph namespaces"]
async fn graph_rebuild_replay_constraints_and_authorization_preserve_provenance() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let _server = seed(&repo).await?;
    let client = graph()?;
    let first = claim("a", "supply", anchor(&pool, "a", "initial").await?);
    let id = add(&pool, first).await?;
    let a = projection::create_target(&pool, "test-rebuild-a").await?;
    drain(&pool, &client, a).await?;
    let original = client.fingerprint(a).await?;
    assert_eq!(projection::verify(&pool, &client, a).await?["ok"], true);
    assert!(original.nodes > 20 && original.edges > 20);
    drain(&pool, &client, a).await?;
    assert_eq!(client.fingerprint(a).await?, original);
    let b = projection::create_target(&pool, "test-rebuild-b").await?;
    drain(&pool, &client, b).await?;
    assert_eq!(client.fingerprint(b).await?, original);
    // An immutable-ID collision must abort the whole Neo4j implicit transaction.
    let lease_ns = projection::create_target(&pool, "test-collision").await?;
    let lease = projection::claim(&pool, lease_ns, 50, 30).await?.unwrap();
    client.apply(lease_ns, &lease.owner, &lease.batch).await?;
    let baseline = client.fingerprint(lease_ns).await?;
    let mut invalid = lease.batch.clone();
    invalid.nodes.values_mut().next().unwrap().properties["tampered"] = json!(true);
    invalid.nodes.insert(
        "aaa-new".into(),
        projection::GraphNode {
            id: "aaa-new".into(),
            kind: "Entity".into(),
            known_at_us: 1,
            properties: json!({"fixture":true}),
        },
    );
    assert!(
        client
            .apply(lease_ns, &lease.owner, &invalid)
            .await
            .is_err()
    );
    assert_eq!(client.fingerprint(lease_ns).await?, baseline);
    let mut missing = lease.batch.clone();
    let mut edge = missing.edges.values().next().unwrap().clone();
    edge.id = "synthetic-missing-endpoint".into();
    edge.to = "never-created".into();
    missing.edges.insert(edge.id.clone(), edge);
    assert!(
        client
            .apply(lease_ns, &lease.owner, &missing)
            .await
            .is_err()
    );
    assert_eq!(client.fingerprint(lease_ns).await?, baseline);
    assert!(
        client
            .apply(lease_ns, "foreign-owner", &lease.batch)
            .await
            .is_err()
    );
    let reader = Uuid::new_v4().simple().to_string();
    let admin = Uuid::new_v4().simple().to_string();
    let app = api::router_with_graph(
        Arc::new(repo.clone()),
        ApiAccess::new(Some(&reader), Some(&admin))?,
        Some(client.clone()),
        Some(a),
    );
    for path in [
        "/graph/entities",
        "/graph/claims",
        "/graph/neighborhood/entity:unknown",
    ] {
        assert_eq!(get(&app, path, None).await?.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        get(&app, "/projection/health", Some(&reader)).await?.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get(&app, "/projection/health", Some(&admin)).await?.1["neo4j"]["counts_match_checkpoint"],
        true
    );
    let material = get(&app, &format!("/graph/claims/{id}"), Some(&reader)).await?;
    assert_eq!(material.0, StatusCode::OK);
    assert_eq!(material.1["claims"][0]["source_id"], "a");
    let view = get(
        &app,
        &format!("/graph/neighborhood/{id}?depth=3&limit=30"),
        Some(&reader),
    )
    .await?;
    assert_eq!(view.0, StatusCode::OK);
    assert!(
        view.1["graph"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|edge| edge["provenance"].is_object())
    );
    assert!(!serde_json::to_string(&view.1)?.contains("status yes"));
    for path in [
        "/graph/claims?cypher=MATCH",
        "/graph/claims?limit=101",
        "/graph/neighborhood/x?depth=4",
        "/graph/evidence/invalid",
        "/graph/changes",
    ] {
        assert_eq!(
            get(&app, path, Some(&reader)).await?.0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        get(&app, "/graph/claims?q=%27%20OR%201%3D1%20--", Some(&reader))
            .await?
            .1["claims"],
        json!([])
    );
    let evidence = anchor(&pool, "a", "initial").await?;
    let detail = get(
        &app,
        &format!("/graph/evidence/{}", evidence.evidence_id),
        Some(&reader),
    )
    .await?
    .1;
    assert_eq!(detail["raw_download_available"], false);
    assert!(detail["evidence"]["source_snapshot"].is_object());
    assert_eq!(repo.integrity().await?["ok"], true);
    // Corrupt only this test namespace: hashes must be recomputed, not trusted as stored labels.
    let tamper = serde_json::json!({"statement":"MATCH (n:OIERecord {namespace:$namespace,id:$id}) SET n.payload_json='[1,{}]' RETURN count(n)","parameters":{"namespace":lease_ns.to_string(),"id":lease.batch.nodes.keys().next().unwrap()}});
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()?
        .post(format!(
            "{}/db/{}/query/v2",
            std::env::var("NEO4J_HTTP_URL").unwrap_or_else(|_| "http://127.0.0.1:7474".into()),
            std::env::var("NEO4J_DATABASE").unwrap_or_else(|_| "neo4j".into())
        ))
        .basic_auth(
            std::env::var("NEO4J_USER").unwrap_or_else(|_| "neo4j".into()),
            Some(std::env::var("NEO4J_PASSWORD")?),
        )
        .header("content-type", "application/json")
        .body(serde_json::to_vec(&tamper)?)
        .send()
        .await?;
    assert!(response.status().is_success());
    assert!(client.fingerprint(lease_ns).await.is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL + Neo4j; exercises post-Neo4j/pre-PostgreSQL crash window"]
async fn projector_crash_leases_concurrency_and_outage_recover_without_losing_ingestion()
-> Result<()> {
    let (repo, pool) = common::database().await?;
    let server = seed(&repo).await?;
    let client = graph()?;
    let ns = projection::create_target(&pool, "test-after-neo-before-ack").await?;
    let (a, b, c, d) = tokio::join!(
        projection::claim(&pool, ns, 50, 1),
        projection::claim(&pool, ns, 50, 1),
        projection::claim(&pool, ns, 50, 1),
        projection::claim(&pool, ns, 50, 1)
    );
    let leases = [a?, b?, c?, d?];
    assert_eq!(leases.iter().filter(|v| v.is_some()).count(), 1);
    let lease = leases.into_iter().flatten().next().unwrap();
    client.apply(ns, &lease.owner, &lease.batch).await?;
    let before = client.fingerprint(ns).await?;
    assert_eq!(projection::health(&pool, ns).await?["completed_events"], 0);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(projection::acknowledge(&pool, &lease).await.is_err());
    let recovered = projection::claim(&pool, ns, 50, 30).await?.unwrap();
    assert_ne!(lease.token, recovered.token);
    client.apply(ns, &recovered.owner, &recovered.batch).await?;
    projection::acknowledge(&pool, &recovered).await?;
    assert_eq!(client.fingerprint(ns).await?, before);
    drain(&pool, &client, ns).await?;
    let offline = Neo4jClient::new(
        "http://127.0.0.1:9",
        "fixture",
        "not-a-real-credential",
        "neo4j",
    )?;
    let out = projection::create_target(&pool, "test-outage").await?;
    assert!(
        projection::project_once(&pool, &offline, out, 50)
            .await
            .is_err()
    );
    let state = projection::health(&pool, out).await?;
    assert_eq!(state["retry_attempt"], 1);
    assert_eq!(state["completed_events"], 0);
    assert!(state["pending_events"].as_i64().unwrap() > 0);
    let docs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents")
        .fetch_one(&pool)
        .await?;
    server.set("/new.json",vec![common::Reply::new(200,serde_json::to_vec(&json!({"items":[{"id":"new","title":"Unrelated synthetic evidence","body":"Neo4j is offline; authoritative ingestion still succeeds."}]}))?)]);
    collect(&repo, &registry(&server, "unrelated", "/new.json")).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM documents")
            .fetch_one(&pool)
            .await?,
        docs + 1
    );
    tokio::time::sleep(Duration::from_millis(1600)).await;
    drain(&pool, &client, out).await?;
    assert_eq!(projection::verify(&pool, &client, out).await?["ok"], true);
    // A copied/restored target cannot publish back into its original namespace.
    sqlx::query(
        "UPDATE projection_targets SET owner_key='synthetic-foreign-owner' WHERE namespace=$1",
    )
    .bind(out)
    .execute(&pool)
    .await?;
    assert!(projection::claim(&pool, out, 50, 30).await.is_err());
    assert_eq!(repo.integrity().await?["ok"], true);
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL + Neo4j; sequence allocation is not commit ordering"]
async fn outbox_receipts_handle_late_commits_and_transaction_rollback() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let _server = seed(&repo).await?;
    let client = graph()?;
    let ns = projection::create_target(&pool, "test-outbox-commit-order").await?;
    drain(&pool, &client, ns).await?;
    let snapshot: Value = sqlx::query_scalar(
        "SELECT payload FROM graph_outbox WHERE kind='revision' ORDER BY id LIMIT 1",
    )
    .fetch_one(&pool)
    .await?;
    let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM graph_outbox")
        .fetch_one(&pool)
        .await?;
    let mut rollback = pool.begin().await?;
    sqlx::query("SELECT oie_enqueue_graph('revision','rolled-back',$1)")
        .bind(&snapshot)
        .execute(&mut *rollback)
        .await?;
    rollback.rollback().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM graph_outbox")
            .fetch_one(&pool)
            .await?,
        before
    );
    let mut late = pool.begin().await?;
    sqlx::query("SELECT oie_enqueue_graph('revision','late-lower-id',$1)")
        .bind(&snapshot)
        .execute(&mut *late)
        .await?;
    let low: i64 =
        sqlx::query_scalar("SELECT id FROM graph_outbox WHERE object_key='late-lower-id'")
            .fetch_one(&mut *late)
            .await?;
    sqlx::query("SELECT oie_enqueue_graph('revision','early-higher-id',$1)")
        .bind(&snapshot)
        .execute(&pool)
        .await?;
    drain(&pool, &client, ns).await?;
    assert!(
        projection::health(&pool, ns).await?["checkpoint_id"]
            .as_i64()
            .unwrap()
            > low
    );
    late.commit().await?;
    assert_eq!(projection::health(&pool, ns).await?["pending_events"], 1);
    drain(&pool, &client, ns).await?;
    assert_eq!(projection::verify(&pool, &client, ns).await?["ok"], true);
    assert_eq!(resilience::integrity(&pool).await?["ok"], true);
    Ok(())
}
