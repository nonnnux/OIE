use oie::{
    evaluation::{
        dataset::{self},
        human_policy::*,
        human_protocol::*,
        human_workflow::*,
        protocol_v2::*,
    },
    normalize::sha256,
    semantic::Span,
};
use std::collections::BTreeSet;
use uuid::Uuid;
#[allow(dead_code)]
mod replay_fixture;
fn participant(id: &str) -> ParticipantIdentity {
    ParticipantIdentity::Synthetic { subject: id.into() }
}
fn actor(name: &str, role: HumanRole) -> AuthenticatedActor {
    AuthenticatedActor::from_trusted_auth("study", name, participant(name), BTreeSet::from([role]))
        .unwrap()
}
fn fixture() -> (
    HumanStudyDefinitionV1,
    dataset::DatasetManifestV2,
    Vec<AssignmentDefinitionV1>,
) {
    let m = dataset::seal(
        replay_fixture::population(vec![replay_fixture::document(
            1,
            "title",
            "가람 Atlas Beryl.",
            "a",
        )]),
        replay_fixture::policy(),
    )
    .unwrap();
    let s = HumanStudyDefinitionV1 {
        schema_version: 1,
        study_id: "study".into(),
        manifest_sha256: m.manifest_hash().into(),
        origin: StudyOrigin::Synthetic,
        task: TaskKind::Joint,
        instructions: FrozenReference {
            id: "instructions-v1".into(),
            sha256: sha256(b"frozen instructions"),
        },
        kb_snapshot: FrozenReference {
            id: "kb-v1".into(),
            sha256: sha256(b"frozen kb"),
        },
        target_plan: FrozenReference {
            id: "plan-v1".into(),
            sha256: sha256(b"planned whole document"),
        },
        context: ContextDefinition::new("ctx-v1", vec![]).unwrap(),
    };
    let assignments = ["alice", "bob"]
        .into_iter()
        .map(|name| AssignmentDefinitionV1 {
            schema_version: 1,
            assignment_id: name.into(),
            study_id: "study".into(),
            round_id: "round-1".into(),
            case_id: "case-1".into(),
            task_id: "joint-1".into(),
            principal_id: name.into(),
            participant: participant(name),
            document_id: Uuid::from_u128(1),
            evidence_id: Uuid::from_u128(101),
            targets: vec![Span::new("body", "가람 Atlas Beryl.", 0, 19).unwrap()],
        })
        .collect();
    (s, m, assignments)
}
fn envelope(p: &BlindAnnotationPacketV1, name: &str) -> HumanAnnotationEnvelopeV1 {
    let g = Gold {
        schema_version: 2,
        document_id: p.document.document_id,
        evidence_id: p.document.evidence_id,
        provenance: AnnotationProvenance {
            actor_id: name.into(),
            kind: AnnotatorKind::Assistant,
            method: "manual synthetic fixture".into(),
            version: "1".into(),
            independent_of_implementation: false,
            attestation_reference: None,
        },
        coverage: Coverage {
            mentions: p.assignment.targets.clone(),
            claims: p.assignment.targets.clone(),
        },
        mentions: vec![MentionLabel {
            id: "atlas".into(),
            anchor: EvidenceAnchor {
                document_id: p.document.document_id,
                evidence_id: p.document.evidence_id,
                span: Span::new("body", &p.document.body, 7, 12).unwrap(),
            },
            category: Some("organization".into()),
            identity: Identity::Undetermined,
        }],
        claims: vec![],
    };
    HumanAnnotationEnvelopeV1 {
        schema_version: 1,
        assignment_id: name.into(),
        declared_author: name.into(),
        binding: p.binding.clone(),
        attempt: AnnotationAttempt::Completed { gold: g },
    }
}
fn env() -> (
    HumanStudyDefinitionV1,
    dataset::DatasetManifestV2,
    AssignmentDefinitionV1,
    AuthenticatedActor,
    BlindAnnotationPacketV1,
    HumanAnnotationEnvelopeV1,
) {
    let (s, m, a) = fixture();
    let u = actor("alice", HumanRole::AnnotationAuthor);
    let p = make_blind_packet(&s, &m, &a[0], &u).unwrap();
    let e = envelope(&p, "alice");
    (s, m, a[0].clone(), u, p, e)
}
fn wf() -> HumanWorkflow {
    let (s, m, a) = fixture();
    HumanWorkflow::new(&s, &m, a, &actor("owner", HumanRole::DatasetOwner)).unwrap()
}
fn command(w: &HumanWorkflow, key: &str, action: HumanCommand) -> WorkflowCommandV1 {
    WorkflowCommandV1 {
        schema_version: 1,
        key: key.into(),
        expected_head: w.head().into(),
        input_fingerprint: w.input_fingerprint().into(),
        logical_time: w.events().len() as u64 + 1,
        reason: "synthetic engineering fixture transition".into(),
        action,
    }
}
fn apply(
    w: HumanWorkflow,
    u: &AuthenticatedActor,
    key: &str,
    action: HumanCommand,
) -> HumanWorkflow {
    let c = command(&w, key, action);
    apply_command(&w, u, &c).unwrap().state
}
fn locked() -> HumanWorkflow {
    let mut w = wf();
    for name in ["alice", "bob"] {
        let u = actor(name, HumanRole::AnnotationAuthor);
        let p = w.blind_packet(&u, name).unwrap();
        w = apply(
            w,
            &u,
            &format!("submit-{name}"),
            HumanCommand::Submit {
                annotation: envelope(&p, name),
            },
        );
        w = apply(
            w,
            &u,
            &format!("lock-{name}"),
            HumanCommand::Lock {
                assignment_id: name.into(),
            },
        );
    }
    w
}
#[test]
fn another_principal_assignment_is_denied() {
    let (s, m, a) = fixture();
    assert!(make_blind_packet(&s, &m, &a[0], &actor("bob", HumanRole::AnnotationAuthor)).is_err());
}
#[test]
fn other_author_revision_is_denied_before_independent_submission() {
    let w = locked();
    let w = apply(
        w,
        &actor("owner", HumanRole::DatasetOwner),
        "reopen",
        HumanCommand::Reopen {
            assignment_id: "alice".into(),
        },
    );
    assert!(
        w.read_annotation(&actor("alice", HumanRole::AnnotationAuthor), "bob", 0)
            .is_err()
    );
}
#[test]
fn blind_packet_unknown_and_prediction_fields_are_rejected() {
    let (_, _, _, _, p, _) = env();
    let mut v = serde_json::to_value(p).unwrap();
    v["prediction"] = serde_json::json!({"secret_label":"SENSITIVE"});
    assert!(decode_blind_packet(&serde_json::to_vec(&v).unwrap()).is_err());
}
#[test]
fn packet_serialization_and_debug_do_not_leak_forbidden_channels() {
    let (_, _, _, _, p, e) = env();
    let v = serde_json::to_value(&p).unwrap();
    for key in [
        "prediction",
        "confidence",
        "extractor",
        "peer_labels",
        "sealed_gold",
        "adjudication",
    ] {
        assert!(v.get(key).is_none());
    }
    assert!(!format!("{p:?} {e:?}").contains("Atlas"));
}
#[test]
fn utf8_mid_byte_is_rejected() {
    let (s, m, a, u, _, mut e) = env();
    if let AnnotationAttempt::Completed { gold } = &mut e.attempt {
        gold.mentions[0].anchor.span.start = 1;
    }
    assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_err());
}
#[test]
fn forged_quote_is_rejected() {
    let (s, m, a, u, _, mut e) = env();
    if let AnnotationAttempt::Completed { gold } = &mut e.attempt {
        gold.mentions[0].anchor.span.text = "FORGED".into();
    }
    assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_err());
}
#[test]
fn foreign_document_or_evidence_is_rejected() {
    for document in [true, false] {
        let (s, m, a, u, _, mut e) = env();
        if let AnnotationAttempt::Completed { gold } = &mut e.attempt {
            if document {
                gold.mentions[0].anchor.document_id = Uuid::from_u128(999);
            } else {
                gold.mentions[0].anchor.evidence_id = Uuid::from_u128(999);
            }
        }
        assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_err());
    }
}
#[test]
fn frozen_instruction_kb_context_hashes_must_match() {
    for key in [
        "instruction_sha256",
        "kb_sha256",
        "context_sha256",
        "input_sha256",
    ] {
        let (s, m, a, u, _, e) = env();
        let mut v = serde_json::to_value(e).unwrap();
        v["binding"][key] = serde_json::json!("0".repeat(64));
        let changed: HumanAnnotationEnvelopeV1 =
            decode_annotation(&serde_json::to_vec(&v).unwrap()).unwrap();
        assert!(validate_annotation(&s, &m, &a, &u, &changed, &[]).is_err());
    }
}
#[test]
fn legacy_null_identity_is_not_nil() {
    assert!(serde_json::from_str::<Identity>("null").is_err());
    let (s, m, a, u, _, e) = env();
    let ok = validate_annotation(&s, &m, &a, &u, &e, &[]).unwrap();
    assert!(matches!(
        ok.annotation().attempt,
        AnnotationAttempt::Completed { .. }
    ));
}
#[test]
fn not_attempted_and_explicit_empty_annotation_are_distinct() {
    let (s, m, a, u, _, mut e) = env();
    e.attempt = AnnotationAttempt::NotAttempted;
    assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_ok());
    let w = wf();
    assert!(
        apply_command(
            &w,
            &u,
            &command(&w, "not-attempted", HumanCommand::Submit { annotation: e })
        )
        .is_err()
    );
    let (_, _, _, _, p, _) = env();
    let mut e = envelope(&p, "alice");
    if let AnnotationAttempt::Completed { gold } = &mut e.attempt {
        gold.mentions.clear();
    }
    assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_ok());
}
#[test]
fn partial_and_undetermined_identity_are_distinct() {
    let (s, m, a, u, _, mut e) = env();
    let AnnotationAttempt::Completed { mut gold } = e.attempt.clone() else {
        panic!()
    };
    gold.coverage.mentions.clear();
    e.attempt = AnnotationAttempt::Partial {
        gold,
        unresolved_categories: vec![],
    };
    assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_ok());
}
#[test]
fn uncertain_category_does_not_become_a_fake_v2_label() {
    let (s, m, a, u, p, mut e) = env();
    let AnnotationAttempt::Completed { mut gold } = e.attempt.clone() else {
        panic!()
    };
    gold.mentions.clear();
    e.attempt = AnnotationAttempt::Partial {
        gold,
        unresolved_categories: vec![UnresolvedCategoryMention {
            anchor: EvidenceAnchor {
                document_id: p.document.document_id,
                evidence_id: p.document.evidence_id,
                span: Span::new("body", &p.document.body, 7, 12).unwrap(),
            },
            identity: Identity::Undetermined,
        }],
    };
    assert!(
        validate_annotation(&s, &m, &a, &u, &e, &[])
            .unwrap()
            .annotation()
            .attempt
            .as_gold()
            .is_none()
    );
}
#[test]
fn two_accounts_of_same_participant_are_not_independent() {
    let (s, m, mut assignments) = fixture();
    assignments[1].participant = assignments[0].participant.clone();
    let mut w = HumanWorkflow::new(
        &s,
        &m,
        assignments,
        &actor("owner", HumanRole::DatasetOwner),
    )
    .unwrap();
    for name in ["alice", "bob"] {
        let u = AuthenticatedActor::from_trusted_auth(
            "study",
            name,
            participant("alice"),
            BTreeSet::from([HumanRole::AnnotationAuthor]),
        )
        .unwrap();
        let p = w.blind_packet(&u, name).unwrap();
        w = apply(
            w,
            &u,
            &format!("s-{name}"),
            HumanCommand::Submit {
                annotation: envelope(&p, name),
            },
        );
        w = apply(
            w,
            &u,
            &format!("l-{name}"),
            HumanCommand::Lock {
                assignment_id: name.into(),
            },
        );
    }
    assert!(
        apply_command(
            &w,
            &actor("judge", HumanRole::Adjudicator),
            &command(&w, "begin", HumanCommand::BeginAdjudication)
        )
        .is_err()
    );
}
#[test]
fn exposure_permanently_blocks_independent_resubmission() {
    let w = wf();
    let w = apply(
        w,
        &actor("auditor", HumanRole::ResearchAuditor),
        "expose",
        HumanCommand::RecordExposure {
            assignment_id: "alice".into(),
            kind: ExposureKind::PeerAnnotation,
            reference: "fixture exposure receipt".into(),
        },
    );
    let u = actor("alice", HumanRole::AnnotationAuthor);
    let p = w.blind_packet(&u, "alice").unwrap();
    assert!(
        apply_command(
            &w,
            &u,
            &command(
                &w,
                "submit",
                HumanCommand::Submit {
                    annotation: envelope(&p, "alice")
                }
            )
        )
        .is_err()
    );
}
#[test]
fn annotation_author_cannot_adjudicate_same_case() {
    let w = locked();
    let judge = AuthenticatedActor::from_trusted_auth(
        "study",
        "alice",
        participant("alice"),
        BTreeSet::from([HumanRole::AnnotationAuthor, HumanRole::Adjudicator]),
    )
    .unwrap();
    assert!(
        apply_command(
            &w,
            &judge,
            &command(&w, "begin", HumanCommand::BeginAdjudication)
        )
        .is_err()
    );
}
#[test]
fn different_study_or_round_assignments_do_not_mix() {
    for study in [true, false] {
        let (s, m, mut a) = fixture();
        if study {
            a[1].study_id = "foreign".into()
        } else {
            a[1].round_id = "round-2".into()
        }
        assert!(HumanWorkflow::new(&s, &m, a, &actor("owner", HumanRole::DatasetOwner)).is_err());
    }
}
#[test]
fn stale_predecessor_is_rejected() {
    let w = wf();
    let mut c = command(
        &w,
        "stale",
        HumanCommand::Lock {
            assignment_id: "alice".into(),
        },
    );
    c.expected_head = "0".repeat(64);
    assert_eq!(
        apply_command(&w, &actor("alice", HumanRole::AnnotationAuthor), &c).unwrap_err(),
        HumanError::StaleHead
    );
}
#[test]
fn same_command_is_idempotent_and_changed_payload_conflicts() {
    let w = wf();
    let u = actor("alice", HumanRole::AnnotationAuthor);
    let p = w.blind_packet(&u, "alice").unwrap();
    let c = command(
        &w,
        "idempotent",
        HumanCommand::SaveDraft {
            annotation: envelope(&p, "alice"),
        },
    );
    let first = apply_command(&w, &u, &c).unwrap();
    let repeated = apply_command(&first.state, &u, &c).unwrap();
    assert!(repeated.idempotent);
    assert_eq!(first.state.head(), repeated.state.head());
    let mut changed = c;
    changed.reason = "different payload".into();
    assert_eq!(
        apply_command(&first.state, &u, &changed).unwrap_err(),
        HumanError::CommandConflict
    );
}
#[test]
fn reopen_and_withdraw_keep_old_history() {
    let w = locked();
    let n = w.events().len();
    let owner = actor("owner", HumanRole::DatasetOwner);
    let w = apply(
        w,
        &owner,
        "reopen",
        HumanCommand::Reopen {
            assignment_id: "alice".into(),
        },
    );
    let w = apply(
        w,
        &owner,
        "withdraw",
        HumanCommand::Withdraw {
            assignment_id: "alice".into(),
        },
    );
    assert_eq!(w.events().len(), n + 2);
    assert!(
        w.read_annotation(&actor("alice", HumanRole::AnnotationAuthor), "alice", 0)
            .is_ok()
    );
}
#[test]
fn canonical_unordered_inputs_preserve_head() {
    let (s, m, a) = fixture();
    let owner = actor("owner", HumanRole::DatasetOwner);
    let one = HumanWorkflow::new(&s, &m, a.clone(), &owner).unwrap();
    let mut reversed = a;
    reversed.reverse();
    assert_eq!(
        one.head(),
        HumanWorkflow::new(&s, &m, reversed, &owner).unwrap().head()
    );
}
#[test]
fn modality_stack_order_is_preserved() {
    use oie::semantic::Scope;
    let (_, _, _, _, p, mut e) = env();
    let AnnotationAttempt::Completed { gold } = &mut e.attempt else {
        panic!()
    };
    gold.claims.push(ClaimLabel {
        id: "c".into(),
        anchor: EvidenceAnchor {
            document_id: p.document.document_id,
            evidence_id: p.document.evidence_id,
            span: p.assignment.targets[0].clone(),
        },
        completeness: Completeness::Complete,
        content: ClaimAnnotation::complete(ClaimContent {
            subject: "atlas".into(),
            predicate: "reported".into(),
            object: ClaimObject::Mention("atlas".into()),
            polarity: true,
            modality: vec![Modality::Quotation, Modality::Possibility],
            attribution: None,
            scope: Scope {
                event_time: None,
                valid_from: None,
                valid_to: None,
                time_span: None,
                prospective: true,
            },
            conditions: vec![],
        }),
    });
    let canonical = canonical_annotation(&e).unwrap();
    let AnnotationAttempt::Completed { gold } = canonical.attempt else {
        panic!()
    };
    assert_eq!(
        gold.claims[0].content.as_complete().unwrap().modality,
        vec![Modality::Quotation, Modality::Possibility]
    );
}
#[test]
fn not_representable_is_not_a_v2_gold_candidate() {
    assert!(
        GoldCandidate::NotRepresentableV2 {
            reason: "unrepresentable fixture".into()
        }
        .as_gold()
        .is_none()
    );
    assert!(
        GoldCandidate::Unresolved {
            reason: "unresolved fixture".into()
        }
        .as_gold()
        .is_none()
    );
}
#[test]
fn synthetic_adjudication_cannot_seal_human_gold_or_pass_research() {
    let w = locked();
    let judge = actor("judge", HumanRole::Adjudicator);
    let w = apply(w, &judge, "begin", HumanCommand::BeginAdjudication);
    let inputs = w.adjudication_inputs(&judge).unwrap();
    assert_eq!(inputs.references().len(), 2);
    let decision = AdjudicationDecisionV1 {
        schema_version: 1,
        declared_adjudicator: "judge".into(),
        binding: inputs.binding().clone(),
        submission_revisions: inputs
            .references()
            .iter()
            .map(|r| r.revision().to_owned())
            .collect(),
        candidate: GoldCandidate::Unresolved {
            reason: "synthetic only".into(),
        },
        reason: "synthetic decision, no human claim".into(),
    };
    let w = apply(w, &judge, "decide", HumanCommand::Decide { decision });
    assert_eq!(w.phase(), HumanStage::Adjudicated);
    assert_eq!(
        w.status().research_status,
        oie::evaluation::scoring::ResearchStatus::Inconclusive
    );
    assert_eq!(
        w.status().human_evidence_status,
        oie::evaluation::scoring::HumanEvidenceStatus::Absent
    );
}
#[test]
fn legacy_contracts_and_auto_promotion_remain_unchanged() {
    assert_eq!(oie::semantic::EXTRACTOR_VERSION, "1.0.1");
    assert_eq!(oie::semantic_general::VERSION, "0.1.0");
    let w = wf();
    assert!(!w.status().automatic_identity_promotion_enabled);
    assert!(!w.status().automatic_fact_verification_enabled);
}

#[test]
fn flat_roles_never_grant_a_custodian_or_owner_universal_access() {
    let (_, _, assignments) = fixture();
    let a = &assignments[0];
    let after = AccessState {
        adjudicated: true,
        ..AccessState::default()
    };
    let custodian = actor("custodian", HumanRole::GoldCustodian);
    assert!(authorize_action(&custodian, a, HumanAction::ReadSealedGold, &after).is_ok());
    for action in [
        HumanAction::ReadPacket,
        HumanAction::ReadAnnotation,
        HumanAction::Submit,
        HumanAction::Adjudicate,
        HumanAction::ReadPrediction,
        HumanAction::Reopen,
    ] {
        assert!(authorize_action(&custodian, a, action, &after).is_err());
    }
    let owner = actor("owner", HumanRole::DatasetOwner);
    assert!(authorize_action(&owner, a, HumanAction::Reopen, &after).is_ok());
    for action in [
        HumanAction::Submit,
        HumanAction::ReadAnnotation,
        HumanAction::ReadPrediction,
        HumanAction::ReadSealedGold,
        HumanAction::Adjudicate,
    ] {
        assert!(authorize_action(&owner, a, action, &after).is_err());
    }
    let author = AuthenticatedActor::from_trusted_auth(
        "study",
        "alice",
        participant("alice"),
        BTreeSet::from([
            HumanRole::AnnotationAuthor,
            HumanRole::GoldCustodian,
            HumanRole::EvaluationOperator,
        ]),
    )
    .unwrap();
    for action in [HumanAction::ReadPrediction, HumanAction::ReadSealedGold] {
        assert!(authorize_action(&author, a, action, &after).is_err());
    }
    let op = actor("operator", HumanRole::EvaluationOperator);
    assert!(
        authorize_action(&op, a, HumanAction::ReadPrediction, &AccessState::default()).is_err()
    );
    assert!(authorize_action(&op, a, HumanAction::ReadPrediction, &after).is_ok());
}

#[test]
fn authenticated_author_and_provenance_cannot_be_spoofed() {
    for declaration in [true, false] {
        let (s, m, a, u, _, mut e) = env();
        if declaration {
            e.declared_author = "bob".into();
        } else if let AnnotationAttempt::Completed { gold } = &mut e.attempt {
            gold.provenance.actor_id = "bob".into();
        }
        assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_err());
    }
    let (s, m, a, u, _, mut e) = env();
    e.schema_version = 2;
    assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_err());
}

#[test]
fn nested_unknown_fields_and_errors_never_echo_sensitive_input() {
    let (_, _, _, _, p, e) = env();
    let mut v = serde_json::to_value(&p).unwrap();
    v["assignment"]["targets"][0]["secret_label"] = serde_json::json!("SENSITIVE_LABEL");
    let error = decode_blind_packet(&serde_json::to_vec(&v).unwrap()).unwrap_err();
    assert_eq!(error, HumanError::InvalidJson);
    assert!(!format!("{error:?} {error}").contains("SENSITIVE_LABEL"));
    let mut v = serde_json::to_value(e).unwrap();
    v["attempt"]["gold"]["mentions"][0]["anchor"]["span"]["prediction"] =
        serde_json::json!("SENSITIVE_LABEL");
    assert_eq!(
        decode_annotation(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
        HumanError::InvalidJson
    );
    assert_eq!(
        decode_annotation(b"SENSITIVE_LABEL").unwrap_err(),
        HumanError::InvalidJson
    );
    // The allowlist is checked exactly, not inferred from one absent field.
    let keys: BTreeSet<_> = serde_json::to_value(p)
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from(
            [
                "schema_version",
                "assignment",
                "document",
                "attributions",
                "instructions",
                "kb_snapshot",
                "context",
                "binding"
            ]
            .map(str::to_owned)
        )
    );
}

#[test]
fn explicit_abstention_and_unrepresentable_attempts_stay_distinct() {
    let (s, m, a, u, p, mut e) = env();
    e.attempt = AnnotationAttempt::ExplicitAbstention {
        reason: "no justified interpretation".into(),
    };
    assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_ok());
    assert!(e.attempt.as_gold().is_none());
    e.attempt = AnnotationAttempt::NotRepresentableV2 {
        reason: "fixture requires unsupported nesting".into(),
        anchors: vec![EvidenceAnchor {
            document_id: a.document_id,
            evidence_id: a.evidence_id,
            span: p.assignment.targets[0].clone(),
        }],
    };
    assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_ok());
    assert!(e.attempt.as_gold().is_none());
}

#[test]
fn authoritative_manifest_and_all_source_attributions_bind_the_input() {
    let (s, m, a, u, p, e) = env();
    let mut population = replay_fixture::population(vec![replay_fixture::document(
        1,
        "title",
        "가람 Atlas Beryl.",
        "a",
    )]);
    let mut source = population.documents[0].attributions[0].clone();
    source.evidence_id = Uuid::from_u128(777);
    source.source_id = "b".into();
    population.documents[0].attributions.push(source);
    // Retain the same partition/family to avoid introducing a leakage exclusion.
    population.documents[0].attributions[1].source_id = "a".into();
    let other = dataset::seal(population, replay_fixture::policy()).unwrap();
    assert!(validate_annotation(&s, &other, &a, &u, &e, &[]).is_err());
    let mut changed = s.clone();
    changed.manifest_sha256 = other.manifest_hash().into();
    let packet = make_blind_packet(&changed, &other, &a, &u).unwrap();
    assert_eq!(packet.attributions.len(), 2);
    assert_ne!(p.binding.input_sha256, packet.binding.input_sha256);
    assert_eq!(m.manifest_hash(), s.manifest_sha256);
}

#[test]
fn peer_reads_require_exposure_and_only_return_locked_submitted_revisions() {
    let mut w = wf();
    let bob = actor("bob", HumanRole::AnnotationAuthor);
    let p = w.blind_packet(&bob, "bob").unwrap();
    w = apply(
        w,
        &bob,
        "bob-draft",
        HumanCommand::SaveDraft {
            annotation: envelope(&p, "bob"),
        },
    );
    for name in ["alice", "bob"] {
        let u = actor(name, HumanRole::AnnotationAuthor);
        let p = w.blind_packet(&u, name).unwrap();
        w = apply(
            w,
            &u,
            &format!("s-{name}"),
            HumanCommand::Submit {
                annotation: envelope(&p, name),
            },
        );
        w = apply(
            w,
            &u,
            &format!("l-{name}"),
            HumanCommand::Lock {
                assignment_id: name.into(),
            },
        );
    }
    let alice = actor("alice", HumanRole::AnnotationAuthor);
    assert!(w.read_annotation(&alice, "bob", 1).is_err());
    w = apply(
        w,
        &alice,
        "peer-exposure",
        HumanCommand::RecordExposure {
            assignment_id: "alice".into(),
            kind: ExposureKind::PeerAnnotation,
            reference: "committed fixture exposure".into(),
        },
    );
    assert!(w.read_annotation(&alice, "bob", 1).is_ok());
    assert!(w.read_annotation(&alice, "bob", 0).is_err());
    // The existing pre-exposure locks remain usable; a new independent submission does not.
    assert!(
        apply_command(
            &w,
            &actor("judge", HumanRole::Adjudicator),
            &command(&w, "begin", HumanCommand::BeginAdjudication)
        )
        .is_ok()
    );
    let w = apply(
        w,
        &actor("owner", HumanRole::DatasetOwner),
        "reopen-exposed",
        HumanCommand::Reopen {
            assignment_id: "alice".into(),
        },
    );
    let p = w.blind_packet(&alice, "alice").unwrap();
    assert!(
        apply_command(
            &w,
            &alice,
            &command(
                &w,
                "retry-independent",
                HumanCommand::Submit {
                    annotation: envelope(&p, "alice")
                }
            )
        )
        .is_err()
    );
}

#[test]
fn canonical_label_and_conjunction_order_is_idempotent_but_modal_order_is_not() {
    let (s, m, a, u, p, mut e) = env();
    let AnnotationAttempt::Completed { gold } = &mut e.attempt else {
        panic!()
    };
    gold.mentions.push(MentionLabel {
        id: "beryl".into(),
        anchor: EvidenceAnchor {
            document_id: a.document_id,
            evidence_id: a.evidence_id,
            span: Span::new("body", &p.document.body, 13, 18).unwrap(),
        },
        category: Some("organization".into()),
        identity: Identity::Nil {
            kb_snapshot: "kb-v1".into(),
        },
    });
    for id in ["claim-a", "claim-b"] {
        gold.claims.push(ClaimLabel {
            id: id.into(),
            anchor: EvidenceAnchor {
                document_id: a.document_id,
                evidence_id: a.evidence_id,
                span: p.assignment.targets[0].clone(),
            },
            completeness: Completeness::Complete,
            content: ClaimAnnotation::complete(ClaimContent {
                subject: "atlas".into(),
                predicate: id.into(),
                object: ClaimObject::Mention("beryl".into()),
                polarity: true,
                modality: vec![Modality::Quotation, Modality::Possibility],
                attribution: None,
                scope: oie::semantic::Scope {
                    event_time: None,
                    valid_from: None,
                    valid_to: None,
                    time_span: None,
                    prospective: false,
                },
                conditions: vec![
                    gold.mentions[0].anchor.span.clone(),
                    gold.mentions[1].anchor.span.clone(),
                ],
            }),
        });
    }
    let mut reversed = e.clone();
    if let AnnotationAttempt::Completed { gold } = &mut reversed.attempt {
        gold.mentions.reverse();
        gold.claims.reverse();
        for c in &mut gold.claims {
            if let Annotation::Value(v) = &mut c.content.conditions {
                v.reverse();
            }
        }
    }
    assert!(validate_annotation(&s, &m, &a, &u, &reversed, &[]).is_ok());
    let w = wf();
    let first = command(&w, "canonical", HumanCommand::SaveDraft { annotation: e });
    let mut second = first.clone();
    second.action = HumanCommand::SaveDraft {
        annotation: reversed.clone(),
    };
    let one = apply_command(&w, &u, &first).unwrap();
    let two = apply_command(&w, &u, &second).unwrap();
    assert_eq!(one.state.head(), two.state.head());
    assert!(apply_command(&one.state, &u, &second).unwrap().idempotent);
    if let AnnotationAttempt::Completed { gold } = &mut reversed.attempt
        && let Annotation::Value(v) = &mut gold.claims[0].content.modality
    {
        v.reverse();
    }
    let mut modal = first;
    modal.action = HumanCommand::SaveDraft {
        annotation: reversed,
    };
    assert_ne!(
        one.state.head(),
        apply_command(&w, &u, &modal).unwrap().state.head()
    );
    assert_eq!(
        apply_command(&one.state, &u, &modal).unwrap_err(),
        HumanError::CommandConflict
    );
}

#[test]
fn adjudication_rejects_stale_inputs_and_keeps_decisions_after_reopen() {
    let w = locked();
    let judge = actor("judge", HumanRole::Adjudicator);
    let w = apply(w, &judge, "begin-a", HumanCommand::BeginAdjudication);
    let inputs = w.adjudication_inputs(&judge).unwrap();
    let decision = AdjudicationDecisionV1 {
        schema_version: 1,
        declared_adjudicator: "judge".into(),
        binding: inputs.binding().clone(),
        submission_revisions: inputs
            .references()
            .iter()
            .map(|r| r.revision().into())
            .collect(),
        candidate: GoldCandidate::AdditionalContextRequired {
            reason: "explicit new context required".into(),
        },
        reason: "needs context review".into(),
    };
    let mut bad = decision.clone();
    bad.submission_revisions.pop();
    assert!(
        apply_command(
            &w,
            &judge,
            &command(&w, "bad", HumanCommand::Decide { decision: bad })
        )
        .is_err()
    );
    let w = apply(w, &judge, "decide-a", HumanCommand::Decide { decision });
    assert_eq!(w.decision_count(), 1);
    let w = apply(
        w,
        &actor("owner", HumanRole::DatasetOwner),
        "reopen-a",
        HumanCommand::Reopen {
            assignment_id: "alice".into(),
        },
    );
    assert_eq!(w.decision_count(), 1);
    assert!(w.read_decision(&judge, 0).is_ok());
}

#[test]
fn exposure_ledger_survives_new_round_and_account_aliases() {
    let w = wf();
    let w = apply(
        w,
        &actor("auditor", HumanRole::ResearchAuditor),
        "earlier-exposure",
        HumanCommand::RecordExposure {
            assignment_id: "alice".into(),
            kind: ExposureKind::Prediction,
            reference: "earlier round receipt".into(),
        },
    );
    let (s, m, mut assignments) = fixture();
    for a in &mut assignments {
        a.round_id = "round-2".into();
    }
    assignments[0].principal_id = "alias".into();
    let owner = actor("owner", HumanRole::DatasetOwner);
    let next =
        HumanWorkflow::new_with_exposures(&s, &m, assignments, &owner, w.exposures().to_vec())
            .unwrap();
    let alias = AuthenticatedActor::from_trusted_auth(
        "study",
        "alias",
        participant("alice"),
        BTreeSet::from([HumanRole::AnnotationAuthor]),
    )
    .unwrap();
    let p = next.blind_packet(&alias, "alice").unwrap();
    let mut e = envelope(&p, "alias");
    e.assignment_id = "alice".into();
    assert!(
        apply_command(
            &next,
            &alias,
            &command(
                &next,
                "alias-submit",
                HumanCommand::Submit { annotation: e }
            )
        )
        .is_err()
    );
}

fn external_identity(subject: &str, proof: &str) -> ParticipantIdentity {
    ParticipantIdentity::ExternallyVerified {
        authority: "fixture-registry".into(),
        subject: subject.into(),
        evidence_reference: proof.into(),
    }
}
fn external_actor(name: &str, subject: &str, role: HumanRole) -> AuthenticatedActor {
    AuthenticatedActor::from_trusted_auth(
        "study",
        name,
        external_identity(
            subject,
            "fixture assertion, not actual identity verification",
        ),
        BTreeSet::from([role]),
    )
    .unwrap()
}
#[test]
fn external_identity_aliases_and_proof_rotation_do_not_count_as_two_humans() {
    for same_person in [true, false] {
        let (mut study, _, mut assignments) = fixture();
        let mut pop = replay_fixture::population(vec![replay_fixture::document(
            1,
            "title",
            "가람 Atlas Beryl.",
            "a",
        )]);
        // A fixture for the trusted external contract; no real human or public corpus.
        pop.origin = dataset::DatasetOrigin::PreservedPublic;
        let manifest = dataset::seal(pop, replay_fixture::policy()).unwrap();
        study.manifest_sha256 = manifest.manifest_hash().into();
        study.origin = StudyOrigin::External;
        assignments[0].participant = external_identity("subject-1", "proof-1");
        assignments[1].participant = external_identity(
            if same_person {
                "subject-1"
            } else {
                "subject-2"
            },
            "rotated-proof-2",
        );
        let mut w = HumanWorkflow::new(
            &study,
            &manifest,
            assignments,
            &external_actor("owner", "owner", HumanRole::DatasetOwner),
        )
        .unwrap();
        for (name, subject) in [
            ("alice", "subject-1"),
            (
                "bob",
                if same_person {
                    "subject-1"
                } else {
                    "subject-2"
                },
            ),
        ] {
            let u = external_actor(name, subject, HumanRole::AnnotationAuthor);
            let p = w.blind_packet(&u, name).unwrap();
            let mut e = envelope(&p, name);
            if let AnnotationAttempt::Completed { gold } = &mut e.attempt {
                gold.provenance.kind = AnnotatorKind::HumanClaimed;
                gold.provenance.independent_of_implementation = true;
                gold.provenance.attestation_reference =
                    Some("fixture declaration is not attestation verification".into());
            }
            w = apply(
                w,
                &u,
                &format!("submit-{name}"),
                HumanCommand::Submit { annotation: e },
            );
            w = apply(
                w,
                &u,
                &format!("lock-{name}"),
                HumanCommand::Lock {
                    assignment_id: name.into(),
                },
            );
        }
        let judge = external_actor("judge", "judge", HumanRole::Adjudicator);
        let result = apply_command(
            &w,
            &judge,
            &command(&w, "external-begin", HumanCommand::BeginAdjudication),
        );
        assert_eq!(result.is_err(), same_person);
        assert_eq!(
            w.status().human_evidence_status,
            oie::evaluation::scoring::HumanEvidenceStatus::UnverifiedDeclaration
        );
        assert_eq!(
            w.status().research_status,
            oie::evaluation::scoring::ResearchStatus::Inconclusive
        );
        // A second account for the same author cannot adjudicate either.
        let alias = external_actor("judge-alias", "subject-1", HumanRole::Adjudicator);
        assert!(
            apply_command(
                &w,
                &alias,
                &command(&w, "alias-judge", HumanCommand::BeginAdjudication)
            )
            .is_err()
        );
    }
}

#[test]
fn input_regions_and_context_order_are_canonical_but_forged_context_is_rejected() {
    let (mut study, manifest, mut assignments) = fixture();
    let whole = assignments[0].targets[0].clone();
    let atlas = Span::new("body", "가람 Atlas Beryl.", 7, 12).unwrap();
    let beryl = Span::new("body", "가람 Atlas Beryl.", 13, 18).unwrap();
    for a in &mut assignments {
        a.targets = vec![atlas.clone(), beryl.clone()];
    }
    study.context = ContextDefinition::new(
        "ctx-2",
        vec![
            EvidenceAnchor {
                document_id: Uuid::from_u128(1),
                evidence_id: Uuid::from_u128(101),
                span: atlas.clone(),
            },
            EvidenceAnchor {
                document_id: Uuid::from_u128(1),
                evidence_id: Uuid::from_u128(101),
                span: beryl.clone(),
            },
        ],
    )
    .unwrap();
    let owner = actor("owner", HumanRole::DatasetOwner);
    let one = HumanWorkflow::new(&study, &manifest, assignments.clone(), &owner).unwrap();
    for a in &mut assignments {
        a.targets.reverse();
    }
    study.context.excerpts.reverse();
    let two = HumanWorkflow::new(&study, &manifest, assignments.clone(), &owner).unwrap();
    assert_eq!(one.head(), two.head());
    assert_eq!(one.input_fingerprint(), two.input_fingerprint());
    study.context.excerpts[0].span.text = "FORGED".into();
    study.context = ContextDefinition::new("ctx-2", study.context.excerpts).unwrap();
    assert!(HumanWorkflow::new(&study, &manifest, assignments, &owner).is_err());
    assert_eq!(whole.end, 19);
}

#[test]
fn known_nil_and_not_entity_keep_v2_meanings_and_frozen_snapshot_binding() {
    for identity in [
        Identity::Known {
            identifier: oie::knowledge::Identifier {
                namespace: "fixture".into(),
                value: "42".into(),
            },
            kb_snapshot: "kb-v1".into(),
        },
        Identity::Nil {
            kb_snapshot: "kb-v1".into(),
        },
        Identity::Undetermined,
        Identity::NotEntity,
    ] {
        let (s, m, a, u, _, mut e) = env();
        if let AnnotationAttempt::Completed { gold } = &mut e.attempt {
            gold.mentions[0].category = if matches!(identity, Identity::NotEntity) {
                None
            } else {
                Some("organization".into())
            };
            gold.mentions[0].identity = identity;
        }
        assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_ok());
    }
    let (s, m, a, u, _, mut e) = env();
    if let AnnotationAttempt::Completed { gold } = &mut e.attempt {
        gold.mentions[0].identity = Identity::Nil {
            kb_snapshot: "other-kb".into(),
        };
    }
    assert!(validate_annotation(&s, &m, &a, &u, &e, &[]).is_err());
}

#[test]
fn command_input_time_actor_and_transition_checks_leave_state_unchanged() {
    let w = wf();
    let u = actor("alice", HumanRole::AnnotationAuthor);
    let p = w.blind_packet(&u, "alice").unwrap();
    let c = command(
        &w,
        "draft",
        HumanCommand::SaveDraft {
            annotation: envelope(&p, "alice"),
        },
    );
    let mut bad = c.clone();
    bad.input_fingerprint = "0".repeat(64);
    assert!(apply_command(&w, &u, &bad).is_err());
    bad = c.clone();
    bad.logical_time = 0;
    assert!(apply_command(&w, &u, &bad).is_err());
    bad = c.clone();
    bad.reason.clear();
    assert!(apply_command(&w, &u, &bad).is_err());
    assert!(apply_command(&w, &actor("owner", HumanRole::DatasetOwner), &c).is_err());
    assert!(
        apply_command(
            &w,
            &u,
            &command(
                &w,
                "lock-before-submit",
                HumanCommand::Lock {
                    assignment_id: "alice".into()
                }
            )
        )
        .is_err()
    );
    assert_eq!(w.events().len(), 0);
    let next = apply_command(&w, &u, &c).unwrap().state;
    assert_eq!(next.events()[0].predecessor, w.head());
    assert_eq!(next.events()[0].head, next.head());
    assert_eq!(
        apply_command(&next, &actor("bob", HumanRole::AnnotationAuthor), &c).unwrap_err(),
        HumanError::CommandConflict
    );
}

#[test]
fn forced_v2_adjudication_of_unrepresentable_or_category_pending_input_is_rejected() {
    for unrepresentable in [true, false] {
        let mut w = wf();
        for name in ["alice", "bob"] {
            let u = actor(name, HumanRole::AnnotationAuthor);
            let p = w.blind_packet(&u, name).unwrap();
            let mut e = envelope(&p, name);
            if name == "alice" {
                if unrepresentable {
                    e.attempt = AnnotationAttempt::NotRepresentableV2 {
                        reason: "unsupported fixture meaning".into(),
                        anchors: vec![EvidenceAnchor {
                            document_id: p.document.document_id,
                            evidence_id: p.document.evidence_id,
                            span: p.assignment.targets[0].clone(),
                        }],
                    };
                } else {
                    let AnnotationAttempt::Completed { mut gold } = e.attempt else {
                        panic!()
                    };
                    let unresolved = UnresolvedCategoryMention {
                        anchor: gold.mentions[0].anchor.clone(),
                        identity: Identity::Undetermined,
                    };
                    gold.mentions.clear();
                    e.attempt = AnnotationAttempt::Partial {
                        gold,
                        unresolved_categories: vec![unresolved],
                    };
                }
            }
            w = apply(
                w,
                &u,
                &format!("s-{name}"),
                HumanCommand::Submit { annotation: e },
            );
            w = apply(
                w,
                &u,
                &format!("l-{name}"),
                HumanCommand::Lock {
                    assignment_id: name.into(),
                },
            );
        }
        let judge = actor("judge", HumanRole::Adjudicator);
        w = apply(w, &judge, "begin-forced", HumanCommand::BeginAdjudication);
        let inputs = w.adjudication_inputs(&judge).unwrap();
        let bob = w.read_annotation(&judge, "bob", 0).unwrap();
        let AnnotationAttempt::Completed { mut gold } = bob.attempt else {
            panic!()
        };
        gold.provenance.actor_id = "judge".into();
        let decision = AdjudicationDecisionV1 {
            schema_version: 1,
            declared_adjudicator: "judge".into(),
            binding: inputs.binding().clone(),
            submission_revisions: inputs
                .references()
                .iter()
                .map(|r| r.revision().into())
                .collect(),
            candidate: GoldCandidate::RepresentableV2 {
                gold: Box::new(gold),
            },
            reason: "forced coercion must fail".into(),
        };
        assert!(
            apply_command(
                &w,
                &judge,
                &command(&w, "forced-v2", HumanCommand::Decide { decision })
            )
            .is_err()
        );
    }
}

#[test]
fn representable_synthetic_candidate_is_only_a_candidate_and_retains_lock_history() {
    let w = locked();
    let judge = actor("judge", HumanRole::Adjudicator);
    let w = apply(
        w,
        &judge,
        "begin-representable",
        HumanCommand::BeginAdjudication,
    );
    let inputs = w.adjudication_inputs(&judge).unwrap();
    let source = w.read_annotation(&judge, "alice", 0).unwrap();
    let AnnotationAttempt::Completed { mut gold } = source.attempt else {
        panic!()
    };
    gold.provenance.actor_id = "judge".into();
    let decision = AdjudicationDecisionV1 {
        schema_version: 1,
        declared_adjudicator: "judge".into(),
        binding: inputs.binding().clone(),
        submission_revisions: inputs
            .references()
            .iter()
            .map(|r| r.revision().into())
            .collect(),
        candidate: GoldCandidate::RepresentableV2 {
            gold: Box::new(gold),
        },
        reason: "synthetic engineering candidate only".into(),
    };
    let w = apply(
        w,
        &judge,
        "representable",
        HumanCommand::Decide { decision },
    );
    assert!(
        w.read_decision(&judge, 0)
            .unwrap()
            .candidate
            .as_gold()
            .is_some()
    );
    assert_eq!(
        w.status().human_evidence_status,
        oie::evaluation::scoring::HumanEvidenceStatus::Absent
    );
    let w = apply(
        w,
        &actor("owner", HumanRole::DatasetOwner),
        "reopen-lock",
        HumanCommand::Reopen {
            assignment_id: "alice".into(),
        },
    );
    assert_eq!(w.lock_history_count("alice").unwrap(), 1);
    assert_eq!(w.decision_count(), 1);
}

#[test]
fn adjudicator_peer_exposure_also_disqualifies_a_later_author_assignment() {
    let w = locked();
    let judge = actor("judge", HumanRole::Adjudicator);
    let w = apply(w, &judge, "begin-observer", HumanCommand::BeginAdjudication);
    assert!(w.read_annotation(&judge, "alice", 0).is_ok());
    assert_eq!(w.exposures().len(), 1);
    let (s, m, mut a) = fixture();
    a[0].principal_id = "judge".into();
    a[0].participant = participant("judge");
    a[0].round_id = "round-2".into();
    a[1].round_id = "round-2".into();
    let w = HumanWorkflow::new_with_exposures(
        &s,
        &m,
        a,
        &actor("owner", HumanRole::DatasetOwner),
        w.exposures().to_vec(),
    )
    .unwrap();
    let author = actor("judge", HumanRole::AnnotationAuthor);
    let p = w.blind_packet(&author, "alice").unwrap();
    let mut e = envelope(&p, "judge");
    e.assignment_id = "alice".into();
    assert!(
        apply_command(
            &w,
            &author,
            &command(&w, "tainted-judge", HumanCommand::Submit { annotation: e })
        )
        .is_err()
    );
}

#[test]
fn a_new_adjudicator_records_exposure_before_reading_historical_candidates() {
    let w = locked();
    let judge = actor("judge", HumanRole::Adjudicator);
    let w = apply(w, &judge, "begin-history", HumanCommand::BeginAdjudication);
    let inputs = w.adjudication_inputs(&judge).unwrap();
    let decision = AdjudicationDecisionV1 {
        schema_version: 1,
        declared_adjudicator: "judge".into(),
        binding: inputs.binding().clone(),
        submission_revisions: inputs
            .references()
            .iter()
            .map(|r| r.revision().into())
            .collect(),
        candidate: GoldCandidate::Unresolved {
            reason: "fixture uncertainty".into(),
        },
        reason: "candidate history fixture".into(),
    };
    let w = apply(
        w,
        &judge,
        "history-decision",
        HumanCommand::Decide { decision },
    );
    let other = actor("other-judge", HumanRole::Adjudicator);
    assert!(w.read_decision(&other, 0).is_err());
    let w = apply(
        w,
        &other,
        "history-exposure",
        HumanCommand::RecordOwnExposure {
            kind: ExposureKind::PriorAdjudication,
            reference: "receipt before historical candidate release".into(),
        },
    );
    assert_eq!(w.phase(), HumanStage::Adjudicated);
    assert!(w.read_decision(&other, 0).is_ok());
    assert_eq!(w.decision_count(), 1);
    assert!(
        apply_command(
            &w,
            &other,
            &command(
                &w,
                "cannot-redo-without-reopen",
                HumanCommand::BeginAdjudication
            )
        )
        .is_err()
    );
}
