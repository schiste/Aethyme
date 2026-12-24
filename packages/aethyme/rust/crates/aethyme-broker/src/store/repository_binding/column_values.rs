//! Digest checks and root source column values.

use super::*;

pub(super) fn validate_hex_digest(value: &str, field: &str) -> Result<(), BrokerError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(invalid_binding(format!(
            "{field} must be lowercase SHA-256"
        )));
    }
    Ok(())
}

pub(super) fn root_source_db_value(source: WorktreeRootSource) -> &'static str {
    match source {
        WorktreeRootSource::HostState => "host_state",
        WorktreeRootSource::RepositoryConfig => "repository_config",
        WorktreeRootSource::EnvironmentOverride => "environment_override",
        WorktreeRootSource::LibraryOverride => "library_override",
        WorktreeRootSource::RepositoryFallback => "repository_fallback",
    }
}

pub(super) fn parse_root_source(value: &str) -> Result<WorktreeRootSource, BrokerError> {
    match value {
        "host_state" => Ok(WorktreeRootSource::HostState),
        "repository_config" => Ok(WorktreeRootSource::RepositoryConfig),
        "environment_override" => Ok(WorktreeRootSource::EnvironmentOverride),
        "library_override" => Ok(WorktreeRootSource::LibraryOverride),
        "repository_fallback" => Ok(WorktreeRootSource::RepositoryFallback),
        _ => Err(invalid_binding(format!("unknown root source {value:?}"))),
    }
}

pub(super) fn current_path_encoding() -> &'static str {
    #[cfg(unix)]
    {
        "unix_bytes"
    }
    #[cfg(windows)]
    {
        "windows_utf16le"
    }
    #[cfg(not(any(unix, windows)))]
    {
        "utf8"
    }
}
