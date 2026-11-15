mod replay_fixture;
use oie::evaluation::{dataset::*, replay::*};
use replay_fixture::*;
use uuid::Uuid;

#[test]
fn empty_dataset_seals_and_replays() {
    let m = seal(population(vec![]), policy()).unwrap();
    m.verify().unwrap();
    assert_eq!(m.selected().count(), 0);
    assert!(pending_items(&m, &[]).unwrap().is_empty());
}
#[test]
fn sealed_population_does_not_change_after_new_document() {
    let mut p = population(vec![document(1, "one", "first body", "a")]);
    let m = seal(p.clone(), policy()).unwrap();
    let hash = m.manifest_hash().to_owned();
    p.documents.push(document(2, "two", "second body", "b"));
    p.declared_document_count = 2;
    assert_eq!(m.manifest_hash(), hash);
    assert_eq!(m.items().len(), 1);
    assert_eq!(seal(p, policy()).unwrap().items().len(), 2);
}
#[test]
fn manifest_hash_is_deterministic_under_input_order() {
    let m = dataset();
    let mut p = population(vec![
        document(
            2,
            "two",
            "Juniper Institute purchased Cedar Foundation in 2024.",
            "b",
        ),
        document(1, "one", "Atlas acquired Beryl in 2024.", "a"),
    ]);
    let other = seal(p.clone(), policy()).unwrap();
    assert_eq!(m.manifest_hash(), other.manifest_hash());
    p.documents.reverse();
    assert_eq!(
        m.manifest_hash(),
        seal(p, policy()).unwrap().manifest_hash()
    );
}
#[test]
fn changed_population_has_new_revision() {
    let a = seal(population(vec![]), policy()).unwrap();
    assert_ne!(a.revision(), dataset().revision());
}
#[test]
fn same_body_different_title_is_confirmed_duplicate() {
    let m = seal(
        population(vec![
            document(1, "one", "same body", "a"),
            document(2, "other title", "same body", "a"),
        ]),
        policy(),
    )
    .unwrap();
    assert_eq!(m.selected().count(), 1);
    assert!(m.items().iter().all(|i| {
        i.findings.iter().any(|f| {
            f.kind == LeakageKind::SameNormalizedBody && f.certainty == Certainty::Confirmed
        })
    }));
}
#[test]
fn all_attributions_are_preserved() {
    let mut d = document(1, "one", "body", "a");
    let mut second = d.attributions[0].clone();
    second.evidence_id = Uuid::from_u128(999);
    second.source_id = "also-a".into();
    d.attributions.push(second);
    let mut s = policy();
    s.source_partitions
        .insert("also-a".into(), Partition::Development);
    let m = seal(population(vec![d]), s).unwrap();
    assert_eq!(m.items()[0].document.attributions.len(), 2);
}
#[test]
fn cross_partition_duplicates_and_family_collisions_are_excluded() {
    let m = seal(
        population(vec![
            document(1, "one", "same body", "a"),
            document(2, "two", "same body", "b"),
        ]),
        policy(),
    )
    .unwrap();
    assert_eq!(m.selected().count(), 0);
    let mut s = policy();
    s.source_families.get_mut("b").unwrap().family = "family-a".into();
    let m = seal(
        population(vec![
            document(1, "one", "different one", "a"),
            document(2, "two", "different two", "b"),
        ]),
        s,
    )
    .unwrap();
    assert_eq!(m.selected().count(), 0);
}
#[test]
fn population_cap_rejects_truncation() {
    let mut p = population(vec![]);
    p.declared_document_count = 1;
    assert!(seal(p, policy()).is_err());
    let mut s = policy();
    s.population_limit = 1;
    assert!(
        seal(
            population(vec![
                document(1, "one", "body one", "a"),
                document(2, "two", "body two", "b")
            ]),
            s
        )
        .is_err()
    );
}
#[test]
fn two_extractors_reproduce_same_inputs_and_outputs() {
    let m = dataset();
    for e in [Extractor::Baseline, Extractor::General] {
        let d = definition(&m, e);
        for item in m.selected() {
            let a = execute_item(&m, &d, item.document.document_id).unwrap();
            let b = execute_item(&m, &d, item.document.document_id).unwrap();
            assert_eq!(a.output_sha256, b.output_sha256);
            a.validate(&m, &d).unwrap();
        }
    }
}
#[test]
fn same_execution_different_output_is_conflict() {
    let m = dataset();
    let d = definition(&m, Extractor::Baseline);
    let id = Uuid::from_u128(1);
    let a = execute_item(&m, &d, id).unwrap();
    let b = ReplayResult::error(&m, &d, id, ReplayError::WorkerInterrupted).unwrap();
    assert!(check_commit(Some(&a), &b).is_err());
    assert_eq!(
        check_commit(Some(&a), &a).unwrap(),
        CommitDecision::Identical
    );
}
#[test]
fn restart_position_is_based_on_committed_results() {
    let m = dataset();
    let d = definition(&m, Extractor::Baseline);
    let first = Uuid::from_u128(1);
    let committed = execute_item(&m, &d, first).unwrap();
    let pending = pending_items(&m, &[committed]).unwrap();
    assert_eq!(pending.len(), 1);
    assert_ne!(pending[0], first);
}
#[test]
fn duplicate_result_publication_is_not_new_progress() {
    let m = dataset();
    let d = definition(&m, Extractor::Baseline);
    let first = Uuid::from_u128(1);
    let a = execute_item(&m, &d, first).unwrap();
    assert_eq!(check_commit(None, &a).unwrap(), CommitDecision::Insert);
    assert_eq!(
        check_commit(Some(&a), &a).unwrap(),
        CommitDecision::Identical
    );
}
#[test]
fn wrong_evidence_and_invalid_output_are_rejected() {
    let m = dataset();
    let d = definition(&m, Extractor::Baseline);
    let first = Uuid::from_u128(1);
    let mut a = execute_item(&m, &d, first).unwrap();
    a.evidence_id = Uuid::from_u128(9999);
    assert!(a.validate(&m, &d).is_err());
    let mut a = execute_item(&m, &d, first).unwrap();
    if let ReplayOutcome::Success { interpretation, .. } = &mut a.outcome {
        interpretation.mentions[0].span.start = usize::MAX;
    }
    assert!(a.validate(&m, &d).is_err());
}
#[test]
fn legacy_v1_and_m30a_files_remain_unchanged() {
    assert!(
        include_str!("../migrations/0007_evaluation.sql")
            .contains("CREATE TABLE evaluation_corpora")
    );
    assert!(include_str!("../src/evaluation.rs").contains("pub entity_mentions: Vec<Value>"));
    assert_eq!(oie::semantic::EXTRACTOR_VERSION, "1.0.1");
    assert_eq!(oie::semantic_general::VERSION, "0.1.0");
}
#[test]
fn no_activation_promotion_or_fact_verification() {
    let m = dataset();
    let d = definition(&m, Extractor::General);
    let outputs = m
        .selected()
        .map(|i| execute_item(&m, &d, i.document.document_id).unwrap())
        .collect::<Vec<_>>();
    let r = summarize(&m, &d, &outputs, &[]).unwrap();
    assert!(!r.automatic_source_activation);
    assert!(!r.automatic_identity_promotion);
    assert!(!r.automatic_fact_verification);
    assert_eq!(r.research_status, "INCONCLUSIVE");
    assert!(r.quality.is_none());
}
#[test]
fn unknown_near_duplicates_and_prior_history_are_not_silent_passes() {
    let m = dataset();
    assert!(m.near_duplicate_review_pending());
    let mut s = policy();
    s.prior_inventory_review = None;
    let m = seal(population(vec![document(1, "one", "body", "b")]), s).unwrap();
    assert_eq!(m.selected().count(), 0);
}
#[test]
fn all_known_holdout_attributions_must_obey_source_rules() {
    let mut d = document(1, "one", "body", "b");
    let mut a = d.attributions[0].clone();
    a.source_id = "unknown".into();
    a.evidence_id = Uuid::from_u128(900);
    d.attributions.push(a);
    assert_eq!(
        seal(population(vec![d]), policy())
            .unwrap()
            .selected()
            .count(),
        0
    );
}
#[test]
fn historical_evaluation_duplicates_are_excluded() {
    let doc = document(1, "one", "historical body", "b");
    let mut s = policy();
    s.prior_uses.push(PriorUse {
        reference: "prior-corpus".into(),
        partition: Partition::Development,
        document_id: Some(doc.document_id),
        body_sha256: Some(body_hash(&doc.body)),
        source_family: None,
    });
    assert_eq!(
        seal(population(vec![doc]), s).unwrap().selected().count(),
        0
    );
}
#[test]
fn suspected_near_duplicate_does_not_assert_source_dependency() {
    let mut s = policy();
    s.near_duplicate_candidates.push(NearDuplicateCandidate {
        left: Uuid::from_u128(1),
        right: Uuid::from_u128(2),
        basis_reference: "manual synthetic suspicion only".into(),
    });
    let m = seal(
        population(vec![
            document(1, "one", "body one", "a"),
            document(2, "two", "body two", "b"),
        ]),
        s,
    )
    .unwrap();
    assert_eq!(m.selected().count(), 0);
    assert!(m.items().iter().all(|i| {
        i.findings
            .iter()
            .any(|f| f.certainty == Certainty::Suspected)
    }));
}
#[test]
fn v1_adapter_does_not_invent_conditions_or_known_identity() {
    let m = dataset();
    let d = definition(&m, Extractor::Baseline);
    let id = Uuid::from_u128(1);
    let r = execute_item(&m, &d, id).unwrap();
    if let ReplayOutcome::Success { adaptation, .. } = r.outcome {
        assert!(matches!(adaptation, Adaptation::Deferred { .. }));
    } else {
        panic!("synthetic baseline must extract successfully");
    }
}

#[test]
fn manifest_tampering_and_serialization_are_detected() {
    let m = dataset();
    let v = serde_json::to_value(&m).unwrap();
    let roundtrip: DatasetManifestV2 = serde_json::from_value(v.clone()).unwrap();
    roundtrip.verify().unwrap();
    assert_eq!(m.manifest_hash(), roundtrip.manifest_hash());
    let mut tampered = v;
    tampered["payload"]["items"][0]["document"]["body"] = serde_json::json!("changed text");
    assert!(
        serde_json::from_value::<DatasetManifestV2>(tampered)
            .unwrap()
            .verify()
            .is_err()
    );
}
#[test]
fn execution_seed_and_configuration_are_part_of_logical_identity() {
    let m = dataset();
    let a = definition(&m, Extractor::Baseline);
    let b = ReplayDefinition::new(
        &m,
        Extractor::Baseline,
        config(),
        "different seed".into(),
        1,
    )
    .unwrap();
    assert_ne!(a.id(), b.id());
    let mut cfg = config();
    cfg.revision = "new-config-revision".into();
    let b =
        ReplayDefinition::new(&m, Extractor::Baseline, cfg, "nonrandom-fixture".into(), 1).unwrap();
    assert_ne!(a.id(), b.id());
    assert!(ReplayDefinition::new(&m, Extractor::Baseline, config(), "fixture".into(), 2).is_err());
}
#[test]
fn retryable_outcomes_and_uncommitted_items_do_not_count_as_progress() {
    let m = dataset();
    let d = definition(&m, Extractor::Baseline);
    let result =
        ReplayResult::error(&m, &d, Uuid::from_u128(1), ReplayError::WorkerInterrupted).unwrap();
    assert_eq!(pending_items(&m, &[result]).unwrap().len(), 2);
    let one = execute_item(&m, &d, Uuid::from_u128(1)).unwrap();
    assert!(pending_items(&m, &[one.clone(), one]).is_err());
}
#[test]
fn historical_local_fixture_inventory_is_explicit_and_complete_for_listed_files() {
    let entries = oie::evaluation::replay_store::historical_fixture_uses().unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|p| p.reference.split(':').next().unwrap())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    assert!(
        entries
            .iter()
            .all(|p| p.body_sha256.as_ref().is_some_and(|s| s.len() == 64))
    );
}
#[test]
fn quality_is_micro_aggregated_only_from_supplied_synthetic_gold() {
    use oie::{evaluation::protocol_v2::*, semantic::Span};
    use std::collections::BTreeMap;
    let m = seal(
        population(vec![
            document(1, "one", "Beryl.", "a"),
            document(2, "two", "Beryl and Newco.", "a"),
        ]),
        policy(),
    )
    .unwrap();
    let d = definition(&m, Extractor::Baseline);
    let outputs = m
        .selected()
        .map(|i| execute_item(&m, &d, i.document.document_id).unwrap())
        .collect::<Vec<_>>();
    let mut labels = BTreeMap::new();
    for (n, body) in [(1, "Beryl."), (2, "Beryl and Newco.")] {
        let document_id = Uuid::from_u128(n);
        let evidence_id = Uuid::from_u128(n + 100);
        let anchor = |start, end| EvidenceAnchor {
            document_id,
            evidence_id,
            span: Span::new("body", body, start, end).unwrap(),
        };
        let mut mentions = vec![MentionLabel {
            id: "b".into(),
            anchor: anchor(0, 5),
            category: Some("company".into()),
            identity: Identity::Undetermined,
        }];
        if n == 2 {
            mentions.push(MentionLabel {
                id: "n".into(),
                anchor: anchor(10, 15),
                category: Some("organization".into()),
                identity: Identity::Undetermined,
            });
        }
        labels.insert(
            document_id,
            Gold {
                schema_version: 2,
                document_id,
                evidence_id,
                provenance: AnnotationProvenance {
                    actor_id: "synthetic-assistant".into(),
                    kind: AnnotatorKind::Assistant,
                    method: "manual regression fixture".into(),
                    version: "1".into(),
                    independent_of_implementation: false,
                    attestation_reference: None,
                },
                coverage: Coverage {
                    mentions: vec![anchor(0, body.len()).span],
                    claims: vec![anchor(0, body.len()).span],
                },
                mentions,
                claims: vec![],
            },
        );
    }
    let r = summarize_with_gold(&m, &d, &outputs, &[], &labels).unwrap();
    let q = r.quality.unwrap();
    let p = &q.metrics["mentions"];
    assert_eq!((p.tp, p.fp, p.fn_count), (2, 0, 1));
    assert_eq!(p.recall.value, Some(2.0 / 3.0));
    assert_eq!(p.f1.value, Some(0.8));
    assert_eq!(q.scored_documents, 2);
    assert_eq!(r.research_status, "INCONCLUSIVE");
}

#[test]
fn corrupted_committed_payload_cannot_advance_pure_recovery() {
    let m = dataset();
    let d = definition(&m, Extractor::Baseline);
    let mut result = execute_item(&m, &d, Uuid::from_u128(1)).unwrap();
    result.output_sha256 = "0".repeat(64);
    assert!(pending_items(&m, &[result]).is_err());
}
#[test]
fn retryable_publication_is_explicitly_not_a_terminal_insert() {
    let m = dataset();
    let d = definition(&m, Extractor::Baseline);
    let result =
        ReplayResult::error(&m, &d, Uuid::from_u128(1), ReplayError::WorkerInterrupted).unwrap();
    assert_ne!(check_commit(None, &result).unwrap(), CommitDecision::Insert);
}

#[test]
fn historical_source_family_cross_partition_is_excluded_without_body_match() {
    let mut p = policy();
    p.prior_uses.push(PriorUse {
        reference: "prior-development-family".into(),
        partition: Partition::Development,
        document_id: None,
        body_sha256: None,
        source_family: Some("family-b".into()),
    });
    let m = seal(
        population(vec![document(
            1,
            "new title",
            "never previously evaluated body",
            "b",
        )]),
        p,
    )
    .unwrap();
    assert_eq!(m.selected().count(), 0);
    assert!(
        m.items()[0]
            .findings
            .iter()
            .any(|f| f.kind == LeakageKind::SourceFamilyOverlap)
    );
}

#[test]
fn prepared_context_preserves_reference_output_bytes_and_rejects_tampering() {
    let m = dataset();
    for extractor in [Extractor::Baseline, Extractor::General] {
        let d = definition(&m, extractor);
        let prepared = PreparedReplay::new(&m, &d).unwrap();
        for item in m.selected() {
            let reference = execute_item(&m, &d, item.document.document_id).unwrap();
            let optimized = prepared.execute(item.document.document_id).unwrap();
            assert_eq!(
                serde_json::to_vec(&reference).unwrap(),
                serde_json::to_vec(&optimized).unwrap()
            );
            prepared.validate_result(&optimized).unwrap();
            let mut bad = optimized;
            bad.output_sha256 = "0".repeat(64);
            assert!(prepared.validate_result(&bad).is_err());
        }
        assert!(prepared.execute(Uuid::from_u128(99999)).is_err());
    }
}
#[test]
fn prepared_context_revalidates_each_new_execution_definition_and_manifest() {
    let m = dataset();
    let d = definition(&m, Extractor::Baseline);
    assert!(PreparedReplay::new(&m, &d).is_ok());
    let mut v = serde_json::to_value(&m).unwrap();
    v["payload"]["items"][0]["document"]["body"] = serde_json::json!("tampered");
    let invalid: DatasetManifestV2 = serde_json::from_value(v).unwrap();
    assert!(PreparedReplay::new(&invalid, &d).is_err());
    let mut v = serde_json::to_value(&d).unwrap();
    v["identity"]["binary_sha256"] = serde_json::json!("0".repeat(64));
    let invalid: ReplayDefinition = serde_json::from_value(v).unwrap();
    assert!(PreparedReplay::new(&m, &invalid).is_err());
}
