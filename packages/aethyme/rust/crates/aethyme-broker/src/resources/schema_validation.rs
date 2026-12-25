//! Validating the store and naming its path.

use super::*;

pub(super) fn validate_schema(conn: &Connection) -> Result<u32, HostResourceError> {
    let version = store_schema_version(conn)?;
    match version {
        1 => Ok(version),
        HOST_RESOURCE_STORE_SCHEMA_VERSION => {
            for object in [
                "resource_supervised_capacity_holds",
                "resource_supervised_hold_capacity_insert",
                "resource_supervised_hold_capacity_delete",
                "resource_supervised_hold_capacity_update",
                "resource_supervised_hold_lease_release",
                "resource_supervised_hold_lease_delete",
            ] {
                let exists: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)",
                    [object],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(HostResourceError::InvalidRequest(format!(
                        "host schema {version} is missing {object}"
                    )));
                }
            }
            Ok(version)
        }
        _ => Err(HostResourceError::InvalidRequest(format!(
            "unsupported host schema {version}"
        ))),
    }
}

pub fn default_host_resource_db_path() -> Result<PathBuf, HostResourceError> {
    crate::host_state::default_host_state_dir()
        .map(|directory| directory.join("host-resources.db"))
        .ok_or(HostResourceError::StateDirectoryUnavailable)
}

pub fn resource_environment_key(key: &str) -> String {
    let suffix = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    format!("AETHYME_RESOURCE_{suffix}")
}

/// Validate a gate's declarative resource profile without opening host state.
pub fn validate_host_resource_requirements(
    resources: &[HostResourceRequirement],
    ttl_seconds: u64,
) -> Result<(), HostResourceError> {
    if resources.is_empty() {
        validate_ttl(ttl_seconds)?;
        return Ok(());
    }
    validate_request(&HostResourceRequest {
        schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: "gate-validation".into(),
        repository: "gate-validation".into(),
        worktree_fingerprint: "gate-validation".into(),
        run_id: "gate-validation".into(),
        ttl_seconds,
        holder_pid: None,
        resources: resources.to_vec(),
    })
}
