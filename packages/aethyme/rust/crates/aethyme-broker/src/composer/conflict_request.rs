//! The composition request a conflict plan stands for.

use super::*;

pub(super) fn composition_request_from_conflict_plan(
    payload: &crate::local_wave::ConflictPlanPayload,
) -> Result<(CompositionRequest, Option<BTreeMap<String, RecordId>>), ComposeError> {
    if payload.schema_name != "aethyme.local-conflict-plan/experimental-v0" || payload.version != 1
    {
        return Err(ComposeError::InvalidRequest(
            "frozen conflict plan schema version".into(),
        ));
    }
    let max_bytes = payload
        .request
        .budget
        .max_bytes
        .parse::<u64>()
        .map_err(|_| ComposeError::InvalidRequest("frozen byte budget".into()))?;
    if max_bytes.to_string() != payload.request.budget.max_bytes {
        return Err(ComposeError::InvalidRequest(
            "frozen byte budget is not canonical".into(),
        ));
    }
    let request = CompositionRequest {
        baseline: CommitOid::parse(&payload.request.baseline)?,
        accepted: payload
            .request
            .accepted
            .iter()
            .map(|commit| CommitOid::parse(commit).map_err(ComposeError::from))
            .collect::<Result<Vec<_>, _>>()?,
        catalog: payload
            .request
            .catalog
            .iter()
            .map(|item| {
                Ok(ContributionSpec {
                    id: item.id.clone(),
                    lineage: item
                        .lineage
                        .as_deref()
                        .map(RecordId::parse)
                        .transpose()
                        .map_err(|error| ComposeError::InvalidRequest(error.to_string()))?,
                    requires: item.requires.clone(),
                    atomic_group: item.atomic_group.clone(),
                    revision_of: item.revision_of.clone(),
                    derived_from: item.derived_from.clone(),
                })
            })
            .collect::<Result<Vec<_>, ComposeError>>()?,
        deliveries: payload.request.deliveries.clone(),
        budget: CompositionBudget {
            max_contributions: payload.request.budget.max_contributions,
            max_paths: payload.request.budget.max_paths,
            max_bytes,
            max_merges: payload.request.budget.max_merges,
        },
    };

    let pinned_revisions = payload
        .order
        .iter()
        .filter(|item| item.revision.is_some())
        .count();
    let revisions = if pinned_revisions == 0 {
        None
    } else {
        if pinned_revisions != payload.order.len() {
            return Err(ComposeError::InvalidRequest(
                "frozen revision pins are incomplete".into(),
            ));
        }
        let mut revisions = BTreeMap::new();
        for item in &payload.order {
            let revision = RecordId::parse(item.revision.as_deref().unwrap_or_default())
                .map_err(|error| ComposeError::InvalidRequest(error.to_string()))?;
            if revisions.insert(item.id.clone(), revision).is_some() {
                return Err(ComposeError::InvalidRequest(
                    "frozen revision pins repeat a contribution".into(),
                ));
            }
        }
        Some(revisions)
    };
    Ok((request, revisions))
}

pub(super) fn validate_conflict_profile_pins(
    payload: &crate::local_wave::ConflictPlanPayload,
) -> Result<(), ComposeError> {
    let current = provisional_text_profile_pins()?;
    if payload.profile != current.profile
        || payload.engine.engine != current.engine
        || payload.engine.version != current.version
        || payload.engine.diff != current.diff
        || payload.engine.move_window != current.move_window
    {
        return Err(ComposeError::InvalidRequest(
            "frozen conflict profile pins do not match this composer".into(),
        ));
    }
    Ok(())
}
