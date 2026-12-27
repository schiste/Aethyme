//! Digests of proofs and names of retirement archives.

use super::*;

pub(super) fn recovery_root_proofs_sha256(proofs: &[RecoveryRootProof]) -> Result<String, String> {
    let bytes = serde_json::to_vec(proofs)
        .map_err(|error| format!("cannot encode recovery root proof: {error}"))?;
    Ok(sha256_hex(&bytes))
}

pub(super) fn delivery_targets_sha256(targets: &[String]) -> Result<String, String> {
    let bytes = serde_json::to_vec(targets)
        .map_err(|error| format!("cannot encode delivery roots: {error}"))?;
    Ok(sha256_hex(&bytes))
}

pub(super) fn is_retirement_archive_schema(schema_version: u32) -> bool {
    matches!(
        schema_version,
        RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
            | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
    )
}

pub(super) fn pinned_retirement_archive_name(
    session_id: i64,
    head: &str,
    retirement_digest: &str,
) -> Result<String, String> {
    if session_id <= 0 || !valid_git_object_id(head) || !valid_sha256(retirement_digest) {
        return Err("cannot name a schema v6 archive from an invalid identity".into());
    }
    Ok(format!(
        "{session_id}-{}-retirement-v6-{retirement_digest}",
        &head[..12]
    ))
}
