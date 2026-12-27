//! What an existing command key already holds.

use super::*;

pub(super) struct ReservationProofRow {
    pub(super) reservation: String,
    pub(super) target: String,
    pub(super) issuer: String,
    pub(super) authority_epoch: String,
    pub(super) client_key: String,
    pub(super) wave: String,
    pub(super) expected_version: i64,
    pub(super) request_record_id: String,
    pub(super) request_object_sha256: String,
    pub(super) source_record_id: String,
    pub(super) source_object_sha256: String,
    pub(super) input_manifest_sha256: String,
    pub(super) trigger_sha256: String,
    pub(super) project_policy: String,
    pub(super) objective_policy: String,
    pub(super) price_profile: String,
    pub(super) dispatch_limits: String,
    pub(super) reserved_envelope: Vec<u8>,
    pub(super) reservation_attempt_limit: u32,
    pub(super) deadline_ms: i64,
    pub(super) created_ms: i64,
}

pub(super) fn existing_key_status(
    store: &mut CollaborationStore,
    repo: &Path,
    owner: &ControllerOwner,
    command: &ManagedResolutionCommand,
) -> Result<Option<ManagedResolutionOutcome>, BudgetError> {
    let proof_row = store
        .read_connection()
        .query_row(
            "SELECT reservation,target,issuer,authority_epoch,client_key,wave,
                    expected_version,request_record_id,request_object_sha256,
                    composition_source_record_id,composition_source_object_sha256,
                    input_manifest_object_sha256,trigger_sha256,project_policy,
                    objective_policy,price_profile,dispatch_limits,reserved_envelope,
                    reservation_attempt_limit,deadline_ms,created_ms
             FROM local_resolution_reservation_proofs
             WHERE target=?1 AND issuer=?2 AND client_key=?3",
            params![owner.target(), owner.issuer(), command.client_key.as_str()],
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
        )
        .optional();
    let proof = match proof_row {
        Ok(Some(proof)) => proof,
        Ok(None) => {
            return if orphaned_managed_key(store, owner, &command.client_key)? {
                Ok(Some(ManagedResolutionOutcome::StaleUnknown))
            } else {
                Ok(None)
            };
        }
        Err(error) if corrupt_row_encoding(&error) => {
            return Ok(Some(ManagedResolutionOutcome::StaleUnknown));
        }
        Err(error) => return Err(error.into()),
    };
    let retained_command = match command_from_proof(&proof) {
        Ok(command) => command,
        Err(_) => return Ok(Some(ManagedResolutionOutcome::StaleUnknown)),
    };
    let status = match retained_status(store, repo, owner, &retained_command, &proof) {
        Ok(status) => status,
        Err(_) => return Ok(Some(ManagedResolutionOutcome::StaleUnknown)),
    };
    if !same_command_identity(command, &retained_command) {
        return Err(BudgetError::Immutable);
    }
    Ok(Some(ManagedResolutionOutcome::StatusOnly(status)))
}

fn orphaned_managed_key(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    key: &OperationId,
) -> Result<bool, BudgetError> {
    let nonce = reservation_nonce_for(owner.target(), owner.issuer(), key);
    Ok(store.read_connection().query_row(
        "SELECT EXISTS(
             SELECT 1 FROM local_budget_reservations WHERE nonce=?1
         ) OR EXISTS(
             SELECT 1 FROM resolution_attempts a
             JOIN local_waves w
               ON w.resolution_request_record_id=a.request_record_id
              AND w.resolution_request_object=a.request_sha256
             WHERE a.client_key=?2 AND a.resolver='local-managed-resolution'
               AND w.target=?3
         )",
        params![nonce, key.as_str(), owner.target()],
        |row| row.get(0),
    )?)
}

fn corrupt_row_encoding(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::FromSqlConversionFailure(..)
            | rusqlite::Error::IntegralValueOutOfRange(..)
            | rusqlite::Error::InvalidColumnType(..)
    )
}
