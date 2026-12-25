//! Validating the command and limits of a specification.

use super::*;

pub(super) fn command(value: &CommandSpec) -> Result<(), SnapshotError> {
    if !value.program.starts_with('/')
        || !text(&value.program)
        || value.program.split('/').any(|v| v == ".." || v == ".")
        || value.arguments.len() > 256
        || value.arguments.iter().any(|v| !text(v))
        || value.environment.len() > 64
        || value.environment.iter().any(|(key, val)| {
            key.is_empty()
                || key.len() > 128
                || !key
                    .bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
                || !text(val)
        })
    {
        return Err(SnapshotError::Invalid("command or environment".into()));
    }
    Ok(())
}

pub(super) fn limits(value: ResourceLimits) -> Result<(), SnapshotError> {
    if value.timeout_ms == 0
        || value.timeout_ms > 3_600_000
        || value.memory_bytes < 16 * 1024 * 1024
        || value.memory_bytes > 8 * 1024 * 1024 * 1024
        || value.output_bytes == 0
        || value.output_bytes > MAX_INPUT_BYTES
        || value.pids == 0
        || value.pids > 512
    {
        return Err(SnapshotError::Invalid("resource limits".into()));
    }
    Ok(())
}

pub(super) fn record(target: &RecordId, spec: &ExecutionSpec) -> Result<Record, SnapshotError> {
    Record::decode(&serde_json::to_vec(&serde_json::json!({"schema":SCHEMA_NAME,"target_revision":target.as_str(),"spec":spec}))?, &[&SCHEMA])
        .map_err(|e| SnapshotError::Invalid(e.to_string()))
}
