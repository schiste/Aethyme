//! Loading managed-storage rows.

use super::*;

pub(super) fn managed_storage_refusal(code: &str, message: &str) -> HostResourceError {
    HostResourceError::Conflict {
        code: code.to_owned(),
        message: message.to_owned(),
        conflicts: Vec::new(),
    }
}

#[derive(Debug, Clone)]
pub(super) struct ManagedStoragePolicyRow {
    pub(in super::super) policy: ManagedStoragePolicy,
    pub(in super::super) policy_digest: String,
}

pub(super) fn load_managed_storage_policy(
    conn: &Connection,
    repository: &str,
    filesystem_id: &str,
) -> Result<Option<ManagedStoragePolicyRow>, HostResourceError> {
    conn.query_row(
        "SELECT repository,filesystem_id,managed_cap_bytes,free_reserve_bytes,policy_digest
         FROM managed_storage_policies WHERE repository=?1 AND filesystem_id=?2",
        params![repository, filesystem_id],
        |row| {
            let cap: i64 = row.get(2)?;
            let reserve: i64 = row.get(3)?;
            Ok(ManagedStoragePolicyRow {
                policy: ManagedStoragePolicy {
                    repository: row.get(0)?,
                    filesystem_id: row.get(1)?,
                    managed_cap_bytes: sql_u64(cap)?,
                    free_reserve_bytes: sql_u64(reserve)?,
                },
                policy_digest: row.get(4)?,
            })
        },
    )
    .optional()
    .map_err(HostResourceError::from)
}

pub(super) fn load_managed_storage_claim(
    conn: &Connection,
    repository: &str,
    filesystem_id: &str,
    claim_id: &str,
) -> Result<Option<ManagedStorageClaim>, HostResourceError> {
    conn.query_row(
        "SELECT repository,filesystem_id,claim_id,materialization,root_identity,
                state,requested_bytes,measured_bytes,request_digest,policy_digest,
                policy_cap_bytes,policy_free_reserve_bytes,created_at,updated_at
         FROM managed_storage_claims
         WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
        params![repository, filesystem_id, claim_id],
        |row| {
            let state_text: String = row.get(5)?;
            let measured: Option<i64> = row.get(7)?;
            Ok(ManagedStorageClaim {
                request: ManagedStorageClaimRequest {
                    repository: row.get(0)?,
                    filesystem_id: row.get(1)?,
                    claim_id: row.get(2)?,
                    materialization: row.get(3)?,
                    root_identity: row.get(4)?,
                    reserved_bytes: sql_u64(row.get(6)?)?,
                },
                policy: ManagedStoragePolicy {
                    repository: row.get(0)?,
                    filesystem_id: row.get(1)?,
                    managed_cap_bytes: sql_u64(row.get(10)?)?,
                    free_reserve_bytes: sql_u64(row.get(11)?)?,
                },
                state: ManagedStorageClaimState::parse(&state_text).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        5,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?,
                policy_digest: row.get(9)?,
                request_digest: row.get(8)?,
                measured_bytes: measured.map(sql_u64).transpose()?,
                created_at: row.get(12)?,
                updated_at: row.get(13)?,
            })
        },
    )
    .optional()
    .map_err(HostResourceError::from)
}

pub(super) fn load_managed_storage_lineage(
    conn: &Connection,
    repository: &str,
    filesystem_id: &str,
    claim_id: &str,
) -> Result<Option<ManagedStorageLineage>, HostResourceError> {
    conn.query_row(
        "SELECT predecessor_claim_id,baseline_bytes,root_instance_id,superseded_by_claim_id
         FROM managed_storage_claim_lineage
         WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
        params![repository, filesystem_id, claim_id],
        |row| {
            let baseline: i64 = row.get(1)?;
            Ok(ManagedStorageLineage {
                predecessor_claim_id: row.get(0)?,
                baseline_bytes: sql_u64(baseline)?,
                root_instance_id: row.get(2)?,
                superseded_by_claim_id: row.get(3)?,
            })
        },
    )
    .optional()
    .map_err(HostResourceError::from)
}
