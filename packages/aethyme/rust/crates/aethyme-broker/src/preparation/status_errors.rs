//! Invalid statuses and configuration.

use super::*;

/// An `Invalid` status for `error`, counting its cause once. The cause names
/// are a fixed list (`preparation_status_invalid_<cause>`): `config_error`
/// (the declaration does not load, parse or serialize), `invalid_input` (a
/// declared input is missing, a symlink, not a regular file, or changed while
/// it was read), `unreadable_input` (an input or state file failed to open or
/// read), `runtime_probe_failure` (a declared runtime executable cannot be
/// resolved) and `other`.
pub(super) fn invalid_status_for(session_id: i64, error: &PreparationError) -> PreparationStatus {
    let counter = match error {
        PreparationError::InvalidConfig { .. } => "preparation_status_invalid_config_error",
        PreparationError::InvalidInput { .. } => "preparation_status_invalid_invalid_input",
        PreparationError::Io { .. } => "preparation_status_invalid_unreadable_input",
        PreparationError::RuntimeProbe { .. } => "preparation_status_invalid_runtime_probe_failure",
        _ => "preparation_status_invalid_other",
    };
    crate::phase_telemetry::add(counter, std::time::Duration::ZERO);
    invalid_status(session_id, error.to_string())
}

pub(super) fn invalid_status(session_id: i64, reason: String) -> PreparationStatus {
    PreparationStatus {
        schema_version: PREPARATION_SCHEMA_VERSION,
        session_id,
        state: PreparationState::Invalid,
        expected_digest: None,
        recorded_digest: None,
        source_digest: None,
        recorded_source_digest: None,
        missing_outputs: Vec::new(),
        hook_required: true,
        reason,
        next_action: Some(format!(
            "fix {PREPARATION_CONFIG_RELPATH}, then run `aethyme broker submit prepare --session {session_id}`"
        )),
        // Fixing the declaration is a repository edit, not a preparation.
        authorized_by_policy: false,
        current_operation: None,
        waiting_on: None,
        shared_cache_background_measurement: None,
        package_store: None,
        runtimes: Vec::new(),
        retry_after_seconds: None,
    }
}

pub(super) fn invalid_config(reason: impl Into<String>) -> PreparationError {
    PreparationError::InvalidConfig {
        path: PREPARATION_CONFIG_RELPATH.into(),
        reason: reason.into(),
    }
}
