//! The status of a retained resolution.

use super::*;

pub(super) fn retained_status(
    store: &mut CollaborationStore,
    repo: &Path,
    owner: &ControllerOwner,
    command: &ManagedResolutionCommand,
    proof: &ReservationProofRow,
) -> Result<ManagedResolutionStatus, BudgetError> {
    validate_digest(&proof.request_object_sha256)?;
    validate_digest(&proof.source_object_sha256)?;
    validate_digest(&proof.input_manifest_sha256)?;
    validate_digest(&proof.trigger_sha256)?;
    if proof.target != owner.target()
        || proof.issuer != owner.issuer()
        || proof.client_key != command.client_key.as_str()
        || proof.reservation_attempt_limit != 1
        || proof.deadline_ms < 0
        || proof.created_ms < 0
    {
        return Err(BudgetError::Stale);
    }
    RecordId::parse(&proof.authority_epoch).map_err(|_| BudgetError::Stale)?;
    let reservation_id = RecordId::parse(&proof.reservation).map_err(|_| BudgetError::Stale)?;
    let request_ref = resolution::RecordRef {
        id: RecordId::parse(&proof.request_record_id).map_err(|_| BudgetError::Stale)?,
        object: archive::parse_digest(&proof.request_object_sha256).ok_or(BudgetError::Stale)?,
    };
    let source_ref = resolution::RecordRef {
        id: RecordId::parse(&proof.source_record_id).map_err(|_| BudgetError::Stale)?,
        object: archive::parse_digest(&proof.source_object_sha256).ok_or(BudgetError::Stale)?,
    };
    RecordId::parse(&proof.project_policy).map_err(|_| BudgetError::Stale)?;
    RecordId::parse(&proof.objective_policy).map_err(|_| BudgetError::Stale)?;
    RecordId::parse(&proof.price_profile).map_err(|_| BudgetError::Stale)?;
    let limits = resolution::DispatchLimits::from_canonical_ledger_value(&proof.dispatch_limits)?;
    let envelope: Units = serde_json::from_slice(&proof.reserved_envelope)?;
    envelope.validate()?;
    if limits != command.limits || envelope != command.envelope {
        return Err(BudgetError::Stale);
    }

    let binding =
        local_wave::read_retained_conflict_request_binding(store, repo, &request_ref, &source_ref)?;
    if binding.request != request_ref
        || binding.source != source_ref
        || binding.plan_payload.wave != proof.wave
    {
        return Err(BudgetError::Stale);
    }
    let revision =
        RecordId::parse(&binding.plan_payload.revision).map_err(|_| BudgetError::Stale)?;
    if revision.as_str() != binding.plan_payload.revision {
        return Err(BudgetError::Stale);
    }
    let wave = local_wave::load(
        store,
        &RecordId::parse(&proof.wave).map_err(|_| BudgetError::Stale)?,
    )?;
    if wave.id.as_str() != proof.wave
        || wave.spec.target != proof.target
        || wave.spec.issuer != proof.issuer
        || wave.spec.revision != revision.as_str()
        || wave.spec.selected != binding.plan_payload.selected
        || wave.spec.policy != binding.plan_payload.policy
        || wave.spec.prior_completion != binding.plan_payload.prior_completion
        || wave.resolution_request.as_ref() != Some(&request_ref)
        || wave.composition_source.as_ref() != Some(&source_ref)
    {
        return Err(BudgetError::Stale);
    }
    let roots = selected_roots(&binding.plan_payload.order)?;
    let mut root_statement = store.read_connection().prepare(
        "SELECT lineage_record_id FROM local_resolution_reservation_roots
         WHERE reservation=?1 ORDER BY lineage_record_id",
    )?;
    let root_rows = root_statement
        .query_map([reservation_id.as_str()], |row| row.get::<_, String>(0))?
        .collect::<Result<BTreeSet<_>, _>>()?;
    drop(root_statement);
    let stored_roots = root_rows
        .iter()
        .map(|root| RecordId::parse(root).map_err(|_| BudgetError::Stale))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if roots.is_empty() || stored_roots != roots {
        return Err(BudgetError::Stale);
    }

    let request = resolution::load_request(store, repo, &request_ref)?;
    if request.record() != &request_ref
        || !matches!(request.trigger(), Trigger::Conflict(conflicts) if !conflicts.is_empty())
        || conflict_trigger_digest(request.trigger())? != proof.trigger_sha256
    {
        return Err(BudgetError::Stale);
    }
    let (manifest_bytes, manifest) = resolution::build_input_manifest(store, &request, limits)?;
    if manifest.sha256 != proof.input_manifest_sha256
        || ObjectDigest::of(&manifest_bytes).hex() != proof.input_manifest_sha256
    {
        return Err(BudgetError::Stale);
    }
    let manifest_digest =
        archive::parse_digest(&proof.input_manifest_sha256).ok_or(BudgetError::Stale)?;
    let stored_manifest = archive::read_object_bounded(
        store,
        &manifest_digest,
        usize::try_from(limits.max_manifest_bytes).map_err(|_| BudgetError::Stale)?,
    )
    .map_err(|error| BudgetError::Invalid(format!("read retained input manifest: {error}")))?;
    if stored_manifest != manifest_bytes {
        return Err(BudgetError::Stale);
    }

    let reservation = load_retained_reservation(
        store.read_connection(),
        &reservation_id,
        proof,
        command,
        &revision,
    )?;
    let binding = load_retained_attempt_binding(
        store.read_connection(),
        &reservation_id,
        proof,
        command,
        &request,
    )?;
    let state = reservation.state;
    if !matches!(state, State::CompletionPending | State::ConsumptionUnknown)
        || reservation.attempts != 1
        || reservation.version < binding.reservation_version_at_dispatch
        || reservation.objective != wave.spec.objective_authorization
    {
        return Err(BudgetError::Stale);
    }
    Ok(ManagedResolutionStatus {
        reservation: reservation_id.as_str().into(),
        phase: state,
        reservation_attempt: 1,
        reservation_version: reservation.version,
        shared_attempt: binding.shared_attempt,
        async_state: binding.async_state,
        outcome: None,
    })
}
