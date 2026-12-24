//! Loading retained reservations and attempt bindings.

use super::*;

pub(super) struct RetainedAttemptBinding {
    pub(super) binding_id: String,
    pub(super) attempt_id: i64,
    pub(super) authority_epoch: String,
    pub(super) reservation_version_at_dispatch: i64,
    pub(super) shared_attempt: u32,
    pub(super) async_token: String,
    pub(super) async_state: String,
}

pub(super) struct RetainedReservation {
    pub(super) objective: String,
    pub(super) state: State,
    pub(super) attempts: u32,
    pub(super) version: i64,
}

type RetainedReservationRow = (
    Vec<u8>,
    String,
    u32,
    i64,
    String,
    Option<String>,
    String,
    String,
    String,
    String,
    Vec<u8>,
    Option<String>,
);

pub(super) fn load_retained_reservation(
    connection: &rusqlite::Connection,
    reservation: &RecordId,
    proof: &ReservationProofRow,
    command: &ManagedResolutionCommand,
    revision: &RecordId,
) -> Result<RetainedReservation, BudgetError> {
    let row: RetainedReservationRow = connection.query_row(
        "SELECT body,phase,attempts,version,root,parent,target,revision,wave,nonce,spent,receipt
         FROM local_budget_reservations WHERE reservation=?1",
        [reservation.as_str()],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
                row.get(11)?,
            ))
        },
    )?;
    let spec: ReservationSpec = decode(reservation.as_str(), &row.0)?;
    let encoded = super::super::record(&spec)?;
    let spent: Units = serde_json::from_slice(&row.10)?;
    spent.validate()?;
    let state = parse_state(&row.1)?;
    let expected_nonce = reservation_nonce_for(&proof.target, &proof.issuer, &command.client_key);
    RecordId::parse(&spec.objective).map_err(|_| BudgetError::Stale)?;
    if &encoded.id() != reservation
        || spec.issuer != proof.issuer
        || spec.target != proof.target
        || spec.revision != revision.as_str()
        || spec.wave != command.wave.as_str()
        || spec.project_policy != proof.project_policy
        || spec.objective_policy != proof.objective_policy
        || spec.parent.is_some()
        || spec.request.kind != WorkKind::Resolution
        || spec.request.nonce != expected_nonce
        || spec.request.recipe != command.request.id.as_str()
        || spec.request.units != command.envelope
        || spec.request.max_attempts != 1
        || spec.request.deadline_ms != command.deadline_ms
        || row.2 != 1
        || row.3 < 1
        || row.4 != reservation.as_str()
        || row.5.is_some()
        || row.6 != proof.target
        || row.7 != revision.as_str()
        || row.8 != command.wave.as_str()
        || row.9 != expected_nonce
        || !spent.zero()
        || row.11.is_some()
    {
        return Err(BudgetError::Stale);
    }
    Ok(RetainedReservation {
        objective: spec.objective,
        state,
        attempts: row.2,
        version: row.3,
    })
}

pub(super) fn load_retained_attempt_binding(
    connection: &rusqlite::Connection,
    reservation: &RecordId,
    proof: &ReservationProofRow,
    command: &ManagedResolutionCommand,
    request: &ResolutionRequest,
) -> Result<RetainedAttemptBinding, BudgetError> {
    let row: (String, i64, String, i64, u32, u32, String, i64) = connection.query_row(
        "SELECT binding_id,attempt_id,authority_epoch,reservation_version,
                shared_attempt_number,reservation_attempt_number,route,created_ms
         FROM local_managed_resolution_attempt_bindings WHERE reservation=?1",
        [reservation.as_str()],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ))
        },
    )?;
    let expected_binding = binding_id(reservation, row.1);
    let (decision_key, decision_kind, decision_members, decision_paths) =
        request.managed_decision_fields();
    let attempt_matches: bool = connection.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM resolution_attempts
             WHERE attempt_id=?1 AND decision_key=?2 AND kind=?3
               AND members=?4 AND paths=?5 AND request_record_id=?6
               AND resolver='local-managed-resolution' AND outcome IS NULL
               AND request_sha256=?7 AND input_sha256=?8
               AND input_manifest_sha256=?9 AND client_key=?10
               AND dispatch_limits=?11 AND async_state IN ('dispatching','outcome_unknown')
               AND session_label IS NULL AND response_sha256 IS NULL
               AND attempt_number=?12
         )",
        params![
            row.1,
            decision_key,
            decision_kind,
            decision_members,
            decision_paths,
            command.request.id.as_str(),
            command.request.object.hex(),
            resolution::resolution_input_digest(request, &command.request.object),
            proof.input_manifest_sha256,
            command.client_key.as_str(),
            command.limits.canonical_ledger_value(),
            row.4,
        ],
        |row| row.get(0),
    )?;
    if !attempt_matches {
        return Err(BudgetError::Stale);
    }
    let async_state: String = connection.query_row(
        "SELECT async_state FROM resolution_attempts WHERE attempt_id=?1",
        [row.1],
        |row| row.get(0),
    )?;
    let async_token: String = connection.query_row(
        "SELECT async_token FROM resolution_attempts WHERE attempt_id=?1",
        [row.1],
        |row| row.get(0),
    )?;
    OperationId::parse(&async_token).map_err(|_| BudgetError::Stale)?;
    if row.0 != expected_binding.as_str()
        || row.2 != proof.authority_epoch
        || row.3 != 1
        || row.4 == 0
        || row.5 != 1
        || row.6 != MANAGED_ROUTE
        || row.7 != proof.created_ms
    {
        return Err(BudgetError::Stale);
    }
    Ok(RetainedAttemptBinding {
        binding_id: row.0,
        attempt_id: row.1,
        authority_epoch: row.2,
        reservation_version_at_dispatch: row.3,
        shared_attempt: row.4,
        async_token,
        async_state,
    })
}
