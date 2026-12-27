//! Integers, digests and refusals of managed storage.

use super::*;

pub(super) fn managed_storage_i64(field: &str, value: u64) -> Result<i64, HostResourceError> {
    i64::try_from(value).map_err(|_| {
        HostResourceError::InvalidRequest(format!(
            "managed storage {field} exceeds SQLite signed integer range"
        ))
    })
}

pub(super) fn managed_storage_policy_digest(
    policy: &ManagedStoragePolicy,
) -> Result<String, HostResourceError> {
    let bytes = serde_json::to_vec(policy)
        .map_err(|error| HostResourceError::InvalidRequest(error.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub(super) fn managed_storage_claim_digest(
    request: &ManagedStorageClaimRequest,
) -> Result<String, HostResourceError> {
    let bytes = serde_json::to_vec(request)
        .map_err(|error| HostResourceError::InvalidRequest(error.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// How a refused host resource request reads: named by the kinds it asked for.
pub(super) fn conflict_display(
    code: &str,
    message: &str,
    conflicts: &[HostResourceConflict],
) -> String {
    crate::lease_wording::host_resource_conflict(
        code,
        message,
        conflicts.iter().map(|conflict| conflict.kind.as_str()),
    )
}
