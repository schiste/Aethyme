//! Validating managed-storage requests.

use super::*;

pub(super) fn validate_managed_storage_identifier(
    field: &str,
    value: &str,
) -> Result<(), HostResourceError> {
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err(HostResourceError::InvalidRequest(format!(
            "managed storage {field} must be 1-512 non-control characters"
        )));
    }
    Ok(())
}

pub(super) fn validate_managed_storage_policy(
    policy: &ManagedStoragePolicy,
) -> Result<(), HostResourceError> {
    validate_managed_storage_identifier("repository", &policy.repository)?;
    validate_managed_storage_identifier("filesystem_id", &policy.filesystem_id)?;
    managed_storage_i64("managed_cap_bytes", policy.managed_cap_bytes)?;
    managed_storage_i64("free_reserve_bytes", policy.free_reserve_bytes)?;
    Ok(())
}

pub(super) fn validate_managed_storage_claim_request(
    request: &ManagedStorageClaimRequest,
) -> Result<(), HostResourceError> {
    validate_managed_storage_identifier("repository", &request.repository)?;
    validate_managed_storage_identifier("filesystem_id", &request.filesystem_id)?;
    validate_managed_storage_identifier("claim_id", &request.claim_id)?;
    validate_managed_storage_identifier("materialization", &request.materialization)?;
    validate_managed_storage_identifier("root_identity", &request.root_identity)?;
    if request.reserved_bytes == 0 {
        return Err(HostResourceError::InvalidRequest(
            "managed storage reservation must be greater than zero".into(),
        ));
    }
    managed_storage_i64("reserved_bytes", request.reserved_bytes)?;
    Ok(())
}
