//! C1 in-memory contracts. Actors and exposure history cross a trusted caller boundary.
//! No authentication, human attestation, persistence or gold sealing happens here.
use super::{
    dataset::{self, Attribution, DatasetManifestV2, DatasetOrigin},
    protocol_v2::*,
};
use crate::semantic::Span;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::BTreeSet, fmt};
use uuid::Uuid;

pub const HUMAN_SCHEMA_VERSION: u32 = 1;
pub type HumanResult<T> = Result<T, HumanError>;
/// Static error codes deliberately carry no source text, labels, IDs or serde errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HumanError {
    InvalidContract,
    InvalidJson,
    BindingMismatch,
    InvalidAnnotation,
    Denied,
    ExposureConflict,
    InvalidTransition,
    IndependenceRequired,
    StaleHead,
    CommandConflict,
}
impl fmt::Display for HumanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "human_kernel::{self:?}")
    }
}
impl std::error::Error for HumanError {}
macro_rules! redacted { ($($t:ty),+ $(,)?) => { $(impl std::fmt::Debug for $t { fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result { f.write_str(concat!(stringify!($t),"([redacted])")) } })+ }; }
pub(crate) use redacted;
pub(crate) fn require(ok: bool, error: HumanError) -> HumanResult<()> {
    if ok { Ok(()) } else { Err(error) }
}
pub(crate) fn bounded(s: &str, max: usize) -> HumanResult<()> {
    require(
        !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control),
        HumanError::InvalidContract,
    )
}
pub(crate) fn hash(v: &impl Serialize) -> HumanResult<String> {
    dataset::digest(v).map_err(|_| HumanError::InvalidContract)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanRole {
    AnnotationAuthor,
    Adjudicator,
    DatasetOwner,
    EvaluationOperator,
    GoldCustodian,
    ResearchAuditor,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ParticipantIdentity {
    Synthetic {
        subject: String,
    },
    /// Verified by an external layer, not by this constructor or this kernel.
    ExternallyVerified {
        authority: String,
        subject: String,
        evidence_reference: String,
    },
}
impl ParticipantIdentity {
    pub(crate) fn validate(&self) -> HumanResult<()> {
        match self {
            Self::Synthetic { subject } => bounded(subject, 128),
            Self::ExternallyVerified {
                authority,
                subject,
                evidence_reference,
            } => {
                bounded(authority, 128)?;
                bounded(subject, 128)?;
                bounded(evidence_reference, 512)
            }
        }
    }
    /// Proof-reference rotation and account aliases do not create a new person.
    pub(crate) fn same_participant(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Synthetic { subject: a }, Self::Synthetic { subject: b }) => a == b,
            (
                Self::ExternallyVerified {
                    authority: a,
                    subject: b,
                    ..
                },
                Self::ExternallyVerified {
                    authority: c,
                    subject: d,
                    ..
                },
            ) => a == c && b == d,
            _ => false,
        }
    }
}
/// Not deserializable: only the external trusted authentication adapter may construct it.
#[derive(Clone, Serialize)]
pub struct AuthenticatedActor {
    study_id: String,
    principal_id: String,
    participant: ParticipantIdentity,
    roles: BTreeSet<HumanRole>,
}
impl AuthenticatedActor {
    pub fn from_trusted_auth(
        study_id: &str,
        principal_id: &str,
        participant: ParticipantIdentity,
        roles: BTreeSet<HumanRole>,
    ) -> HumanResult<Self> {
        bounded(study_id, 128)?;
        bounded(principal_id, 128)?;
        participant.validate()?;
        require(!roles.is_empty(), HumanError::Denied)?;
        Ok(Self {
            study_id: study_id.into(),
            principal_id: principal_id.into(),
            participant,
            roles,
        })
    }
    pub fn study_id(&self) -> &str {
        &self.study_id
    }
    pub fn principal_id(&self) -> &str {
        &self.principal_id
    }
    pub fn participant(&self) -> &ParticipantIdentity {
        &self.participant
    }
    pub fn has_role(&self, role: HumanRole) -> bool {
        self.roles.contains(&role)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudyOrigin {
    Synthetic,
    External,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Joint,
    Mentions,
    Claims,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenReference {
    pub id: String,
    pub sha256: String,
}
impl FrozenReference {
    fn validate(&self) -> HumanResult<()> {
        bounded(&self.id, 128)?;
        require(dataset::is_hash(&self.sha256), HumanError::InvalidContract)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextDefinition {
    pub revision: String,
    pub excerpts: Vec<EvidenceAnchor>,
    pub sha256: String,
}
impl ContextDefinition {
    pub fn new(revision: &str, mut excerpts: Vec<EvidenceAnchor>) -> HumanResult<Self> {
        bounded(revision, 128)?;
        require(excerpts.len() <= 64, HumanError::InvalidContract)?;
        excerpts.sort_by_key(anchor_key);
        require(
            !excerpts
                .windows(2)
                .any(|p| anchor_key(&p[0]) == anchor_key(&p[1])),
            HumanError::InvalidContract,
        )?;
        let sha256 = hash(&(revision, &excerpts))?;
        Ok(Self {
            revision: revision.into(),
            excerpts,
            sha256,
        })
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanStudyDefinitionV1 {
    pub schema_version: u32,
    pub study_id: String,
    pub manifest_sha256: String,
    pub origin: StudyOrigin,
    pub task: TaskKind,
    pub instructions: FrozenReference,
    pub kb_snapshot: FrozenReference,
    pub target_plan: FrozenReference,
    pub context: ContextDefinition,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssignmentDefinitionV1 {
    pub schema_version: u32,
    pub assignment_id: String,
    pub study_id: String,
    pub round_id: String,
    pub case_id: String,
    pub task_id: String,
    pub principal_id: String,
    pub participant: ParticipantIdentity,
    pub document_id: Uuid,
    pub evidence_id: Uuid,
    pub targets: Vec<Span>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseBinding {
    pub schema_version: u32,
    pub study_id: String,
    pub round_id: String,
    pub case_id: String,
    pub task_id: String,
    pub document_id: Uuid,
    pub evidence_id: Uuid,
    pub instruction_sha256: String,
    pub kb_sha256: String,
    pub context_sha256: String,
    pub input_sha256: String,
}
/// Explicit allowlist. No prediction, peer annotation, adjudication or gold input exists.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlindAnnotationPacketV1 {
    pub schema_version: u32,
    pub assignment: AssignmentDefinitionV1,
    pub document: EvidenceText,
    pub attributions: Vec<Attribution>,
    pub instructions: FrozenReference,
    pub kb_snapshot: FrozenReference,
    pub context: ContextDefinition,
    pub binding: CaseBinding,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnresolvedCategoryMention {
    pub anchor: EvidenceAnchor,
    pub identity: Identity,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnnotationAttempt {
    NotAttempted,
    Completed {
        gold: Gold,
    },
    Partial {
        gold: Gold,
        unresolved_categories: Vec<UnresolvedCategoryMention>,
    },
    ExplicitAbstention {
        reason: String,
    },
    NotRepresentableV2 {
        reason: String,
        anchors: Vec<EvidenceAnchor>,
    },
}
impl AnnotationAttempt {
    pub fn as_gold(&self) -> Option<&Gold> {
        if let Self::Completed { gold } = self {
            Some(gold)
        } else {
            None
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanAnnotationEnvelopeV1 {
    pub schema_version: u32,
    pub assignment_id: String,
    pub declared_author: String,
    pub binding: CaseBinding,
    pub attempt: AnnotationAttempt,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExposureKind {
    PeerAnnotation,
    Prediction,
    SealedGold,
    PriorAdjudication,
}
/// Caller-supplied exposure history must be complete. Workflow produces append-only receipts.
#[derive(Clone, Serialize)]
pub struct ExposureRecord {
    pub(crate) study_id: String,
    pub(crate) case_id: String,
    pub(crate) task_id: String,
    pub(crate) principal_id: String,
    pub(crate) participant: ParticipantIdentity,
    pub(crate) kind: ExposureKind,
    pub(crate) reference: String,
    pub(crate) sequence: u64,
}
impl ExposureRecord {
    pub fn kind(&self) -> ExposureKind {
        self.kind
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub(crate) fn affects(&self, a: &AssignmentDefinitionV1) -> bool {
        self.study_id == a.study_id
            && self.case_id == a.case_id
            && self.task_id == a.task_id
            && (self.principal_id == a.principal_id
                || self.participant.same_participant(&a.participant))
    }
}
#[derive(Clone)]
pub struct ValidatedAnnotation {
    annotation: HumanAnnotationEnvelopeV1,
}
impl ValidatedAnnotation {
    pub fn annotation(&self) -> &HumanAnnotationEnvelopeV1 {
        &self.annotation
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum GoldCandidate {
    RepresentableV2 { gold: Box<Gold> },
    Unresolved { reason: String },
    NotRepresentableV2 { reason: String },
    AdditionalContextRequired { reason: String },
}
impl GoldCandidate {
    pub fn as_gold(&self) -> Option<&Gold> {
        if let Self::RepresentableV2 { gold } = self {
            Some(gold)
        } else {
            None
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdjudicationDecisionV1 {
    pub schema_version: u32,
    pub declared_adjudicator: String,
    pub binding: CaseBinding,
    pub submission_revisions: Vec<String>,
    pub candidate: GoldCandidate,
    pub reason: String,
}
redacted!(
    ParticipantIdentity,
    AuthenticatedActor,
    FrozenReference,
    ContextDefinition,
    HumanStudyDefinitionV1,
    AssignmentDefinitionV1,
    CaseBinding,
    BlindAnnotationPacketV1,
    UnresolvedCategoryMention,
    AnnotationAttempt,
    HumanAnnotationEnvelopeV1,
    ExposureRecord,
    ValidatedAnnotation,
    GoldCandidate,
    AdjudicationDecisionV1
);

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> HumanResult<T> {
    require(bytes.len() <= 4 * 1024 * 1024, HumanError::InvalidJson)?;
    // All nested v2 DTOs already reject unknown fields. Discard the serde error
    // because it may contain the original value or an attacker-chosen field name.
    serde_json::from_slice(bytes).map_err(|_| HumanError::InvalidJson)
}

pub fn decode_annotation(bytes: &[u8]) -> HumanResult<HumanAnnotationEnvelopeV1> {
    decode(bytes)
}
pub fn decode_blind_packet(bytes: &[u8]) -> HumanResult<BlindAnnotationPacketV1> {
    decode(bytes)
}
pub fn decode_command(bytes: &[u8]) -> HumanResult<super::human_workflow::WorkflowCommandV1> {
    decode(bytes)
}
pub(crate) fn anchor_key(a: &EvidenceAnchor) -> (Uuid, Uuid, (String, usize, usize)) {
    (a.document_id, a.evidence_id, span_key(&a.span))
}
pub(crate) fn own(a: &AssignmentDefinitionV1, u: &AuthenticatedActor) -> bool {
    u.study_id == a.study_id
        && u.principal_id == a.principal_id
        && u.participant.same_participant(&a.participant)
}
pub(crate) fn participant_kind(origin: StudyOrigin, p: &ParticipantIdentity) -> HumanResult<()> {
    p.validate()?;
    require(
        matches!(
            (origin, p),
            (
                StudyOrigin::Synthetic,
                ParticipantIdentity::Synthetic { .. }
            ) | (
                StudyOrigin::External,
                ParticipantIdentity::ExternallyVerified { .. }
            )
        ),
        HumanError::InvalidContract,
    )
}

pub fn make_blind_packet(
    study: &HumanStudyDefinitionV1,
    manifest: &DatasetManifestV2,
    assignment: &AssignmentDefinitionV1,
    actor: &AuthenticatedActor,
) -> HumanResult<BlindAnnotationPacketV1> {
    require(
        own(assignment, actor) && actor.has_role(HumanRole::AnnotationAuthor),
        HumanError::Denied,
    )?;
    build_packet(study, manifest, assignment)
}
pub(crate) fn build_packet(
    s: &HumanStudyDefinitionV1,
    m: &DatasetManifestV2,
    a: &AssignmentDefinitionV1,
) -> HumanResult<BlindAnnotationPacketV1> {
    m.verify().map_err(|_| HumanError::InvalidContract)?;
    require(
        s.schema_version == 1
            && a.schema_version == 1
            && s.manifest_sha256 == m.manifest_hash()
            && s.study_id == a.study_id,
        HumanError::BindingMismatch,
    )?;
    require(
        s.origin != StudyOrigin::External || m.origin() != DatasetOrigin::Synthetic,
        HumanError::InvalidContract,
    )?;
    for id in [
        &s.study_id,
        &a.assignment_id,
        &a.round_id,
        &a.case_id,
        &a.task_id,
        &a.principal_id,
    ] {
        bounded(id, 128)?;
    }
    participant_kind(s.origin, &a.participant)?;
    s.instructions.validate()?;
    s.kb_snapshot.validate()?;
    s.target_plan.validate()?;
    let context = ContextDefinition::new(&s.context.revision, s.context.excerpts.clone())?;
    require(
        context.sha256 == s.context.sha256,
        HumanError::BindingMismatch,
    )?;
    for e in &context.excerpts {
        let item = m
            .selected()
            .find(|i| {
                i.document.document_id == e.document_id
                    && i.document
                        .attributions
                        .iter()
                        .any(|x| x.evidence_id == e.evidence_id)
            })
            .ok_or(HumanError::BindingMismatch)?;
        e.validate(&EvidenceText {
            document_id: e.document_id,
            evidence_id: e.evidence_id,
            title: item.document.title.clone(),
            body: item.document.body.clone(),
        })
        .map_err(|_| HumanError::InvalidAnnotation)?;
    }
    let item = m
        .selected()
        .find(|i| {
            i.document.document_id == a.document_id
                && i.document
                    .attributions
                    .iter()
                    .any(|x| x.evidence_id == a.evidence_id)
        })
        .ok_or(HumanError::BindingMismatch)?;
    let document = EvidenceText {
        document_id: a.document_id,
        evidence_id: a.evidence_id,
        title: item.document.title.clone(),
        body: item.document.body.clone(),
    };
    require(
        !a.targets.is_empty() && a.targets.len() <= 256,
        HumanError::InvalidContract,
    )?;
    let mut assignment = a.clone();
    assignment.targets.sort_by_key(span_key);
    for (i, t) in assignment.targets.iter().enumerate() {
        t.validate(&document.title, &document.body)
            .map_err(|_| HumanError::InvalidAnnotation)?;
        require(
            !assignment.targets[..i].iter().any(|p| overlaps(p, t)),
            HumanError::InvalidContract,
        )?;
    }
    let mut attributions = item.document.attributions.clone();
    attributions.sort_by_key(|t| (t.evidence_id, t.source_revision_id, t.source_id.clone()));
    let input_sha256 = hash(&(
        "oie.human.case.v1",
        s.schema_version,
        &s.study_id,
        &s.manifest_sha256,
        s.origin,
        s.task,
        &s.instructions,
        &s.kb_snapshot,
        &s.target_plan,
        &context,
        &a.round_id,
        &a.case_id,
        &a.task_id,
        &document,
        &attributions,
        &assignment.targets,
    ))?;
    let binding = CaseBinding {
        schema_version: 1,
        study_id: s.study_id.clone(),
        round_id: a.round_id.clone(),
        case_id: a.case_id.clone(),
        task_id: a.task_id.clone(),
        document_id: a.document_id,
        evidence_id: a.evidence_id,
        instruction_sha256: s.instructions.sha256.clone(),
        kb_sha256: s.kb_snapshot.sha256.clone(),
        context_sha256: context.sha256.clone(),
        input_sha256,
    };
    Ok(BlindAnnotationPacketV1 {
        schema_version: 1,
        assignment,
        document,
        attributions,
        instructions: s.instructions.clone(),
        kb_snapshot: s.kb_snapshot.clone(),
        context,
        binding,
    })
}

fn kb(identity: &Identity, s: &HumanStudyDefinitionV1) -> HumanResult<()> {
    if let Identity::Known { identifier, .. } = identity {
        bounded(&identifier.namespace, 2048)?;
        bounded(&identifier.value, 256)?;
    }
    match identity {
        Identity::Known { kb_snapshot, .. } | Identity::Nil { kb_snapshot } => require(
            kb_snapshot == &s.kb_snapshot.id,
            HumanError::BindingMismatch,
        ),
        _ => Ok(()),
    }
}
fn in_target(span: &Span, p: &BlindAnnotationPacketV1) -> bool {
    p.assignment.targets.iter().any(|t| contains(t, span))
}
fn covered(target: &Span, regions: &[Span]) -> bool {
    let mut r: Vec<_> = regions
        .iter()
        .filter(|s| s.field == target.field && s.start >= target.start && s.end <= target.end)
        .collect();
    r.sort_by_key(|s| s.start);
    let mut end = target.start;
    for s in r {
        if s.start != end {
            return false;
        }
        end = s.end;
    }
    end == target.end
}
pub(crate) fn validate_gold(
    g: &Gold,
    s: &HumanStudyDefinitionV1,
    p: &BlindAnnotationPacketV1,
    author: &str,
) -> HumanResult<bool> {
    g.validate(&p.document)
        .map_err(|_| HumanError::InvalidAnnotation)?;
    require(g.provenance.actor_id == author, HumanError::Denied)?;
    require(
        match s.origin {
            StudyOrigin::Synthetic => matches!(
                g.provenance.kind,
                AnnotatorKind::Assistant | AnnotatorKind::Model
            ),
            StudyOrigin::External => g.provenance.kind == AnnotatorKind::HumanClaimed,
        },
        HumanError::InvalidAnnotation,
    )?;
    require(
        g.coverage
            .mentions
            .iter()
            .chain(&g.coverage.claims)
            .all(|r| in_target(r, p))
            && g.mentions.iter().all(|m| in_target(&m.anchor.span, p))
            && g.claims.iter().all(|c| in_target(&c.anchor.span, p)),
        HumanError::InvalidAnnotation,
    )?;
    for m in &g.mentions {
        kb(&m.identity, s)?;
    }
    require(
        match s.task {
            TaskKind::Joint => true,
            TaskKind::Mentions => g.claims.is_empty() && g.coverage.claims.is_empty(),
            TaskKind::Claims => g.coverage.mentions.is_empty(),
        },
        HumanError::InvalidAnnotation,
    )?;
    Ok(p.assignment.targets.iter().all(|t| {
        (s.task == TaskKind::Claims || covered(t, &g.coverage.mentions))
            && (s.task == TaskKind::Mentions || covered(t, &g.coverage.claims))
    }) && g
        .claims
        .iter()
        .all(|c| c.completeness == Completeness::Complete))
}
pub fn validate_annotation(
    s: &HumanStudyDefinitionV1,
    m: &DatasetManifestV2,
    a: &AssignmentDefinitionV1,
    u: &AuthenticatedActor,
    e: &HumanAnnotationEnvelopeV1,
    exposures: &[ExposureRecord],
) -> HumanResult<ValidatedAnnotation> {
    let p = make_blind_packet(s, m, a, u)?;
    require(
        e.schema_version == 1 && e.assignment_id == a.assignment_id && e.binding == p.binding,
        HumanError::BindingMismatch,
    )?;
    require(e.declared_author == u.principal_id, HumanError::Denied)?;
    require(
        !exposures.iter().any(|x| x.affects(a)),
        HumanError::ExposureConflict,
    )?;
    match &e.attempt {
        AnnotationAttempt::NotAttempted => {}
        AnnotationAttempt::ExplicitAbstention { reason } => bounded(reason, 1024)?,
        AnnotationAttempt::NotRepresentableV2 { reason, anchors } => {
            bounded(reason, 1024)?;
            require(
                !anchors.is_empty() && anchors.len() <= 128,
                HumanError::InvalidAnnotation,
            )?;
            let mut seen = BTreeSet::new();
            for anchor in anchors {
                require(
                    seen.insert(anchor_key(anchor)),
                    HumanError::InvalidAnnotation,
                )?;
                anchor
                    .validate(&p.document)
                    .map_err(|_| HumanError::InvalidAnnotation)?;
                require(in_target(&anchor.span, &p), HumanError::InvalidAnnotation)?;
            }
        }
        AnnotationAttempt::Completed { gold } => require(
            validate_gold(gold, s, &p, u.principal_id())?,
            HumanError::InvalidAnnotation,
        )?,
        AnnotationAttempt::Partial {
            gold,
            unresolved_categories,
        } => {
            let complete = validate_gold(gold, s, &p, u.principal_id())?;
            require(
                !complete || !unresolved_categories.is_empty(),
                HumanError::InvalidAnnotation,
            )?;
            require(
                unresolved_categories.len() <= 128,
                HumanError::InvalidAnnotation,
            )?;
            let mut seen = BTreeSet::new();
            for x in unresolved_categories {
                x.anchor
                    .validate(&p.document)
                    .map_err(|_| HumanError::InvalidAnnotation)?;
                require(
                    s.task != TaskKind::Claims
                        && in_target(&x.anchor.span, &p)
                        && !matches!(x.identity, Identity::NotEntity)
                        && seen.insert(anchor_key(&x.anchor))
                        && !gold
                            .mentions
                            .iter()
                            .any(|m| anchor_key(&m.anchor) == anchor_key(&x.anchor)),
                    HumanError::InvalidAnnotation,
                )?;
                kb(&x.identity, s)?;
            }
        }
    }
    Ok(ValidatedAnnotation {
        annotation: canonical_annotation(e)?,
    })
}
pub(crate) fn canonical_gold(g: &mut Gold) {
    g.coverage.mentions.sort_by_key(span_key);
    g.coverage.claims.sort_by_key(span_key);
    g.mentions.sort_by(|a, b| a.id.cmp(&b.id));
    g.claims.sort_by(|a, b| a.id.cmp(&b.id));
    for c in &mut g.claims {
        if let Annotation::Value(v) = &mut c.content.conditions {
            v.sort_by_key(span_key);
        }
    }
}
pub fn canonical_annotation(
    e: &HumanAnnotationEnvelopeV1,
) -> HumanResult<HumanAnnotationEnvelopeV1> {
    let mut e = e.clone();
    match &mut e.attempt {
        AnnotationAttempt::Completed { gold } => canonical_gold(gold),
        AnnotationAttempt::Partial {
            gold,
            unresolved_categories,
        } => {
            canonical_gold(gold);
            unresolved_categories.sort_by_key(|x| anchor_key(&x.anchor));
        }
        AnnotationAttempt::NotRepresentableV2 { anchors, .. } => anchors.sort_by_key(anchor_key),
        _ => {}
    }
    Ok(e)
}
