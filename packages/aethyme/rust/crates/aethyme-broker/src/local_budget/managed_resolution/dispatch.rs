//! Acknowledging a dispatch under the current budget.

use super::*;

pub(super) fn parse_state(value: &str) -> Result<State, BudgetError> {
    serde_json::from_value(serde_json::Value::String(value.to_owned()))
        .map_err(|_| BudgetError::Stale)
}

pub(super) fn wall_clock_ms() -> Result<i64, BudgetError> {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| BudgetError::Stale)?
        .as_millis();
    i64::try_from(millis).map_err(|_| BudgetError::Stale)
}

// Keep each independently checked dispatch identity explicit at this boundary.
#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch_acknowledgement(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    authority_guard: &crate::local_authority::Guard,
    command: &ManagedResolutionCommand,
    wave: &Wave,
    request: &ResolutionRequest,
    trigger_sha256: &str,
    roots: &BTreeSet<RecordId>,
    permit: ResolutionDispatchPermit,
    adapter: AdapterAcknowledge,
) -> Result<(), BudgetError> {
    let now_ms = wall_clock_ms()?;
    if now_ms >= permit.deadline_ms
        || !authority_guard.covers_active(store, &permit.authority_epoch)
        || permit.owner_target != owner.target()
        || permit.owner_issuer != owner.issuer()
        || permit.authority_epoch != *owner.authority_epoch()
        || permit.wave != command.wave
        || permit.expected_version != command.expected_version
        || permit.request != command.request
        || permit.source != command.source
        || permit.manifest
            != ObjectDigest::of(
                &resolution::build_input_manifest(store, request, command.limits)?.0,
            )
        || permit.limits != command.limits
        || permit.deadline_ms != command.deadline_ms
        || &permit.roots != roots
    {
        return Err(BudgetError::Stale);
    }
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    guard(
        &transaction,
        owner,
        &wave.spec.revision,
        command.expected_version,
    )?;
    let validated = ValidatedConflict {
        command,
        wave,
        request,
        trigger_sha256,
        selected_roots: roots,
        input_manifest: permit.manifest,
        now_ms,
    };
    verify_current_wave(&transaction, owner, &validated)?;
    let proof = proof_for_reservation(&transaction, &permit.reservation)?;
    if proof.reservation != permit.reservation.as_str()
        || proof.target != owner.target()
        || proof.issuer != owner.issuer()
        || proof.authority_epoch != permit.authority_epoch.as_str()
        || proof.client_key != command.client_key.as_str()
        || proof.wave != command.wave.as_str()
        || proof.expected_version != command.expected_version
        || proof.request_record_id != command.request.id.as_str()
        || proof.request_object_sha256 != command.request.object.hex()
        || proof.source_record_id != command.source.id.as_str()
        || proof.source_object_sha256 != command.source.object.hex()
        || proof.input_manifest_sha256 != permit.manifest.hex()
        || proof.trigger_sha256 != trigger_sha256
        || proof.dispatch_limits != command.limits.canonical_ledger_value()
        || proof.reserved_envelope != serde_json::to_vec(&command.envelope)?
        || proof.deadline_ms != command.deadline_ms
    {
        return Err(BudgetError::Stale);
    }
    let reservation_id = permit.reservation.clone();
    let revision = RecordId::parse(&wave.spec.revision).map_err(|_| BudgetError::Stale)?;
    let reservation =
        load_retained_reservation(&transaction, &reservation_id, &proof, command, &revision)?;
    if reservation.state != State::CompletionPending
        || reservation.attempts != 1
        || reservation.version != permit.reservation_version
    {
        return Err(BudgetError::Stale);
    }
    let retained_binding =
        load_retained_attempt_binding(&transaction, &reservation_id, &proof, command, request)?;
    if retained_binding.binding_id != permit.binding_id.as_str()
        || retained_binding.attempt_id != permit.attempt_id
        || retained_binding.authority_epoch != permit.authority_epoch.as_str()
        || retained_binding.reservation_version_at_dispatch != permit.reservation_version
        || retained_binding.shared_attempt != permit.shared_attempt
        || retained_binding.async_token != permit.async_token.as_str()
        || retained_binding.async_state != "dispatching"
    {
        return Err(BudgetError::Stale);
    }
    let row_matches: bool = transaction.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM local_resolution_reservation_proofs p
             JOIN local_budget_reservations r ON r.reservation=p.reservation
             JOIN local_managed_resolution_attempt_bindings b
               ON b.reservation=p.reservation
             JOIN resolution_attempts a ON a.attempt_id=b.attempt_id
             WHERE p.reservation=?1 AND p.target=?2 AND p.issuer=?3
               AND p.authority_epoch=?4 AND p.client_key=?5
               AND p.wave=?6 AND p.expected_version=?7
               AND p.request_record_id=?8 AND p.request_object_sha256=?9
               AND p.composition_source_record_id=?10
               AND p.composition_source_object_sha256=?11
               AND p.input_manifest_object_sha256=?12
               AND p.trigger_sha256=?13 AND p.dispatch_limits=?14
               AND p.reserved_envelope=?15 AND p.deadline_ms=?16
               AND r.phase='completion_pending' AND r.attempts=1
               AND r.version=?17 AND b.binding_id=?18
               AND b.attempt_id=?19 AND b.authority_epoch=?4
               AND b.reservation_version=?17
               AND b.reservation_attempt_number=1
               AND b.shared_attempt_number=?20 AND b.route=?21
               AND a.resolver='local-managed-resolution'
               AND a.session_label IS NULL AND a.async_token=?22
               AND a.async_state='dispatching' AND a.outcome IS NULL
         )",
        params![
            permit.reservation.as_str(),
            owner.target(),
            owner.issuer(),
            permit.authority_epoch.as_str(),
            command.client_key.as_str(),
            command.wave.as_str(),
            command.expected_version,
            command.request.id.as_str(),
            command.request.object.hex(),
            command.source.id.as_str(),
            command.source.object.hex(),
            permit.manifest.hex(),
            trigger_sha256,
            command.limits.canonical_ledger_value(),
            serde_json::to_vec(&command.envelope)?,
            command.deadline_ms,
            permit.reservation_version,
            permit.binding_id.as_str(),
            permit.attempt_id,
            permit.shared_attempt,
            MANAGED_ROUTE,
            permit.async_token.as_str(),
        ],
        |row| row.get(0),
    )?;
    let mut roots_statement = transaction.prepare(
        "SELECT lineage_record_id FROM local_resolution_reservation_roots
             WHERE reservation=?1 ORDER BY lineage_record_id",
    )?;
    let stored_roots: BTreeSet<String> = roots_statement
        .query_map([permit.reservation.as_str()], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let expected_roots: BTreeSet<String> =
        roots.iter().map(|root| root.as_str().to_owned()).collect();
    if !row_matches || stored_roots != expected_roots {
        return Err(BudgetError::Stale);
    }
    drop(roots_statement);
    revalidate_current_budget(&transaction, owner, wave, &proof, &reservation_id)?;
    if wall_clock_ms()? >= permit.deadline_ms {
        return Err(BudgetError::Stale);
    }
    adapter(&permit)?;
    transaction.commit()?;
    Ok(())
}

fn revalidate_current_budget(
    transaction: &rusqlite::Transaction<'_>,
    owner: &ControllerOwner,
    wave: &Wave,
    proof: &ReservationProofRow,
    reservation: &RecordId,
) -> Result<(), BudgetError> {
    reject_overrun(transaction)?;
    let (project_id, project_policy) = project(transaction, owner.issuer())?;
    let (objective_id, objective_cap) = objective(
        transaction,
        owner.issuer(),
        &wave.spec.objective_authorization,
        &project_id,
    )?;
    if project_id.as_str() != proof.project_policy
        || objective_id.as_str() != proof.objective_policy
        || project_policy.price_profile != proof.price_profile
    {
        return Err(BudgetError::Stale);
    }

    let roots = rows(
        transaction,
        "SELECT reservation FROM local_budget_reservations WHERE parent IS NULL",
        &[],
    )?;
    if roots.len() > project_policy.max_root_reservations {
        return Err(BudgetError::Capacity("ledger bound"));
    }
    if !sum(roots.iter().map(charge))?.within(project_policy.cap) {
        return Err(BudgetError::Capacity("project"));
    }
    if !sum(roots
        .iter()
        .filter(|root| root.spec.objective == wave.spec.objective_authorization)
        .map(charge))?
    .within(objective_cap)
    {
        return Err(BudgetError::Capacity("objective"));
    }
    if !sum(roots
        .iter()
        .filter(|root| !root.spec.request.kind.recovery())
        .map(charge))?
    .within(
        project_policy
            .cap
            .subtract(project_policy.recovery_headroom)?,
    ) {
        return Err(BudgetError::Capacity("recovery headroom"));
    }
    if children(transaction, reservation)?
        .iter()
        .any(|child| child.state.held())
    {
        return Err(BudgetError::Pending);
    }
    Ok(())
}
