//! Beginning a managed resolution.

use super::*;

/// Resolve an existing key before checking current ownership or policy. New
/// commands validate the exact archived conflict and hold archive, response,
/// and active-authority barriers through admission and private acknowledgement.
pub(in super::super) fn begin(
    store: &mut CollaborationStore,
    repo: &Path,
    owner: &ControllerOwner,
    command: &ManagedResolutionCommand,
) -> Result<ManagedResolutionOutcome, BudgetError> {
    let initial_now_ms = wall_clock_ms()?;
    let _archive_guard = collaboration_gc::archive_use(store)
        .map_err(|error| BudgetError::Invalid(format!("archive use: {error}")))?;
    let _response_guard = crate::collaboration_sensitive::response_use(store)?;

    if let Some(outcome) = existing_key_status(store, repo, owner, command)? {
        return Ok(outcome);
    }

    let authority_guard = local_target::authorize(store, owner)?;
    let binding = local_wave::current_conflict_request_binding(
        store,
        repo,
        owner,
        &command.wave,
        command.expected_version,
        &command.request,
    )?;
    if binding.request != command.request || binding.source != command.source {
        return Err(BudgetError::Immutable);
    }
    let wave = local_wave::load(store, &command.wave)?;
    let request = resolution::load_request(store, repo, &command.request)?;
    let trigger_sha256 = conflict_trigger_digest(request.trigger())?;
    let selected_roots = selected_roots(&binding.plan_payload.order)?;
    if selected_roots.is_empty()
        || request.record() != &command.request
        || !matches!(request.trigger(), Trigger::Conflict(conflicts) if !conflicts.is_empty())
        || binding.plan_payload.wave != wave.id.as_str()
        || binding.plan_payload.revision != wave.spec.revision
        || binding.plan_payload.selected != wave.spec.selected
    {
        return Err(BudgetError::Stale);
    }
    command.envelope.validate()?;
    command.limits.validate()?;
    if initial_now_ms >= command.deadline_ms
        || command.deadline_ms.saturating_sub(initial_now_ms) > 86_400_000
        || command.envelope.zero()
    {
        return Err(BudgetError::Invalid("managed resolution bounds".into()));
    }
    let (manifest_bytes, input_manifest) =
        resolution::build_input_manifest(store, &request, command.limits)?;
    let manifest_object = ObjectDigest::of(&manifest_bytes);
    if input_manifest.sha256 != manifest_object.hex() {
        return Err(BudgetError::Stale);
    }

    let Some(adapter) = registered_adapter() else {
        return Ok(ManagedResolutionOutcome::AdapterUnavailable);
    };

    let now_ms = wall_clock_ms()?;
    if now_ms >= command.deadline_ms || command.deadline_ms.saturating_sub(now_ms) > 86_400_000 {
        return Err(BudgetError::Invalid("managed resolution deadline".into()));
    }
    let stored_manifest = archive::put_object(store, &manifest_bytes)
        .map_err(|error| BudgetError::Invalid(format!("archive object: {error}")))?;
    if stored_manifest != manifest_object {
        return Err(BudgetError::Stale);
    }
    let validated = ValidatedConflict {
        command,
        wave: &wave,
        request: &request,
        trigger_sha256: &trigger_sha256,
        selected_roots: &selected_roots,
        input_manifest: manifest_object,
        now_ms,
    };
    let permit = match admit_new(store, owner, validated) {
        Ok(permit) => permit,
        Err(BudgetError::Stale) => {
            if let Some(outcome) = existing_key_status(store, repo, owner, command)? {
                return Ok(outcome);
            }
            return Err(BudgetError::Stale);
        }
        Err(error) => return Err(error),
    };
    #[cfg(test)]
    if let Some(mutation) = TEST_AFTER_ADMISSION.with(Cell::get) {
        mutation(store);
    }
    dispatch_acknowledgement(
        store,
        owner,
        &authority_guard,
        command,
        &wave,
        &request,
        &trigger_sha256,
        &selected_roots,
        permit,
        adapter,
    )?;
    let status = existing_key_status(store, repo, owner, command)?
        .and_then(|outcome| match outcome {
            ManagedResolutionOutcome::StatusOnly(status) => Some(status),
            _ => None,
        })
        .ok_or(BudgetError::Stale)?;
    Ok(ManagedResolutionOutcome::DispatchAcknowledged(status))
}
