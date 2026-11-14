//! Independent synthetic counterexamples; these are engineering fixtures, never human gold.
use oie::{
    evaluation::{protocol_v2::*, scoring::*},
    knowledge::Identifier,
    semantic::{Literal, Scope, Span},
};
use serde_json::{Value, json};
use uuid::Uuid;

fn source() -> EvidenceText {
    EvidenceText {
        document_id: Uuid::from_u128(1),
        evidence_id: Uuid::from_u128(2),
        title: String::new(),
        body: "가람 reports Atlas measured 2 km in 2024 if dry; 3 m in 2025 if wet. Beryl".into(),
    }
}
fn anchor(text: &str) -> EvidenceAnchor {
    let s = source();
    let start = s.body.find(text).unwrap();
    EvidenceAnchor {
        document_id: s.document_id,
        evidence_id: s.evidence_id,
        span: Span::new("body", &s.body, start, start + text.len()).unwrap(),
    }
}
fn known(value: &str) -> Identity {
    Identity::Known {
        identifier: Identifier {
            namespace: "fixture".into(),
            value: value.into(),
        },
        kb_snapshot: "kb-v1".into(),
    }
}
fn mention(id: &str, text: &str, identity: Identity) -> MentionLabel {
    MentionLabel {
        id: id.into(),
        anchor: anchor(text),
        category: Some("organization".into()),
        identity,
    }
}
fn gold() -> Gold {
    let s = source();
    Gold {
        schema_version: SCHEMA_VERSION,
        document_id: s.document_id,
        evidence_id: s.evidence_id,
        provenance: AnnotationProvenance {
            actor_id: "fixture-author".into(),
            kind: AnnotatorKind::Assistant,
            method: "manual synthetic fixture".into(),
            version: "1".into(),
            independent_of_implementation: false,
            attestation_reference: None,
        },
        coverage: Coverage {
            mentions: vec![anchor(&s.body).span],
            claims: vec![anchor(&s.body).span],
        },
        mentions: vec![mention("a", "Atlas", known("atlas"))],
        claims: vec![],
    }
}
fn prediction(g: &Gold) -> Prediction {
    Prediction {
        schema_version: SCHEMA_VERSION,
        document_id: g.document_id,
        evidence_id: g.evidence_id,
        method: "test-output".into(),
        version: "1".into(),
        mentions: g.mentions.clone(),
        claims: vec![],
    }
}
fn content() -> ClaimContent {
    ClaimContent {
        subject: "a".into(),
        predicate: "measurement".into(),
        object: ClaimObject::Literal(Literal {
            value: "2".into(),
            unit: "km".into(),
            canonical_value: None,
            canonical_unit: None,
            context: "".into(),
        }),
        polarity: true,
        modality: vec![Modality::Asserted],
        attribution: Some("speaker".into()),
        scope: Scope {
            event_time: None,
            valid_from: Some("2024-01-01T00:00:00Z".parse().unwrap()),
            valid_to: None,
            time_span: Some(anchor("2024").span),
            prospective: false,
        },
        conditions: vec![anchor("if dry").span],
    }
}
fn with_claim() -> (Gold, Prediction) {
    let mut g = gold();
    g.mentions
        .push(mention("speaker", "가람", Identity::Undetermined));
    g.claims.push(ClaimLabel {
        id: "c".into(),
        anchor: anchor(&source().body),
        completeness: Completeness::Complete,
        content: ClaimAnnotation::complete(content()),
    });
    let mut p = prediction(&g);
    p.claims.push(PredictedClaim {
        id: "pc".into(),
        anchor: anchor(&source().body),
        content: content(),
    });
    (g, p)
}
fn counts(m: &Prf) -> [u64; 3] {
    [m.tp, m.fp, m.fn_count]
}
fn oracle(name: &str, g: &Gold, p: &Prediction) -> Score {
    let result = score(&source(), g, p).unwrap();
    let f: Value =
        serde_json::from_str(include_str!("fixtures/evaluation_v2/accounting.json")).unwrap();
    let e = &f["cases"][name];
    for (key, m) in [
        ("mentions", &result.mentions),
        ("typed_mentions", &result.typed_mentions),
        ("identity_links", &result.identity_links),
        ("nil", &result.nil),
    ] {
        assert_eq!(json!(counts(m)), e[key], "{name}: {key}");
    }
    assert_eq!(
        json!([result.abstention.numerator, result.abstention.denominator]),
        e["abstention"]
    );
    assert_eq!(
        json!([result.wrong_links.numerator, result.wrong_links.denominator]),
        e["wrong_links"]
    );
    result
}
#[test]
fn rejects_mid_utf8_byte_offset() {
    let mut g = gold();
    g.mentions[0].anchor = anchor("가람");
    g.mentions[0].anchor.span.start = 1;
    assert!(g.validate(&source()).is_err());
}
#[test]
fn rejects_out_of_bounds_span() {
    let mut g = gold();
    g.mentions[0].anchor.span.end = usize::MAX;
    assert!(g.validate(&source()).is_err());
}
#[test]
fn rejects_mismatched_quote() {
    let mut g = gold();
    g.mentions[0].anchor.span.text = "forged".into();
    assert!(g.validate(&source()).is_err());
}
#[test]
fn rejects_foreign_evidence_and_document() {
    for document in [false, true] {
        let mut g = gold();
        if document {
            g.mentions[0].anchor.document_id = Uuid::from_u128(99)
        } else {
            g.mentions[0].anchor.evidence_id = Uuid::from_u128(99)
        };
        assert!(g.validate(&source()).is_err());
    }
}
#[test]
fn known_and_nil_are_distinct() {
    let g = gold();
    let mut p = prediction(&g);
    p.mentions[0].identity = Identity::Nil {
        kb_snapshot: "kb-v1".into(),
    };
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.identity_links), [0, 0, 1]);
    assert_eq!(counts(&s.nil), [0, 1, 0]);
}
#[test]
fn nil_and_undetermined_are_distinct() {
    let mut g = gold();
    g.mentions.push(mention(
        "b",
        "Beryl",
        Identity::Nil {
            kb_snapshot: "kb-v1".into(),
        },
    ));
    let mut p = prediction(&g);
    p.mentions[0].identity = Identity::Undetermined;
    oracle("nil_abstention", &g, &p);
    let mut g = gold();
    g.mentions[0].identity = Identity::Undetermined;
    oracle("unknown_identity", &g, &prediction(&g));
}
#[test]
fn wrong_known_link_is_fp_and_fn() {
    let g = gold();
    let mut p = prediction(&g);
    p.mentions[0].identity = known("wrong");
    let s = oracle("wrong_known", &g, &p);
    assert_eq!(s.identity_links.precision.value, Some(0.0));
    assert_eq!(s.identity_links.recall.value, Some(0.0));
}
#[test]
fn duplicate_predictions_add_fp() {
    let g = gold();
    let mut p = prediction(&g);
    let mut duplicate = p.mentions[0].clone();
    duplicate.id = "dup".into();
    p.mentions.push(duplicate);
    let s = oracle("duplicate_known", &g, &p);
    assert_eq!(s.mentions.precision.value, Some(0.5));
    assert_eq!(s.mentions.recall.value, Some(1.0));
    assert_eq!(s.mentions.f1.value, Some(2.0 / 3.0));
}
#[test]
fn empty_output_precision_is_null() {
    let g = gold();
    let mut p = prediction(&g);
    p.mentions.clear();
    let s = oracle("empty", &g, &p);
    assert_eq!(s.mentions.precision.value, None);
    assert_eq!(s.mentions.recall.value, Some(0.0));
    assert_eq!(
        serde_json::to_value(s).unwrap()["mentions"]["precision"]["value"],
        Value::Null
    );
}
fn mismatch(change: impl FnOnce(&mut ClaimContent)) {
    let (g, mut p) = with_claim();
    change(&mut p.claims[0].content);
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.full_claim), [0, 1, 1]);
}
#[test]
fn polarity_mismatch_is_not_exact() {
    mismatch(|c| c.polarity = false);
}
#[test]
fn attribution_mismatch_is_not_exact() {
    mismatch(|c| c.attribution = None);
}
#[test]
fn temporal_and_unit_mismatches_are_not_exact() {
    mismatch(|c| {
        c.scope.valid_from = Some("2025-01-01T00:00:00Z".parse().unwrap());
        c.scope.time_span = Some(anchor("2025").span)
    });
    mismatch(|c| {
        if let ClaimObject::Literal(l) = &mut c.object {
            l.unit = "m".into()
        }
    });
}
#[test]
fn modality_and_conditions_are_part_of_exact_match() {
    mismatch(|c| c.modality = vec![Modality::Possibility]);
    mismatch(|c| c.conditions = vec![anchor("if wet").span]);
}
#[test]
fn partial_annotation_separates_unannotated_predictions() {
    let (mut g, p) = with_claim();
    g.claims[0].completeness = Completeness::Partial;
    g.claims[0].content.polarity = Annotation::Unannotated;
    g.coverage.mentions.clear();
    let mut p = p;
    p.mentions.push(mention("other", "Beryl", known("beryl")));
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.full_claim), [0, 0, 0]);
    assert_eq!(s.accounting.claims.unannotated_gold, 1);
    assert_eq!(s.accounting.claims.unannotated_predictions, 1);
    assert_eq!(s.accounting.mentions.unannotated_predictions, 1);
    assert_eq!(s.mentions.fp, 0);
}
#[test]
fn repeated_scoring_is_identical() {
    let (g, p) = with_claim();
    assert_eq!(
        serde_json::to_vec(&score(&source(), &g, &p).unwrap()).unwrap(),
        serde_json::to_vec(&score(&source(), &g, &p).unwrap()).unwrap()
    );
}
#[test]
fn input_order_and_local_ids_do_not_change_scores() {
    let (g, p) = with_claim();
    let expected = score(&source(), &g, &p).unwrap();
    let mut g = g;
    let mut p = p;
    g.mentions.reverse();
    p.mentions.reverse();
    p.mentions
        .iter_mut()
        .for_each(|m| m.id = format!("new-{}", m.id));
    p.claims[0].content.subject = "new-a".into();
    p.claims[0].content.attribution = Some("new-speaker".into());
    assert_eq!(
        serde_json::to_value(expected).unwrap(),
        serde_json::to_value(score(&source(), &g, &p).unwrap()).unwrap()
    );
}
#[test]
fn assistant_labels_cannot_pass_research_gate() {
    let g = gold();
    let s = score(&source(), &g, &prediction(&g)).unwrap();
    assert_eq!(s.status.research_status, ResearchStatus::Inconclusive);
    assert_eq!(s.status.human_evidence_status, HumanEvidenceStatus::Absent);
    assert!(!s.status.automatic_identity_promotion_enabled);
    assert!(!s.status.automatic_fact_verification_enabled);
}
#[test]
fn claimed_human_is_still_unverified() {
    let mut g = gold();
    g.provenance.kind = AnnotatorKind::HumanClaimed;
    g.provenance.independent_of_implementation = true;
    g.provenance.attestation_reference = Some("unverified operator declaration".into());
    let s = score(&source(), &g, &prediction(&g)).unwrap();
    assert_eq!(s.status.research_status, ResearchStatus::Inconclusive);
    assert_eq!(
        s.status.human_evidence_status,
        HumanEvidenceStatus::UnverifiedDeclaration
    );
}
#[test]
fn rejects_bad_internal_references_and_incomplete_complete_claims() {
    let (mut g, _) = with_claim();
    g.claims[0].content.subject = Annotation::Value("missing".into());
    assert!(g.validate(&source()).is_err());
    let (mut g, _) = with_claim();
    g.claims[0].content.object = Annotation::Unannotated;
    assert!(g.validate(&source()).is_err());
}
#[test]
fn rejects_semantically_conflicting_identity_and_duplicate_gold() {
    let mut g = gold();
    g.mentions[0].identity = Identity::NotEntity;
    assert!(g.validate(&source()).is_err());
    let mut g = gold();
    g.mentions[0].identity = Identity::Nil {
        kb_snapshot: String::new(),
    };
    assert!(g.validate(&source()).is_err());
    let mut g = gold();
    let mut m = g.mentions[0].clone();
    m.id = "alternative".into();
    g.mentions.push(m);
    assert!(g.validate(&source()).is_err());
}
#[test]
fn exact_claim_matches_and_duplicates_count_once() {
    let (g, mut p) = with_claim();
    assert_eq!(
        counts(&score(&source(), &g, &p).unwrap().full_claim),
        [1, 0, 0]
    );
    let mut c = p.claims[0].clone();
    c.id = "dup".into();
    p.claims.push(c);
    assert_eq!(
        counts(&score(&source(), &g, &p).unwrap().full_claim),
        [1, 1, 0]
    );
}
#[test]
fn invalid_prediction_anchor_is_counted_and_cannot_match() {
    let g = gold();
    let mut p = prediction(&g);
    p.mentions[0].anchor.span.text = "wrong".into();
    assert!(p.validate(&source()).is_err());
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(s.evidence_anchor_validity.value, Some(0.0));
    assert_eq!(counts(&s.mentions), [0, 1, 1]);
}
#[test]
fn snapshot_is_part_of_identity_and_nil_comparison() {
    let g = gold();
    let mut p = prediction(&g);
    p.mentions[0].identity = Identity::Known {
        identifier: Identifier {
            namespace: "fixture".into(),
            value: "atlas".into(),
        },
        kb_snapshot: "kb-v2".into(),
    };
    assert_eq!(
        counts(&score(&source(), &g, &p).unwrap().identity_links),
        [0, 1, 1]
    );
    let mut g = gold();
    g.mentions[0].identity = Identity::Nil {
        kb_snapshot: "kb-v1".into(),
    };
    let mut p = prediction(&g);
    p.mentions[0].identity = Identity::Nil {
        kb_snapshot: "kb-v2".into(),
    };
    assert_eq!(counts(&score(&source(), &g, &p).unwrap().nil), [0, 1, 1]);
}
#[test]
fn not_entity_is_an_explicit_negative() {
    let mut g = gold();
    let p = prediction(&g);
    g.mentions[0].category = None;
    g.mentions[0].identity = Identity::NotEntity;
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.mentions), [0, 1, 0]);
    assert_eq!(counts(&s.identity_links), [0, 1, 0]);
}
#[test]
fn rejects_legacy_and_unknown_identity_fields() {
    let legacy = json!({"anchors":[],"entity_mentions":[],"claims":[],"notes":"legacy"});
    assert!(serde_json::from_value::<Gold>(legacy).is_err());
    let identity =
        json!({"state":"nil","kb_snapshot":"v1","identifier":{"namespace":"fixture","value":"x"}});
    assert!(serde_json::from_value::<Identity>(identity).is_err());
}

#[test]
fn missing_nullable_claim_fields_are_not_complete_annotations() {
    let (g, p) = with_claim();
    let mut value = serde_json::to_value(&p).unwrap();
    value["claims"][0]["content"]
        .as_object_mut()
        .unwrap()
        .remove("attribution");
    assert!(serde_json::from_value::<Prediction>(value).is_err());
    let mut value = serde_json::to_value(&g).unwrap();
    value["claims"][0]["content"]["scope"]["value"]
        .as_object_mut()
        .unwrap()
        .remove("event_time");
    assert!(serde_json::from_value::<Gold>(value).is_err());
}
#[test]
fn nested_scope_and_literal_contracts_reject_unknown_fields() {
    let (g, p) = with_claim();
    let mut value = serde_json::to_value(&g).unwrap();
    value["claims"][0]["content"]["scope"]["value"]["typo_time"] = json!("2024");
    assert!(serde_json::from_value::<Gold>(value).is_err());
    let mut value = serde_json::to_value(&p).unwrap();
    value["claims"][0]["content"]["object"]["value"]["typo_unit"] = json!("kg");
    assert!(serde_json::from_value::<Prediction>(value).is_err());
}
#[test]
fn valid_v2_json_roundtrips_without_changing_scores() {
    let (g, p) = with_claim();
    let g2: Gold = serde_json::from_value(serde_json::to_value(&g).unwrap()).unwrap();
    let p2: Prediction = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
    assert_eq!(
        score(&source(), &g, &p).unwrap(),
        score(&source(), &g2, &p2).unwrap()
    );
}

#[test]
fn annotation_slots_require_explicit_values_and_reject_conflicting_payloads() {
    for value in [
        json!({"state":"value"}),
        json!({"state":"undetermined","value":"speaker"}),
        json!({"state":"unannotated","unexpected":true}),
    ] {
        assert!(serde_json::from_value::<Annotation<Option<String>>>(value).is_err());
    }
    assert!(matches!(
        serde_json::from_value::<Annotation<Option<String>>>(json!({"state":"value","value":null}))
            .unwrap(),
        Annotation::Value(None)
    ));
}
#[test]
fn undetermined_claims_and_identity_predictions_have_separate_counts() {
    let (mut g, p) = with_claim();
    g.claims[0].completeness = Completeness::Undetermined;
    g.claims[0].content = ClaimAnnotation {
        subject: Annotation::Undetermined,
        predicate: Annotation::Undetermined,
        object: Annotation::Undetermined,
        polarity: Annotation::Undetermined,
        modality: Annotation::Undetermined,
        attribution: Annotation::Undetermined,
        scope: Annotation::Undetermined,
        conditions: Annotation::Undetermined,
    };
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.full_claim), [0, 0, 0]);
    assert_eq!(s.accounting.claims.undetermined_gold, 1);
    assert_eq!(s.accounting.claims.undetermined_predictions, 1);
    assert_eq!(s.accounting.identity.undetermined_gold, 1);
    assert_eq!(s.accounting.identity.undetermined_predictions, 1);
}
#[test]
fn exact_one_to_one_matching_is_order_independent_with_ties() {
    let (mut g, mut p) = with_claim();
    let mut other = g.claims[0].clone();
    other.id = "other".into();
    other.content.predicate = Annotation::Value("other-reported-relation".into());
    g.claims.push(other);
    let mut other = p.claims[0].clone();
    other.id = "other-p".into();
    other.content.predicate = "other-reported-relation".into();
    p.claims.push(other);
    let mut dup = p.claims[0].clone();
    dup.id = "duplicate".into();
    p.claims.push(dup);
    p.claims[0].content.conditions.push(anchor("if wet").span);
    g.claims[0].content.conditions =
        Annotation::Value(vec![anchor("if wet").span, anchor("if dry").span]);
    // The duplicate has the old condition set, so only one of the tied outputs is exact.
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.full_claim), [2, 1, 0]);
    g.claims.reverse();
    p.claims.reverse();
    p.claims[2].content.conditions.reverse();
    assert_eq!(s, score(&source(), &g, &p).unwrap());
}
#[test]
fn duplicate_equivalent_gold_claims_require_adjudication() {
    let (mut g, _) = with_claim();
    let mut duplicate = g.claims[0].clone();
    duplicate.id = "different-id".into();
    g.claims.push(duplicate);
    assert!(g.validate(&source()).is_err());
}
#[test]
fn typed_mention_and_claim_object_mismatches_are_visible() {
    let g = gold();
    let mut p = prediction(&g);
    p.mentions[0].category = Some("location".into());
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.mentions), [1, 0, 0]);
    assert_eq!(counts(&s.typed_mentions), [0, 1, 1]);
    let (mut g, mut p) = with_claim();
    g.mentions
        .push(mention("b", "Beryl", Identity::Undetermined));
    p.mentions = g.mentions.clone();
    p.claims[0].content.object = ClaimObject::Mention("b".into());
    assert_eq!(
        counts(&score(&source(), &g, &p).unwrap().full_claim),
        [0, 1, 1]
    );
}
#[test]
fn invalid_ranges_and_nested_prediction_quotes_cannot_be_true_positives() {
    let g = gold();
    let mut p = prediction(&g);
    p.mentions[0].anchor.span.end = usize::MAX;
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.mentions), [0, 1, 1]);
    let (g, mut p) = with_claim();
    p.claims[0].content.conditions[0].text = "forged".into();
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.full_claim), [0, 1, 1]);
    assert_eq!(
        (
            s.evidence_anchor_validity.numerator,
            s.evidence_anchor_validity.denominator
        ),
        (4, 5)
    );
}
#[test]
fn malformed_prediction_references_and_foreign_evidence_are_errors() {
    let (g, mut p) = with_claim();
    p.claims[0].content.subject = "missing".into();
    assert!(score(&source(), &g, &p).is_err());
    let g = gold();
    let mut p = prediction(&g);
    p.mentions[0].anchor.evidence_id = Uuid::from_u128(999);
    assert!(score(&source(), &g, &p).is_err());
}
#[test]
fn unannotated_document_has_undefined_quality_and_reports_excluded_output() {
    let mut g = gold();
    let p = prediction(&g);
    g.mentions.clear();
    g.coverage = Coverage::default();
    let s = score(&source(), &g, &p).unwrap();
    assert_eq!(counts(&s.mentions), [0, 0, 0]);
    assert_eq!(s.mentions.precision.value, None);
    assert_eq!(s.accounting.mentions.unannotated_predictions, 1);
}
