//! Deterministic append-only C1 event contract. Not a database concurrency guarantee.
use super::{dataset::DatasetManifestV2, human_policy::*, human_protocol::*, scoring::*};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanStage {
    Assigned,
    Draft,
    Submitted,
    Locked,
    Exposed,
    AdjudicationPending,
    Adjudicated,
    Reopened,
    Withdrawn,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum HumanCommand {
    SaveDraft {
        annotation: HumanAnnotationEnvelopeV1,
    },
    Submit {
        annotation: HumanAnnotationEnvelopeV1,
    },
    Lock {
        assignment_id: String,
    },
    RecordExposure {
        assignment_id: String,
        kind: ExposureKind,
        reference: String,
    },
    RecordOwnExposure {
        kind: ExposureKind,
        reference: String,
    },
    BeginAdjudication,
    Decide {
        decision: AdjudicationDecisionV1,
    },
    Reopen {
        assignment_id: String,
    },
    Withdraw {
        assignment_id: String,
    },
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowCommandV1 {
    pub schema_version: u32,
    pub key: String,
    pub expected_head: String,
    pub input_fingerprint: String,
    pub logical_time: u64,
    pub reason: String,
    pub action: HumanCommand,
}
#[derive(Clone, Serialize)]
pub struct HumanEvent {
    pub key: String,
    pub predecessor: String,
    pub head: String,
    pub actor_id: String,
    pub logical_time: u64,
    pub reason: String,
    pub payload_sha256: String,
    pub stage: HumanStage,
}
/// Only this kernel constructs locked references. Deserialization cannot forge one.
#[derive(Clone, Serialize)]
pub struct SubmissionRef {
    assignment_id: String,
    revision: String,
    binding: CaseBinding,
    principal_id: String,
    participant: ParticipantIdentity,
    submitted_sequence: u64,
    locked_sequence: u64,
}
impl SubmissionRef {
    pub fn revision(&self) -> &str {
        &self.revision
    }
    pub fn assignment_id(&self) -> &str {
        &self.assignment_id
    }
    pub fn binding(&self) -> &CaseBinding {
        &self.binding
    }
}
#[derive(Clone)]
pub struct AdjudicationInputSet {
    binding: CaseBinding,
    references: Vec<SubmissionRef>,
}
impl AdjudicationInputSet {
    pub fn references(&self) -> &[SubmissionRef] {
        &self.references
    }
    pub fn binding(&self) -> &CaseBinding {
        &self.binding
    }
}
#[derive(Clone)]
struct Revision {
    annotation: HumanAnnotationEnvelopeV1,
    hash: String,
    submitted: bool,
    sequence: u64,
}
#[derive(Clone)]
struct Stream {
    packet: BlindAnnotationPacketV1,
    stage: HumanStage,
    revisions: Vec<Revision>,
    active_submission: Option<usize>,
    locked: Option<SubmissionRef>,
    lock_history: Vec<SubmissionRef>,
}
#[derive(Clone)]
pub struct HumanWorkflow {
    study: HumanStudyDefinitionV1,
    manifest: DatasetManifestV2,
    streams: BTreeMap<String, Stream>,
    binding: CaseBinding,
    head: String,
    phase: HumanStage,
    events: Vec<HumanEvent>,
    exposures: Vec<ExposureRecord>,
    receipts: BTreeMap<String, String>,
    pending: Option<AdjudicationInputSet>,
    decisions: Vec<AdjudicationDecisionV1>,
}
#[derive(Clone)]
pub struct AppliedCommand {
    pub state: HumanWorkflow,
    pub idempotent: bool,
}
redacted!(
    HumanCommand,
    WorkflowCommandV1,
    HumanEvent,
    SubmissionRef,
    AdjudicationInputSet,
    Revision,
    Stream,
    HumanWorkflow,
    AppliedCommand
);
impl HumanWorkflow {
    pub fn new(
        study: &HumanStudyDefinitionV1,
        manifest: &DatasetManifestV2,
        assignments: Vec<AssignmentDefinitionV1>,
        owner: &AuthenticatedActor,
    ) -> HumanResult<Self> {
        require(
            owner.study_id() == study.study_id && owner.has_role(HumanRole::DatasetOwner),
            HumanError::Denied,
        )?;
        require(
            !assignments.is_empty() && assignments.len() <= 256,
            HumanError::InvalidContract,
        )?;
        participant_kind(study.origin, owner.participant())?;
        let mut streams = BTreeMap::new();
        for a in assignments {
            let packet = build_packet(study, manifest, &a)?;
            require(
                !streams.contains_key(&a.assignment_id),
                HumanError::InvalidContract,
            )?;
            streams.insert(
                a.assignment_id.clone(),
                Stream {
                    packet,
                    stage: HumanStage::Assigned,
                    revisions: vec![],
                    active_submission: None,
                    locked: None,
                    lock_history: vec![],
                },
            );
        }
        let first = streams.values().next().ok_or(HumanError::InvalidContract)?;
        let binding = first.packet.binding.clone();
        require(
            streams.values().all(|s| s.packet.binding == binding),
            HumanError::BindingMismatch,
        )?;
        let mut study = study.clone();
        study.context = first.packet.context.clone();
        let head = hash(&(
            "oie.human.workflow.v1",
            &study,
            streams
                .values()
                .map(|s| &s.packet.assignment)
                .collect::<Vec<_>>(),
            owner,
        ))?;
        Ok(Self {
            study,
            manifest: manifest.clone(),
            streams,
            binding,
            head,
            phase: HumanStage::Assigned,
            events: vec![],
            exposures: vec![],
            receipts: BTreeMap::new(),
            pending: None,
            decisions: vec![],
        })
    }
    /// The trusted adapter must supply the complete prior-case exposure ledger.
    /// Sequence numbers here belong to their source workflow; imported receipts
    /// already disqualify submission regardless of the new round's sequence.
    pub fn new_with_exposures(
        study: &HumanStudyDefinitionV1,
        manifest: &DatasetManifestV2,
        assignments: Vec<AssignmentDefinitionV1>,
        owner: &AuthenticatedActor,
        history: Vec<ExposureRecord>,
    ) -> HumanResult<Self> {
        let mut state = Self::new(study, manifest, assignments, owner)?;
        require(history.len() <= 4096, HumanError::InvalidContract)?;
        let mut keyed = history
            .into_iter()
            .map(|e| Ok((hash(&e)?, e)))
            .collect::<HumanResult<Vec<_>>>()?;
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        require(
            !keyed.windows(2).any(|p| p[0].0 == p[1].0),
            HumanError::InvalidContract,
        )?;
        state.exposures = keyed.into_iter().map(|(_, e)| e).collect();
        state.head = hash(&("oie.human.continuation.v1", &state.head, &state.exposures))?;
        Ok(state)
    }
    pub fn head(&self) -> &str {
        &self.head
    }
    pub fn input_fingerprint(&self) -> &str {
        &self.binding.input_sha256
    }
    pub fn phase(&self) -> HumanStage {
        self.phase
    }
    pub fn events(&self) -> &[HumanEvent] {
        &self.events
    }
    pub fn exposures(&self) -> &[ExposureRecord] {
        &self.exposures
    }
    pub fn decision_count(&self) -> usize {
        self.decisions.len()
    }
    pub fn lock_history_count(&self, id: &str) -> HumanResult<usize> {
        Ok(self.stream(id)?.lock_history.len())
    }
    pub fn assignment_stage(&self, id: &str) -> HumanResult<HumanStage> {
        Ok(self.stream(id)?.stage)
    }
    pub fn status(&self) -> EvaluationStatus {
        EvaluationStatus {
            engineering_status: EngineeringStatus::Computed,
            research_status: ResearchStatus::Inconclusive,
            human_evidence_status: if self.study.origin == StudyOrigin::Synthetic {
                HumanEvidenceStatus::Absent
            } else {
                HumanEvidenceStatus::UnverifiedDeclaration
            },
            automatic_identity_promotion_enabled: false,
            automatic_fact_verification_enabled: false,
        }
    }
    fn stream(&self, id: &str) -> HumanResult<&Stream> {
        self.streams.get(id).ok_or(HumanError::Denied)
    }
    fn was_author(&self, u: &AuthenticatedActor) -> bool {
        self.streams.values().any(|s| {
            let a = &s.packet.assignment;
            a.principal_id == u.principal_id() || a.participant.same_participant(u.participant())
        })
    }
    fn access(&self, u: &AuthenticatedActor, a: &AssignmentDefinitionV1) -> AccessState {
        let actor_has_active_lock = self
            .streams
            .values()
            .any(|s| own(&s.packet.assignment, u) && s.locked.is_some());
        let relevant = |x: &&ExposureRecord| {
            x.study_id == a.study_id
                && x.case_id == a.case_id
                && x.task_id == a.task_id
                && (x.principal_id == u.principal_id()
                    || x.participant.same_participant(u.participant()))
        };
        AccessState {
            actor_was_case_author: self.was_author(u),
            actor_has_active_lock,
            peer_exposure_recorded: self
                .exposures
                .iter()
                .filter(relevant)
                .any(|x| x.kind == ExposureKind::PeerAnnotation),
            exposure_conflict: self.exposures.iter().any(|x| x.affects(a)),
            adjudication_pending: self.phase == HumanStage::AdjudicationPending,
            adjudicated: self.phase == HumanStage::Adjudicated,
        }
    }
    fn authorize(&self, u: &AuthenticatedActor, id: &str, action: HumanAction) -> HumanResult<()> {
        let a = &self.stream(id)?.packet.assignment;
        participant_kind(self.study.origin, u.participant())?;
        authorize_action(u, a, action, &self.access(u, a))
    }
    pub fn blind_packet(
        &self,
        u: &AuthenticatedActor,
        id: &str,
    ) -> HumanResult<BlindAnnotationPacketV1> {
        self.authorize(u, id, HumanAction::ReadPacket)?;
        Ok(self.stream(id)?.packet.clone())
    }
    /// Read only after committing the exposure receipt in C2. C1 merely models it.
    pub fn read_annotation(
        &self,
        u: &AuthenticatedActor,
        id: &str,
        revision: usize,
    ) -> HumanResult<HumanAnnotationEnvelopeV1> {
        self.authorize(u, id, HumanAction::ReadAnnotation)?;
        let stream = self.stream(id)?;
        let revision = stream.revisions.get(revision).ok_or(HumanError::Denied)?;
        if !own(&stream.packet.assignment, u) {
            let locked = stream.locked.as_ref().ok_or(HumanError::Denied)?;
            require(
                revision.submitted && revision.hash == locked.revision,
                HumanError::Denied,
            )?;
            if !self.was_author(u) {
                require(
                    self.pending.as_ref().is_some_and(|p| {
                        p.references
                            .iter()
                            .any(|r| r.assignment_id == id && r.revision == revision.hash)
                    }),
                    HumanError::Denied,
                )?;
            }
        }
        Ok(revision.annotation.clone())
    }
    pub fn adjudication_inputs(&self, u: &AuthenticatedActor) -> HumanResult<AdjudicationInputSet> {
        let id = self
            .streams
            .keys()
            .next()
            .ok_or(HumanError::InvalidContract)?;
        self.authorize(u, id, HumanAction::Adjudicate)?;
        self.pending.clone().ok_or(HumanError::InvalidTransition)
    }
    /// Decisions remain access-controlled history; reopening never removes them.
    pub fn read_decision(
        &self,
        u: &AuthenticatedActor,
        index: usize,
    ) -> HumanResult<AdjudicationDecisionV1> {
        let id = self
            .streams
            .keys()
            .next()
            .ok_or(HumanError::InvalidContract)?;
        self.authorize(u, id, HumanAction::Adjudicate)?;
        require(
            self.exposures.iter().any(|x| {
                x.study_id == self.binding.study_id
                    && x.case_id == self.binding.case_id
                    && x.task_id == self.binding.task_id
                    && x.kind == ExposureKind::PriorAdjudication
                    && (x.principal_id == u.principal_id()
                        || x.participant.same_participant(u.participant()))
            }),
            HumanError::Denied,
        )?;
        self.decisions.get(index).cloned().ok_or(HumanError::Denied)
    }
    fn observer_exposure(
        &mut self,
        actor: &AuthenticatedActor,
        kind: ExposureKind,
        reference: &str,
        sequence: u64,
    ) {
        self.exposures.push(ExposureRecord {
            study_id: self.binding.study_id.clone(),
            case_id: self.binding.case_id.clone(),
            task_id: self.binding.task_id.clone(),
            principal_id: actor.principal_id().into(),
            participant: actor.participant().clone(),
            kind,
            reference: reference.into(),
            sequence,
        });
    }
    fn independent_inputs(&self) -> HumanResult<AdjudicationInputSet> {
        let mut references = vec![];
        for stream in self.streams.values() {
            if let Some(r) = &stream.locked {
                require(r.binding == self.binding, HumanError::BindingMismatch)?;
                require(
                    !self.exposures.iter().any(|x| {
                        x.affects(&stream.packet.assignment) && x.sequence <= r.locked_sequence
                    }),
                    HumanError::ExposureConflict,
                )?;
                require(
                    !references.iter().any(|other: &SubmissionRef| {
                        other.principal_id == r.principal_id
                            || other.participant.same_participant(&r.participant)
                    }),
                    HumanError::IndependenceRequired,
                )?;
                references.push(r.clone());
            }
        }
        require(references.len() >= 2, HumanError::IndependenceRequired)?;
        references.sort_by(|a, b| a.assignment_id.cmp(&b.assignment_id));
        Ok(AdjudicationInputSet {
            binding: self.binding.clone(),
            references,
        })
    }
}
fn canonical_command(c: &WorkflowCommandV1) -> HumanResult<WorkflowCommandV1> {
    let mut c = c.clone();
    match &mut c.action {
        HumanCommand::SaveDraft { annotation } | HumanCommand::Submit { annotation } => {
            *annotation = canonical_annotation(annotation)?
        }
        HumanCommand::Decide { decision } => {
            decision.submission_revisions.sort();
            if let GoldCandidate::RepresentableV2 { gold } = &mut decision.candidate {
                canonical_gold(gold);
            }
        }
        _ => {}
    }
    Ok(c)
}

pub fn apply_command(
    state: &HumanWorkflow,
    actor: &AuthenticatedActor,
    command: &WorkflowCommandV1,
) -> HumanResult<AppliedCommand> {
    let command = canonical_command(command)?;
    let c = &command;
    require(c.schema_version == 1, HumanError::InvalidContract)?;
    bounded(&c.key, 128)?;
    bounded(&c.reason, 1024)?;
    require(actor.study_id() == state.study.study_id, HumanError::Denied)?;
    participant_kind(state.study.origin, actor.participant())?;
    let payload_sha256 = hash(&("oie.human.command.v1", actor, c))?;
    if let Some(old) = state.receipts.get(&c.key) {
        require(old == &payload_sha256, HumanError::CommandConflict)?;
        return Ok(AppliedCommand {
            state: state.clone(),
            idempotent: true,
        });
    }
    require(c.expected_head == state.head, HumanError::StaleHead)?;
    require(
        c.input_fingerprint == state.input_fingerprint(),
        HumanError::BindingMismatch,
    )?;
    require(
        c.logical_time > state.events.last().map_or(0, |e| e.logical_time),
        HumanError::InvalidTransition,
    )?;
    let sequence = state.events.len() as u64 + 1;
    let mut next = state.clone();
    match &c.action {
        HumanCommand::SaveDraft { annotation } | HumanCommand::Submit { annotation } => {
            let submit = matches!(c.action, HumanCommand::Submit { .. });
            let id = &annotation.assignment_id;
            state.authorize(
                actor,
                id,
                if submit {
                    HumanAction::Submit
                } else {
                    HumanAction::SaveDraft
                },
            )?;
            let stream = state.stream(id)?;
            require(
                matches!(
                    stream.stage,
                    HumanStage::Assigned | HumanStage::Draft | HumanStage::Reopened
                ) && state.pending.is_none()
                    && state.phase != HumanStage::Adjudicated,
                HumanError::InvalidTransition,
            )?;
            let validated = validate_annotation(
                &state.study,
                &state.manifest,
                &stream.packet.assignment,
                actor,
                annotation,
                &state.exposures,
            )?;
            require(
                !submit || !matches!(annotation.attempt, AnnotationAttempt::NotAttempted),
                HumanError::InvalidTransition,
            )?;
            let revision = Revision {
                annotation: validated.annotation().clone(),
                hash: hash(&(
                    "oie.human.revision.v1",
                    &state.head,
                    sequence,
                    validated.annotation(),
                ))?,
                submitted: submit,
                sequence,
            };
            let stream = next.streams.get_mut(id).ok_or(HumanError::Denied)?;
            stream.revisions.push(revision);
            stream.stage = if submit {
                HumanStage::Submitted
            } else {
                HumanStage::Draft
            };
            stream.active_submission = submit.then_some(stream.revisions.len() - 1);
            next.phase = stream.stage;
        }
        HumanCommand::Lock { assignment_id } => {
            state.authorize(actor, assignment_id, HumanAction::Lock)?;
            let stream = next
                .streams
                .get_mut(assignment_id)
                .ok_or(HumanError::Denied)?;
            require(
                stream.stage == HumanStage::Submitted
                    && state.pending.is_none()
                    && state.phase != HumanStage::Adjudicated,
                HumanError::InvalidTransition,
            )?;
            let revision = stream
                .revisions
                .get(
                    stream
                        .active_submission
                        .ok_or(HumanError::InvalidTransition)?,
                )
                .ok_or(HumanError::InvalidTransition)?;
            require(revision.submitted, HumanError::InvalidTransition)?;
            let locked = SubmissionRef {
                assignment_id: assignment_id.clone(),
                revision: revision.hash.clone(),
                binding: stream.packet.binding.clone(),
                principal_id: actor.principal_id().into(),
                participant: actor.participant().clone(),
                submitted_sequence: revision.sequence,
                locked_sequence: sequence,
            };
            stream.lock_history.push(locked.clone());
            stream.locked = Some(locked);
            stream.stage = HumanStage::Locked;
            next.phase = HumanStage::Locked;
        }
        HumanCommand::RecordExposure {
            assignment_id,
            kind,
            reference,
        } => {
            state.authorize(actor, assignment_id, HumanAction::RecordExposure)?;
            bounded(reference, 512)?;
            // Authors may request peer access only after lock. Other channels are
            // recorded by the audit/operator boundary and confer no read access.
            require(
                !actor.has_role(HumanRole::AnnotationAuthor)
                    || !own(&state.stream(assignment_id)?.packet.assignment, actor)
                    || *kind == ExposureKind::PeerAnnotation,
                HumanError::Denied,
            )?;
            let stream = next
                .streams
                .get_mut(assignment_id)
                .ok_or(HumanError::Denied)?;
            let a = &stream.packet.assignment;
            next.exposures.push(ExposureRecord {
                study_id: a.study_id.clone(),
                case_id: a.case_id.clone(),
                task_id: a.task_id.clone(),
                principal_id: a.principal_id.clone(),
                participant: a.participant.clone(),
                kind: *kind,
                reference: reference.clone(),
                sequence,
            });
            stream.stage = HumanStage::Exposed;
            next.phase = if state.phase == HumanStage::Adjudicated {
                HumanStage::Adjudicated
            } else {
                HumanStage::Exposed
            };
            // Locks predating exposure stay independent. Pending adjudication is
            // invalidated conservatively and may be rebuilt with current receipts.
            next.pending = None;
        }
        HumanCommand::RecordOwnExposure { kind, reference } => {
            let id = state
                .streams
                .keys()
                .next()
                .ok_or(HumanError::InvalidContract)?;
            state.authorize(actor, id, HumanAction::RecordOwnExposure)?;
            bounded(reference, 512)?;
            next.observer_exposure(actor, *kind, reference, sequence);
            if state.was_author(actor) {
                next.pending = None;
                if state.phase != HumanStage::Adjudicated {
                    next.phase = HumanStage::Exposed;
                }
            }
        }
        HumanCommand::BeginAdjudication => {
            let id = state
                .streams
                .keys()
                .next()
                .ok_or(HumanError::InvalidContract)?;
            state.authorize(actor, id, HumanAction::Adjudicate)?;
            require(
                state.pending.is_none() && state.phase != HumanStage::Adjudicated,
                HumanError::InvalidTransition,
            )?;
            next.pending = Some(state.independent_inputs()?);
            // Receiving the peer input set permanently contaminates this observer
            // for later independent author assignments in the same case/task.
            next.observer_exposure(actor, ExposureKind::PeerAnnotation, &c.key, sequence);
            next.phase = HumanStage::AdjudicationPending;
        }
        HumanCommand::Decide { decision } => {
            let id = state
                .streams
                .keys()
                .next()
                .ok_or(HumanError::InvalidContract)?;
            state.authorize(actor, id, HumanAction::Adjudicate)?;
            require(
                state.phase == HumanStage::AdjudicationPending,
                HumanError::InvalidTransition,
            )?;
            let inputs = state
                .pending
                .as_ref()
                .ok_or(HumanError::InvalidTransition)?;
            let current = state.independent_inputs()?;
            let mut expected: Vec<_> = inputs
                .references
                .iter()
                .map(|r| r.revision.clone())
                .collect();
            expected.sort();
            require(
                hash(&current.references)? == hash(&inputs.references)?
                    && decision.schema_version == 1
                    && decision.binding == inputs.binding
                    && decision.submission_revisions == expected,
                HumanError::BindingMismatch,
            )?;
            require(
                decision.declared_adjudicator == actor.principal_id(),
                HumanError::Denied,
            )?;
            bounded(&decision.reason, 1024)?;
            match &decision.candidate {
                GoldCandidate::RepresentableV2 { gold } => {
                    for r in &inputs.references {
                        let stream = state.stream(&r.assignment_id)?;
                        let rev = stream
                            .revisions
                            .iter()
                            .find(|v| v.hash == r.revision)
                            .ok_or(HumanError::InvalidTransition)?;
                        require(
                            match &rev.annotation.attempt {
                                AnnotationAttempt::NotRepresentableV2 { .. } => false,
                                AnnotationAttempt::Partial {
                                    unresolved_categories,
                                    ..
                                } => unresolved_categories.is_empty(),
                                _ => true,
                            },
                            HumanError::InvalidAnnotation,
                        )?;
                    }
                    require(
                        validate_gold(
                            gold,
                            &state.study,
                            &state.stream(id)?.packet,
                            actor.principal_id(),
                        )?,
                        HumanError::InvalidAnnotation,
                    )?;
                }
                GoldCandidate::Unresolved { reason }
                | GoldCandidate::NotRepresentableV2 { reason }
                | GoldCandidate::AdditionalContextRequired { reason } => bounded(reason, 1024)?,
            }
            next.decisions.push(decision.clone());
            next.observer_exposure(actor, ExposureKind::PriorAdjudication, &c.key, sequence);
            next.pending = None;
            next.phase = HumanStage::Adjudicated;
        }
        HumanCommand::Reopen { assignment_id } | HumanCommand::Withdraw { assignment_id } => {
            let reopen = matches!(c.action, HumanCommand::Reopen { .. });
            state.authorize(
                actor,
                assignment_id,
                if reopen {
                    HumanAction::Reopen
                } else {
                    HumanAction::Withdraw
                },
            )?;
            let stream = next
                .streams
                .get_mut(assignment_id)
                .ok_or(HumanError::Denied)?;
            require(
                if reopen {
                    matches!(
                        stream.stage,
                        HumanStage::Submitted | HumanStage::Locked | HumanStage::Exposed
                    )
                } else {
                    stream.stage != HumanStage::Withdrawn
                },
                HumanError::InvalidTransition,
            )?;
            stream.stage = if reopen {
                HumanStage::Reopened
            } else {
                HumanStage::Withdrawn
            };
            stream.active_submission = None;
            stream.locked = None;
            next.pending = None;
            next.phase = stream.stage;
        }
    }
    let head = hash(&(
        "oie.human.event.v1",
        &state.head,
        &payload_sha256,
        sequence,
        next.phase,
    ))?;
    next.events.push(HumanEvent {
        key: c.key.clone(),
        predecessor: state.head.clone(),
        head: head.clone(),
        actor_id: actor.principal_id().into(),
        logical_time: c.logical_time,
        reason: c.reason.clone(),
        payload_sha256: payload_sha256.clone(),
        stage: next.phase,
    });
    next.head = head;
    next.receipts.insert(c.key.clone(), payload_sha256);
    Ok(AppliedCommand {
        state: next,
        idempotent: false,
    })
}
