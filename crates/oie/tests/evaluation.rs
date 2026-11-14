#[allow(dead_code)]
mod common;
#[allow(dead_code)]
mod discovery_fixture;
#[allow(dead_code)]
mod graph_fixture;
use anyhow::Result;
use oie::{
    evaluation::{self, Adjudication, Labels, Reviewer, SamplingSpec},
    semantic::{Config, Span},
    semantic_general,
    storage::Repository,
};
use serde_json::json;
#[tokio::test]
#[ignore = "dedicated TEST_DATABASE_URL; synthetic annotation workflow, not actual human validation"]
async fn frozen_sampling_prediction_annotations_adjudication_and_leakage_guards() -> Result<()> {
    let (repo, pool) = common::database().await?;
    let server = common::FixtureServer::start().await;
    server.set(
        "/evaluation.xml",
        vec![common::Reply::new(
            200,
            discovery_fixture::rss(
                "CC0 annotation fixture",
                "Juniper Institute purchased Cedar Foundation in 2024.",
            ),
        )],
    );
    let mut registry = graph_fixture::registry(&server, "evaluation-fixture", "/evaluation.xml");
    registry.sources[0].collector = oie::config::CollectorConfig::Rss;
    registry.sources[0].policy.reviewed_at = Some(chrono::Utc::now());
    graph_fixture::collect(&repo, &registry).await?;
    let cfg = Config {
        revision: "recognition-only-evaluation-v1".into(),
        entities: vec![],
        allow_public_persons: false,
        person_review_basis: String::new(),
    };
    let spec = SamplingSpec {
        label: "synthetic workflow exercise, no humans".into(),
        origin: "synthetic_workflow_test".into(),
        source_ids: vec!["evaluation-fixture".into()],
        heldout_sources: vec!["evaluation-fixture".into()],
        previously_evaluated_sources: vec![],
        excluded_body_sha256: vec![],
        license_review: "Authored CC0 local fixture, not independent human gold".into(),
        reviewed_at: chrono::Utc::now(),
        seed: "fixed-document-selector-v1".into(),
        limit: 10,
        model_sha256: semantic_general::kernel_fingerprint(),
        config_sha256: cfg.fingerprint()?,
    };
    let corpus = evaluation::sample(&pool, &spec).await?;
    assert_eq!(corpus, evaluation::sample(&pool, &spec).await?);
    assert_eq!(
        evaluation::predict(&pool, &corpus, &cfg, semantic_general::Mode::Full, false).await?["succeeded"],
        1
    );
    assert_eq!(
        evaluation::predict(
            &pool,
            &corpus,
            &cfg,
            semantic_general::Mode::NoNewNames,
            true
        )
        .await?["succeeded"],
        1
    );
    let mut drift = cfg.clone();
    drift.revision = "changed".into();
    assert!(
        evaluation::predict(&pool, &corpus, &drift, semantic_general::Mode::Full, false)
            .await
            .is_err()
    );
    let(sample,body):(String,String)=sqlx::query_as("SELECT s.id,d.body FROM evaluation_samples s JOIN documents d ON d.id=s.document_id WHERE s.corpus_id=$1").bind(&corpus).fetch_one(&pool).await?;
    let labels = Labels {
        anchors: vec![Span::new("body", &body, 0, body.len())?],
        entity_mentions: vec![json!({"anchor":0,"category":"organization","identity":null})],
        claims: vec![],
        notes: "Authored synthetic annotation, no claim of human verification".into(),
    };
    evaluation::register_reviewer(
        &pool,
        &Reviewer {
            id: "fixture-assistant".into(),
            kind: "assistant".into(),
            independent_of_implementation: false,
            attestation_reference: "Synthetic workflow fixture only".into(),
        },
    )
    .await?;
    let annotation =
        evaluation::annotate(&pool, &sample, "fixture-assistant", &labels, None).await?;
    assert_eq!(
        annotation,
        evaluation::annotate(&pool, &sample, "fixture-assistant", &labels, None).await?
    );
    let mut forged = labels.clone();
    forged.anchors[0].start += 1;
    assert!(
        evaluation::annotate(
            &pool,
            &sample,
            "fixture-assistant",
            &forged,
            Some(&annotation)
        )
        .await
        .is_err()
    );
    for id in ["fixture-human-a", "fixture-human-b", "fixture-adjudicator"] {
        evaluation::register_reviewer(
            &pool,
            &Reviewer {
                id: id.into(),
                kind: "human_claimed".into(),
                independent_of_implementation: true,
                attestation_reference:
                    "SIMULATED protocol participant; no real human annotation exists".into(),
            },
        )
        .await?;
    }
    let left = evaluation::annotate(&pool, &sample, "fixture-human-a", &labels, None).await?;
    let mut alternate = labels.clone();
    alternate.notes = "SIMULATED disagreement for workflow exercise".into();
    let right = evaluation::annotate(&pool, &sample, "fixture-human-b", &alternate, None).await?;
    let decision = Adjudication {
        sample_id: sample.clone(),
        left_annotation: left,
        right_annotation: right,
        adjudicator: "fixture-assistant".into(),
        selected_labels: labels,
        basis: "SIMULATED workflow test, not real adjudication".into(),
        external_human_attestation: "SIMULATED fixture only; excluded from public quality claims"
            .into(),
        supersedes: None,
    };
    assert!(evaluation::adjudicate(&pool, &decision).await.is_err());
    let decision = Adjudication {
        adjudicator: "fixture-adjudicator".into(),
        ..decision
    };
    evaluation::adjudicate(&pool, &decision).await?;
    let exported = evaluation::export(&pool, &corpus, false).await?;
    assert!(exported["samples"][0]["body"].is_null());
    assert_eq!(exported["summary"]["gate_a"], "INCONCLUSIVE");
    assert_eq!(exported["human_verified_labels_claimed"], false);
    assert_eq!(exported["samples"][0]["predictions"], json!([]));
    assert_eq!(exported["samples"][0]["annotations"], json!([]));
    assert!(
        evaluation::export_package(&pool, &corpus, false, true).await?["samples"][0]["annotations"]
            .as_array()
            .unwrap()
            .len()
            >= 3
    );
    let body_hash: String =
        sqlx::query_scalar("SELECT body_sha256 FROM evaluation_samples WHERE id=$1")
            .bind(&sample)
            .fetch_one(&pool)
            .await?;
    let excluded = SamplingSpec {
        label: "explicit exclusion".into(),
        excluded_body_sha256: vec![body_hash],
        ..spec
    };
    let excluded = evaluation::sample(&pool, &excluded).await?;
    assert_eq!(
        evaluation::summary(&pool, &excluded).await?["counts"]["samples"],
        0
    );
    assert_eq!(repo.integrity().await?["ok"], true);
    Ok(())
}
