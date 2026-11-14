use super::extract::normalized;
use super::*;
use crate::knowledge::{EntityResolver, IdentifierResolver, MentionSpec, Resolution};

pub fn entity_key(entity: &CatalogEntity, synthetic: bool) -> Result<String> {
    if entity.identifier.is_none() {
        return stable_id("lexicon-entry", &(&entity.category, &entity.aliases));
    }
    let mention = MentionSpec {
        text: entity.aliases[0].text.clone(),
        category: entity.category.clone(),
        language: None,
        identifier: entity.identifier.clone(),
        candidates: vec![],
    };
    match IdentifierResolver.resolve(&mention, synthetic)? {
        Resolution::IdentifierAssertion(id) => Ok(id),
        _ => anyhow::bail!("invalid identifier assertion"),
    }
}

pub fn generate(
    input: &Interpretation,
    source: &str,
    synthetic: bool,
    config: &Config,
    alias_only: bool,
) -> Result<Vec<Candidate>> {
    let mut result = Vec::new();
    for m in &input.mentions {
        let reference = input
            .claims
            .iter()
            .find(|c| c.subject == m.local_id || c.object.as_ref() == Some(&m.local_id))
            .and_then(|c| c.scope.event_time.or(c.scope.valid_from));
        let context = normalized(&m.context.text);
        let identifier = m
            .reported_identifier
            .as_ref()
            .and_then(|s| s.text.strip_prefix("[id="))
            .and_then(|s| s.strip_suffix(']'));
        let mut matches = Vec::new();
        for entity in &config.entities {
            if (entity.public_person || entity.category.to_lowercase().contains("person"))
                && !config.allow_public_persons
            {
                continue;
            }
            let aliases = entity
                .aliases
                .iter()
                .filter(|a| normalized(&a.text) == m.normalized)
                .collect::<Vec<_>>();
            if aliases.is_empty() {
                continue;
            }
            let key = entity_key(entity, synthetic)?;
            let expected = entity
                .identifier
                .as_ref()
                .map(|id| format!("{}|{}", id.namespace, id.value));
            let mut signals = vec!["catalog_alias_match_is_not_identity".into()];
            let mut rejected = false;
            let mut explicit = false;
            if let Some(found) = identifier {
                if Some(found) == expected.as_deref() {
                    explicit = true;
                    signals.push("explicit_identifier_span".into());
                } else {
                    rejected = true;
                    signals.push("conflicting_explicit_identifier".into());
                }
            }
            let contextual = entity
                .context
                .iter()
                .filter(|word| {
                    let needle = normalized(word);
                    context
                        .match_indices(&needle)
                        .any(|(at, _)| super::extract::boundary(&context, at, at + needle.len()))
                })
                .count();
            if contextual > 0 {
                signals.push("context_keyword_match".into());
            }
            let source_match = entity.sources.iter().any(|id| id == source);
            if source_match {
                signals.push("reviewed_source_context".into());
            }
            let historical = aliases
                .iter()
                .any(|a| a.valid_from.is_some() || a.valid_to.is_some());
            let mut temporal = 0;
            if historical {
                if let Some(time) = reference {
                    if aliases.iter().any(|a| {
                        a.valid_from.is_none_or(|t| t <= time)
                            && a.valid_to.is_none_or(|t| time < t)
                    }) {
                        temporal = 1;
                        signals.push("explicit_event_scope_compatible_alias".into());
                    } else {
                        rejected = true;
                        signals.push("alias_outside_explicit_event_scope".into());
                    }
                } else {
                    signals.push("historical_alias_event_scope_unknown".into());
                }
            }
            let identity_span = if explicit {
                m.reported_identifier.clone()
            } else {
                None
            };
            let priority = if alias_only {
                (0, 0, 0, 0)
            } else {
                (
                    usize::from(explicit),
                    contextual,
                    usize::from(source_match),
                    temporal,
                )
            };
            matches.push((
                rejected,
                priority,
                Candidate {
                    local_id: stable_id("candidate", &(&m.local_id, &key))?,
                    mention_id: m.local_id.clone(),
                    entity_key: key,
                    identifier: entity.identifier.clone(),
                    category: entity.category.clone(),
                    rank: 0,
                    state: "requires_review".into(),
                    signals,
                    identity_span,
                    public_person: entity.public_person,
                },
            ));
        }
        ensure!(
            matches.len() <= 8,
            "too many identity candidates; review the catalog"
        );
        matches.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.2.entity_key.cmp(&b.2.entity_key))
        });
        let first = matches.first().map(|v| (v.0, v.1));
        let ties = matches.iter().filter(|v| Some((v.0, v.1)) == first).count();
        for (index, (rejected, priority, mut candidate)) in matches.into_iter().enumerate() {
            candidate.rank = index + 1;
            candidate.state = if rejected {
                "rejected"
            } else if alias_only && index == 0 {
                "candidate"
            } else if first == Some((false, priority)) && ties > 1 {
                "ambiguous"
            } else if index == 0 && priority != (0, 0, 0, 0) {
                "candidate"
            } else {
                "requires_review"
            }
            .into();
            if candidate.public_person {
                candidate.state = "requires_review".into();
                candidate
                    .signals
                    .push("person_identity_never_automatically_promoted".into());
            }
            if candidate.identifier.is_none() {
                candidate.state = "requires_review".into();
                candidate
                    .signals
                    .push("recognition_lexicon_has_no_identity_identifier".into());
            }
            result.push(candidate);
        }
    }
    Ok(result)
}
pub fn proposed_key<'a>(input: &'a Interpretation, mention: &str) -> Option<&'a str> {
    let mut values = input
        .candidates
        .iter()
        .filter(|c| c.mention_id == mention && c.state == "candidate");
    let value = values.next()?;
    if values.next().is_some() {
        None
    } else {
        Some(&value.entity_key)
    }
}

pub fn correlate(
    left: &Claim,
    li: &Interpretation,
    right: &Claim,
    ri: &Interpretation,
) -> Option<Correlation> {
    let (ls, rs) = (
        proposed_key(li, &left.subject)?,
        proposed_key(ri, &right.subject)?,
    );
    if ls != rs {
        return None;
    }
    if left.predicate != right.predicate {
        return Some(Correlation {
            kind: "related".into(),
            reasons: vec!["same_candidate_subject_different_predicates".into()],
            independence: "unknown".into(),
            state: "candidate".into(),
        });
    }
    let object_equal = match (&left.object, &right.object, &left.literal, &right.literal) {
        (Some(a), Some(b), _, _) => proposed_key(li, a)
            .zip(proposed_key(ri, b))
            .is_some_and(|(a, b)| a == b),
        (_, _, Some(a), Some(b)) => {
            a.context == b.context
                && a.canonical_unit.is_some()
                && a.canonical_unit == b.canonical_unit
                && a.canonical_value == b.canonical_value
        }
        _ => false,
    };
    let numeric_conflict = left
        .literal
        .as_ref()
        .zip(right.literal.as_ref())
        .is_some_and(|(a, b)| {
            a.context == b.context
                && a.canonical_unit.is_some()
                && a.canonical_unit == b.canonical_unit
                && a.canonical_value.is_some()
                && b.canonical_value.is_some()
                && a.canonical_value != b.canonical_value
        });
    let interval_equal = left.scope.valid_from.is_some()
        && left.scope.valid_to.is_some()
        && left.scope.valid_from == right.scope.valid_from
        && left.scope.valid_to == right.scope.valid_to;
    let event_equal =
        left.scope.event_time.is_some() && left.scope.event_time == right.scope.event_time;
    let same_scope = interval_equal || event_equal;
    let assertive = left.modality == "asserted"
        && right.modality == "asserted"
        && left.attribution.is_none()
        && right.attribution.is_none()
        && !left.scope.prospective
        && !right.scope.prospective;
    let kind = if same_scope
        && assertive
        && ((object_equal && left.polarity != right.polarity) || numeric_conflict)
    {
        "contradiction_candidate"
    } else if object_equal
        && left.polarity == right.polarity
        && left.modality == right.modality
        && left.scope.event_time == right.scope.event_time
        && left.scope.valid_from == right.scope.valid_from
        && left.scope.valid_to == right.scope.valid_to
        && left.scope.prospective == right.scope.prospective
        && left.attribution.is_none()
        && right.attribution.is_none()
    {
        "equivalent"
    } else if object_equal && assertive && left.polarity == right.polarity {
        match (
            left.scope.valid_from,
            left.scope.valid_to,
            right.scope.valid_from,
            right.scope.valid_to,
        ) {
            (Some(a), Some(b), Some(c), Some(d)) if a >= c && b <= d && (a != c || b != d) => {
                "more_specific"
            }
            (Some(a), Some(b), Some(c), Some(d)) if c >= a && d <= b && (a != c || b != d) => {
                "more_general"
            }
            _ => "related",
        }
    } else {
        "related"
    };
    Some(Correlation {
        kind: kind.into(),
        reasons: vec![
            "candidate_identity_alignment_not_identity_proof".into(),
            if same_scope {
                "matching_explicit_temporal_scope"
            } else {
                "unknown_or_different_temporal_scope"
            }
            .into(),
            "modality_attribution_and_units_checked".into(),
        ],
        independence: "unknown".into(),
        state: "candidate_unresolved_truth".into(),
    })
}
