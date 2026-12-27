//! Validating a resource request.

use super::*;

pub(super) fn validate_request(request: &HostResourceRequest) -> Result<(), HostResourceError> {
    if request.schema_version != HOST_RESOURCE_REQUEST_SCHEMA_VERSION {
        return Err(HostResourceError::InvalidRequest(format!(
            "schema_version must be {HOST_RESOURCE_REQUEST_SCHEMA_VERSION}"
        )));
    }
    for (field, value) in [
        ("request_id", &request.request_id),
        ("repository", &request.repository),
        ("worktree_fingerprint", &request.worktree_fingerprint),
        ("run_id", &request.run_id),
    ] {
        validate_identifier(field, value)?;
    }
    validate_ttl(request.ttl_seconds)?;
    if request.resources.is_empty() {
        return Err(HostResourceError::InvalidRequest(
            "resources must not be empty".into(),
        ));
    }
    let mut keys = BTreeSet::new();
    let mut env_keys = BTreeSet::new();
    for requirement in &request.resources {
        validate_identifier("resource key", &requirement.key)?;
        if !keys.insert(requirement.key.clone()) {
            return Err(HostResourceError::InvalidRequest(format!(
                "duplicate resource key {:?}",
                requirement.key
            )));
        }
        if !env_keys.insert(resource_environment_key(&requirement.key)) {
            return Err(HostResourceError::InvalidRequest(
                "resource keys collide after environment normalization".into(),
            ));
        }
        match &requirement.resource {
            HostResourceKind::Namespace { prefix } => {
                validate_identifier("namespace prefix", prefix)?
            }
            HostResourceKind::TcpPort { start, end } if *start == 0 || start > end => {
                return Err(HostResourceError::InvalidRequest(
                    "tcp_port needs a non-zero inclusive start..end range".into(),
                ));
            }
            HostResourceKind::TcpPort { .. } => {}
            HostResourceKind::Capacity {
                pool, units, limit, ..
            } => {
                validate_identifier("capacity pool", pool)?;
                if *units == 0 || *limit == 0 || units > limit {
                    return Err(HostResourceError::InvalidRequest(
                        "capacity needs 0 < units <= limit".into(),
                    ));
                }
            }
            HostResourceKind::ExclusiveKey { name } => validate_identifier("exclusive key", name)?,
        }
    }
    Ok(())
}

fn validate_identifier(field: &str, value: &str) -> Result<(), HostResourceError> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(HostResourceError::InvalidRequest(format!(
            "{field} must be 1..=256 printable characters"
        )));
    }
    Ok(())
}

pub(super) fn validate_ttl(ttl: u64) -> Result<(), HostResourceError> {
    if !(MIN_TTL_SECONDS..=MAX_TTL_SECONDS).contains(&ttl) {
        return Err(HostResourceError::InvalidRequest(format!(
            "ttl_seconds must be {MIN_TTL_SECONDS}..={MAX_TTL_SECONDS}"
        )));
    }
    Ok(())
}

pub(super) fn request_digest(request: &HostResourceRequest) -> Result<String, HostResourceError> {
    let bytes = serde_json::to_vec(request)
        .map_err(|e| HostResourceError::InvalidRequest(e.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
