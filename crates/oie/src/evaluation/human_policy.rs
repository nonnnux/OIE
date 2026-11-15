//! Flat study-scoped policy. The caller supplies validated state, never request claims.
use super::human_protocol::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HumanAction {
    ReadPacket,
    ReadAnnotation,
    SaveDraft,
    Submit,
    Lock,
    RecordExposure,
    RecordOwnExposure,
    Adjudicate,
    Reopen,
    Withdraw,
    ReadSealedGold,
    ReadPrediction,
}
/// Trusted state facts. HTTP claims must not be copied into these fields in C2.
#[derive(Clone, Copy, Debug, Default)]
pub struct AccessState {
    pub actor_was_case_author: bool,
    pub actor_has_active_lock: bool,
    pub peer_exposure_recorded: bool,
    pub exposure_conflict: bool,
    pub adjudication_pending: bool,
    pub adjudicated: bool,
}
pub fn authorize_action(
    actor: &AuthenticatedActor,
    assignment: &AssignmentDefinitionV1,
    action: HumanAction,
    state: &AccessState,
) -> HumanResult<()> {
    require(actor.study_id() == assignment.study_id, HumanError::Denied)?;
    let author = actor.has_role(HumanRole::AnnotationAuthor);
    let own = own(assignment, actor);
    let independent_judge = actor.has_role(HumanRole::Adjudicator) && !state.actor_was_case_author;
    let permitted = match action {
        HumanAction::ReadPacket => author && own,
        HumanAction::SaveDraft | HumanAction::Submit => author && own && !state.exposure_conflict,
        HumanAction::Lock => author && own && !state.exposure_conflict,
        HumanAction::ReadAnnotation => {
            (author && own)
                || (author && state.actor_has_active_lock && state.peer_exposure_recorded)
                || (independent_judge && state.adjudication_pending && state.peer_exposure_recorded)
        }
        HumanAction::RecordExposure => {
            actor.has_role(HumanRole::ResearchAuditor)
                || actor.has_role(HumanRole::EvaluationOperator)
                || (author && own && state.actor_has_active_lock)
        }
        HumanAction::RecordOwnExposure => true,
        HumanAction::Adjudicate => independent_judge,
        HumanAction::Reopen | HumanAction::Withdraw => actor.has_role(HumanRole::DatasetOwner),
        HumanAction::ReadSealedGold => {
            !author
                && !state.actor_was_case_author
                && actor.has_role(HumanRole::GoldCustodian)
                && state.adjudicated
        }
        HumanAction::ReadPrediction => {
            !author
                && !state.actor_was_case_author
                && actor.has_role(HumanRole::EvaluationOperator)
                && state.adjudicated
        }
    };
    require(permitted, HumanError::Denied)
}
