//! Checking the records behind a conflict request binding.

use super::*;

pub(super) fn validate_conflict_request_binding_records(
    store: &mut CollaborationStore,
    repo: &Path,
    request_ref: &resolution::RecordRef,
    source_ref: &resolution::RecordRef,
    expected_wave: Option<&Wave>,
) -> Result<CurrentConflictRequestBinding, WaveError> {
    let source_bytes =
        archive::read_object_bounded(store, &source_ref.object, CONFLICT_SOURCE_MAX_BYTES)?;
    let source_record = Record::decode(&source_bytes, &[&CONFLICT_SOURCE_SCHEMA])
        .map_err(|error| WaveError::Invalid(format!("conflict source record: {error}")))?;
    if source_record.id() != source_ref.id || source_record.canonical_bytes() != source_bytes {
        return Err(WaveError::Invalid("conflict source record digest".into()));
    }
    let source_payload: ConflictSourcePayload = serde_json::from_slice(&source_bytes)?;
    if source_payload.schema_name != CONFLICT_SOURCE_SCHEMA_NAME || source_payload.version != 1 {
        return Err(WaveError::Invalid("conflict source record version".into()));
    }
    let source_wave = id(&source_payload.wave)?;
    let source_revision = id(&source_payload.revision)?;
    if source_wave.as_str() != source_payload.wave
        || source_revision.as_str() != source_payload.revision
    {
        return Err(WaveError::Invalid(
            "conflict source identifier encoding".into(),
        ));
    }
    let bound_request = conflict_record_ref(&source_payload.request)?;
    let plan_ref = conflict_record_ref(&source_payload.plan)?;
    if bound_request != *request_ref {
        return Err(WaveError::Invalid(
            "conflict source request reference mismatch".into(),
        ));
    }
    if let Some(wave) = expected_wave
        && (source_payload.wave != wave.id.as_str()
            || source_payload.revision != wave.spec.revision
            || wave.resolution_request.as_ref() != Some(request_ref)
            || wave.composition_source.as_ref() != Some(source_ref)
            || wave.spec.selected.is_empty())
    {
        return Err(WaveError::Stale);
    }

    let plan_bytes =
        archive::read_object_bounded(store, &plan_ref.object, CONFLICT_SOURCE_MAX_BYTES)?;
    let plan_record = Record::decode(&plan_bytes, &[&CONFLICT_PLAN_SCHEMA])
        .map_err(|error| WaveError::Invalid(format!("conflict plan record: {error}")))?;
    if plan_record.id() != plan_ref.id || plan_record.canonical_bytes() != plan_bytes {
        return Err(WaveError::Invalid("conflict plan record digest".into()));
    }
    let plan_payload: ConflictPlanPayload = serde_json::from_slice(&plan_bytes)?;
    if plan_payload.schema_name != CONFLICT_PLAN_SCHEMA_NAME || plan_payload.version != 1 {
        return Err(WaveError::Invalid("conflict plan record version".into()));
    }
    if plan_payload.prior_completion.is_some() || !plan_payload.request.accepted.is_empty() {
        return Err(WaveError::ResolutionUnsupported);
    }
    let _frozen_request = request_from_payload(&plan_payload.request)?;
    plan_payload.policy.validate()?;
    if source_payload.wave != plan_payload.wave
        || source_payload.revision != plan_payload.revision
        || plan_payload.profile != composer::PROVISIONAL_TEXT_PROFILE
        || plan_payload.engine.engine != "git merge-file"
        || plan_payload.engine.version.trim().is_empty()
        || plan_payload.engine.version.len() > 256
        || plan_payload.engine.diff.is_empty()
        || plan_payload.engine.diff.len() > 256
        || plan_payload.engine.move_window == 0
    {
        return Err(WaveError::Invalid("conflict plan source binding".into()));
    }
    let plan_wave = id(&plan_payload.wave)?;
    let plan_revision = id(&plan_payload.revision)?;
    if plan_wave.as_str() != plan_payload.wave
        || plan_revision.as_str() != plan_payload.revision
        || source_wave != plan_wave
        || source_revision != plan_revision
    {
        return Err(WaveError::Invalid(
            "conflict plan identifier binding".into(),
        ));
    }
    if let Some(wave) = expected_wave
        && (plan_payload.wave != wave.id.as_str()
            || plan_payload.revision != wave.spec.revision
            || plan_payload.selected != wave.spec.selected
            || plan_payload.policy != wave.spec.policy)
    {
        return Err(WaveError::Stale);
    }

    let selected: BTreeSet<&str> = plan_payload.selected.iter().map(String::as_str).collect();
    let ordered: BTreeSet<&str> = plan_payload
        .order
        .iter()
        .map(|entry| entry.id.as_str())
        .collect();
    if plan_payload.selected.is_empty()
        || selected.len() != plan_payload.selected.len()
        || ordered.len() != plan_payload.order.len()
        || selected != ordered
        || plan_payload.request.deliveries != plan_payload.selected
    {
        return Err(WaveError::Invalid(
            "conflict plan is not the complete selected order".into(),
        ));
    }

    let mut catalog = BTreeMap::new();
    for contribution in &plan_payload.request.catalog {
        if catalog
            .insert(contribution.id.as_str(), contribution)
            .is_some()
        {
            return Err(WaveError::Invalid(
                "conflict plan catalog repeats a contribution".into(),
            ));
        }
    }
    let mut order = BTreeMap::new();
    let mut lineages = BTreeSet::new();
    for entry in &plan_payload.order {
        let contribution = catalog
            .get(entry.id.as_str())
            .ok_or_else(|| WaveError::Invalid("conflict plan order has no catalog entry".into()))?;
        if contribution.lineage.as_deref() != Some(entry.lineage.as_str())
            || !lineages.insert(entry.lineage.as_str())
        {
            return Err(WaveError::Invalid("conflict plan lineage binding".into()));
        }
        let lineage = id(&entry.lineage)?;
        let retained =
            archive::retained_contribution(store, &lineage)?.ok_or(TargetError::Missing)?;
        if retained.base.commit.as_str() != entry.base_commit
            || retained.result.commit.as_str() != entry.result_commit
            || retained.base.snapshot_id.as_str() != entry.base_snapshot
            || retained.result.snapshot_id.as_str() != entry.result_snapshot
        {
            return Err(WaveError::Invalid(
                "conflict plan retained lineage changed".into(),
            ));
        }
        order.insert(entry.id.as_str(), entry);
    }

    let request = resolution::load_request(store, repo, request_ref)?;
    let resolution::Trigger::Conflict(conflicts) = request.trigger() else {
        return Err(WaveError::Invalid(
            "frozen conflict source is not bound to a conflict request".into(),
        ));
    };
    if conflicts.is_empty()
        || request.baseline().commit.as_str() != plan_payload.request.baseline
        || request.requirements().len() != plan_payload.requirements.len()
        || conflicts.len() != plan_payload.conflicts.len()
    {
        return Err(WaveError::Invalid("conflict plan request binding".into()));
    }
    for (actual, frozen) in conflicts.iter().zip(&plan_payload.conflicts) {
        if actual.path != frozen.path
            || actual.input.as_str() != frozen.input
            || actual.reason != frozen.reason
            || !plan_payload
                .order
                .iter()
                .any(|entry| entry.result_commit == frozen.input)
        {
            return Err(WaveError::Invalid(
                "conflict plan conflict list changed".into(),
            ));
        }
    }
    for (actual, frozen) in request
        .requirements()
        .iter()
        .zip(&plan_payload.requirements)
    {
        if actual.id != frozen.id || actual.path != frozen.path {
            return Err(WaveError::Invalid(
                "conflict plan requirement list changed".into(),
            ));
        }
    }
    for member in request
        .decision_members()
        .iter()
        .chain(request.members())
        .chain(request.contents())
    {
        let frozen = order.get(member.id.as_str()).ok_or_else(|| {
            WaveError::Invalid("conflict request member is outside frozen order".into())
        })?;
        if member.lineage.as_str() != frozen.lineage
            || member.base_commit.as_str() != frozen.base_commit
            || member.result_commit.as_str() != frozen.result_commit
            || member.base.as_str() != frozen.base_snapshot
            || member.result.as_str() != frozen.result_snapshot
        {
            return Err(WaveError::Invalid(
                "conflict request member source changed".into(),
            ));
        }
    }

    Ok(CurrentConflictRequestBinding {
        request: request_ref.clone(),
        source: source_ref.clone(),
        plan: plan_ref,
        plan_payload,
    })
}
