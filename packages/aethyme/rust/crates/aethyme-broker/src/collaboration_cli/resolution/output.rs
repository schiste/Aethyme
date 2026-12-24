//! Errors, output and request reading.

use super::*;

pub(super) fn error(error: resolution_api::ResolutionError) -> Failure {
    Failure::domain(error.code(), error.to_string())
}

pub(super) fn wave_error(error: local_wave::WaveError) -> Failure {
    use local_wave::WaveError;
    match error {
        WaveError::Target(error) => target_error(error),
        WaveError::Resolution(error) => super::error(*error),
        WaveError::ResolutionUnsupported => {
            Failure::domain("unsupported_profile", error.to_string())
        }
        WaveError::Io(error) => Failure::domain("io", error.to_string()),
        WaveError::Sqlite(error) => Failure::domain("sqlite", error.to_string()),
        WaveError::Stale | WaveError::Invalid(_) | WaveError::OutcomeUnknown => {
            Failure::domain("resolution_wave_refused", error.to_string())
        }
        _ => Failure::domain("failed", error.to_string()),
    }
}

pub(super) fn output(schema: &str, mut value: Value) -> Result<Output, Failure> {
    let object = value
        .as_object_mut()
        .ok_or_else(|| Failure::domain("state", "resolution output is not an object".into()))?;
    object.insert("schema".into(), json!(schema));
    object.insert("dispatches_agent".into(), json!(false));
    object.insert("grants_acceptance".into(), json!(false));
    let text = serde_json::to_string_pretty(&value)
        .map_err(|error| Failure::domain("state", error.to_string()))?;
    Ok((value, format!("{text}\n")))
}

pub(super) fn request(flags: &Flags<'_>) -> Result<RecordRef, Failure> {
    let id = RecordId::parse(flags.one("--request")?)
        .map_err(|error| Failure::usage(error.to_string()))?;
    let object = SourceSnapshotId::parse(flags.one("--object")?)
        .map_err(|error| Failure::usage(error.to_string()))?;
    Ok(RecordRef {
        id,
        object: ObjectDigest::of_snapshot(&object),
    })
}
