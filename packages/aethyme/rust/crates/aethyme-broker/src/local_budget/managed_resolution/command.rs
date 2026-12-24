//! Rebuilding a command from its retained proof.

use super::*;

/// Reconstruct the full immutable identity from the retained proof before
/// classifying a caller's same-key reuse as a conflict. A malformed proof is
/// stale/unknown; it must never turn a corrupt binding into a fresh permit.
pub(super) fn command_from_proof(
    proof: &ReservationProofRow,
) -> Result<ManagedResolutionCommand, BudgetError> {
    validate_digest(&proof.request_object_sha256)?;
    validate_digest(&proof.source_object_sha256)?;
    validate_digest(&proof.input_manifest_sha256)?;
    validate_digest(&proof.trigger_sha256)?;
    if proof.reservation_attempt_limit != 1
        || proof.expected_version < 0
        || proof.created_ms < 0
        || proof.deadline_ms <= proof.created_ms
        || proof.deadline_ms.saturating_sub(proof.created_ms) > 86_400_000
    {
        return Err(BudgetError::Stale);
    }
    RecordId::parse(&proof.reservation).map_err(|_| BudgetError::Stale)?;
    RecordId::parse(&proof.authority_epoch).map_err(|_| BudgetError::Stale)?;
    RecordId::parse(&proof.project_policy).map_err(|_| BudgetError::Stale)?;
    RecordId::parse(&proof.objective_policy).map_err(|_| BudgetError::Stale)?;
    RecordId::parse(&proof.price_profile).map_err(|_| BudgetError::Stale)?;
    let client_key = OperationId::parse(&proof.client_key).map_err(|_| BudgetError::Stale)?;
    let wave = RecordId::parse(&proof.wave).map_err(|_| BudgetError::Stale)?;
    let request = resolution::RecordRef {
        id: RecordId::parse(&proof.request_record_id).map_err(|_| BudgetError::Stale)?,
        object: archive::parse_digest(&proof.request_object_sha256).ok_or(BudgetError::Stale)?,
    };
    let source = resolution::RecordRef {
        id: RecordId::parse(&proof.source_record_id).map_err(|_| BudgetError::Stale)?,
        object: archive::parse_digest(&proof.source_object_sha256).ok_or(BudgetError::Stale)?,
    };
    let envelope: Units = serde_json::from_slice(&proof.reserved_envelope)?;
    envelope.validate()?;
    if serde_json::to_vec(&envelope)? != proof.reserved_envelope {
        return Err(BudgetError::Stale);
    }
    let limits = resolution::DispatchLimits::from_canonical_ledger_value(&proof.dispatch_limits)?;
    limits.validate()?;
    Ok(ManagedResolutionCommand {
        wave,
        expected_version: proof.expected_version,
        request,
        source,
        client_key,
        envelope,
        limits,
        deadline_ms: proof.deadline_ms,
    })
}

pub(super) fn same_command_identity(
    left: &ManagedResolutionCommand,
    right: &ManagedResolutionCommand,
) -> bool {
    left.wave == right.wave
        && left.expected_version == right.expected_version
        && left.request == right.request
        && left.source == right.source
        && left.client_key == right.client_key
        && left.envelope == right.envelope
        && left.limits == right.limits
        && left.deadline_ms == right.deadline_ms
}

pub(super) fn proof_for_reservation(
    connection: &rusqlite::Connection,
    reservation: &RecordId,
) -> Result<ReservationProofRow, BudgetError> {
    Ok(connection.query_row(
        "SELECT reservation,target,issuer,authority_epoch,client_key,wave,
                expected_version,request_record_id,request_object_sha256,
                composition_source_record_id,composition_source_object_sha256,
                input_manifest_object_sha256,trigger_sha256,project_policy,
                objective_policy,price_profile,dispatch_limits,reserved_envelope,
                reservation_attempt_limit,deadline_ms,created_ms
         FROM local_resolution_reservation_proofs WHERE reservation=?1",
        [reservation.as_str()],
        |row| {
            Ok(ReservationProofRow {
                reservation: row.get(0)?,
                target: row.get(1)?,
                issuer: row.get(2)?,
                authority_epoch: row.get(3)?,
                client_key: row.get(4)?,
                wave: row.get(5)?,
                expected_version: row.get(6)?,
                request_record_id: row.get(7)?,
                request_object_sha256: row.get(8)?,
                source_record_id: row.get(9)?,
                source_object_sha256: row.get(10)?,
                input_manifest_sha256: row.get(11)?,
                trigger_sha256: row.get(12)?,
                project_policy: row.get(13)?,
                objective_policy: row.get(14)?,
                price_profile: row.get(15)?,
                dispatch_limits: row.get(16)?,
                reserved_envelope: row.get(17)?,
                reservation_attempt_limit: row.get(18)?,
                deadline_ms: row.get(19)?,
                created_ms: row.get(20)?,
            })
        },
    )?)
}
