//! Writing the conflict plan and source records.

use super::*;

fn composition_request_payload(request: &CompositionRequest) -> CompositionRequestPayload {
    CompositionRequestPayload {
        baseline: request.baseline.as_str().to_owned(),
        accepted: request
            .accepted
            .iter()
            .map(|commit| commit.as_str().to_owned())
            .collect(),
        catalog: request
            .catalog
            .iter()
            .map(|item| ContributionPayload {
                id: item.id.clone(),
                lineage: item.lineage.as_ref().map(ToString::to_string),
                requires: item.requires.clone(),
                atomic_group: item.atomic_group.clone(),
                revision_of: item.revision_of.clone(),
                derived_from: item.derived_from.clone(),
            })
            .collect(),
        deliveries: request.deliveries.clone(),
        budget: CompositionBudgetPayload {
            max_contributions: request.budget.max_contributions,
            max_paths: request.budget.max_paths,
            max_bytes: request.budget.max_bytes.to_string(),
            max_merges: request.budget.max_merges,
        },
    }
}

pub(super) fn write_conflict_plan_record(
    store: &CollaborationStore,
    wave: &Wave,
    request: &CompositionRequest,
    composition: &Composition,
    requirements: &[RequirementRef],
    revisions: Option<&BTreeMap<String, RecordId>>,
    pins: &composer::ProvisionalTextProfilePins,
) -> Result<resolution::RecordRef, WaveError> {
    let CompositionOutcome::Conflict {
        baseline,
        conflicts,
    } = &composition.outcome
    else {
        return Err(WaveError::Invalid(
            "conflict source requires a conflict composition".into(),
        ));
    };
    if *baseline != request.baseline
        || request.deliveries != wave.spec.selected
        || request.deliveries.len() != composition.order.len()
        || composition.order.len() != wave.spec.selected.len()
        || conflicts.is_empty()
        || pins.profile != composer::PROVISIONAL_TEXT_PROFILE
    {
        return Err(WaveError::Invalid(
            "conflict source does not match the frozen wave".into(),
        ));
    }
    let selected: BTreeSet<&str> = wave.spec.selected.iter().map(String::as_str).collect();
    let ordered: BTreeSet<&str> = composition.order.iter().map(String::as_str).collect();
    if selected.len() != wave.spec.selected.len()
        || ordered.len() != composition.order.len()
        || selected != ordered
    {
        return Err(WaveError::Invalid(
            "conflict source order is not the complete selected set".into(),
        ));
    }
    let mut catalog = BTreeMap::new();
    for item in &request.catalog {
        if catalog.insert(item.id.as_str(), item).is_some() {
            return Err(WaveError::Invalid(
                "conflict source catalog repeats a contribution".into(),
            ));
        }
    }
    let order = composition
        .order
        .iter()
        .map(|contribution_id| {
            let contribution = catalog.get(contribution_id.as_str()).ok_or_else(|| {
                WaveError::Invalid("conflict source order has an unknown contribution".into())
            })?;
            let lineage = contribution
                .lineage
                .as_ref()
                .ok_or_else(|| WaveError::Invalid("conflict source lineage is missing".into()))?;
            let retained =
                archive::retained_contribution(store, lineage)?.ok_or(TargetError::Missing)?;
            Ok(ConflictOrderPayload {
                id: contribution_id.clone(),
                lineage: lineage.to_string(),
                base_commit: retained.base.commit.as_str().to_owned(),
                result_commit: retained.result.commit.as_str().to_owned(),
                base_snapshot: retained.base.snapshot_id.to_string(),
                result_snapshot: retained.result.snapshot_id.to_string(),
                revision: revisions
                    .and_then(|revisions| revisions.get(contribution_id))
                    .map(ToString::to_string),
            })
        })
        .collect::<Result<Vec<_>, WaveError>>()?;
    let payload = ConflictPlanPayload {
        schema_name: CONFLICT_PLAN_SCHEMA_NAME.into(),
        version: 1,
        wave: wave.id.to_string(),
        revision: wave.spec.revision.clone(),
        profile: pins.profile.clone(),
        engine: ConflictEnginePayload {
            engine: pins.engine.clone(),
            version: pins.version.clone(),
            diff: pins.diff.clone(),
            move_window: pins.move_window,
        },
        policy: wave.spec.policy,
        request: composition_request_payload(request),
        selected: wave.spec.selected.clone(),
        prior_completion: wave.spec.prior_completion.clone(),
        order,
        conflicts: conflicts
            .iter()
            .map(|conflict| ConflictPayload {
                path: conflict.path.clone(),
                input: conflict.input.as_str().to_owned(),
                reason: conflict.reason.code().to_owned(),
            })
            .collect(),
        requirements: requirement_payloads(requirements),
        usage: BudgetUsagePayload {
            contributions: composition.usage.contributions,
            paths: composition.usage.paths,
            bytes: composition.usage.bytes.to_string(),
            merges: composition.usage.merges,
        },
    };
    let bytes = serde_json::to_vec(&payload)?;
    if bytes.len() > CONFLICT_SOURCE_MAX_BYTES {
        return Err(WaveError::Invalid(
            "conflict plan record exceeds its byte limit".into(),
        ));
    }
    let record = Record::decode(&bytes, &[&CONFLICT_PLAN_SCHEMA])
        .map_err(|error| WaveError::Invalid(format!("conflict plan record: {error}")))?;
    let object = archive::put_object(store, &record.canonical_bytes())?;
    Ok(resolution::RecordRef {
        id: record.id(),
        object,
    })
}

pub(super) fn write_conflict_source_record(
    store: &CollaborationStore,
    wave: &Wave,
    request: &resolution::RecordRef,
    plan: &resolution::RecordRef,
) -> Result<resolution::RecordRef, WaveError> {
    let payload = ConflictSourcePayload {
        schema_name: CONFLICT_SOURCE_SCHEMA_NAME.into(),
        version: 1,
        wave: wave.id.to_string(),
        revision: wave.spec.revision.clone(),
        request: RecordRefPayload {
            id: request.id.to_string(),
            object: request.object.hex(),
        },
        plan: RecordRefPayload {
            id: plan.id.to_string(),
            object: plan.object.hex(),
        },
    };
    let bytes = serde_json::to_vec(&payload)?;
    if bytes.len() > CONFLICT_SOURCE_MAX_BYTES {
        return Err(WaveError::Invalid(
            "conflict source record exceeds its byte limit".into(),
        ));
    }
    let record = Record::decode(&bytes, &[&CONFLICT_SOURCE_SCHEMA])
        .map_err(|error| WaveError::Invalid(format!("conflict source record: {error}")))?;
    let object = archive::put_object(store, &record.canonical_bytes())?;
    Ok(resolution::RecordRef {
        id: record.id(),
        object,
    })
}

pub(super) fn conflict_record_ref(
    payload: &RecordRefPayload,
) -> Result<resolution::RecordRef, WaveError> {
    let id = id(&payload.id)?;
    if id.as_str() != payload.id {
        return Err(WaveError::Invalid(
            "conflict source record id encoding".into(),
        ));
    }
    let object = archive::parse_digest(&payload.object)
        .ok_or_else(|| WaveError::Invalid("conflict source object digest".into()))?;
    if object.hex() != payload.object {
        return Err(WaveError::Invalid(
            "conflict source object digest encoding".into(),
        ));
    }
    Ok(resolution::RecordRef { id, object })
}
