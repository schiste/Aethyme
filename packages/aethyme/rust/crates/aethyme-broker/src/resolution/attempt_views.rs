//! Reading the state of an attempt.

use super::*;

/// Return the durable state of an attempt, scoped to the session that began it.
pub fn attempt_status(
    store: &CollaborationStore,
    token: &str,
    session_label: &str,
) -> Result<ResolutionAttemptStatus, ResolutionError> {
    attempt_status_from_connection(store.read_connection(), token, session_label)
}

/// Read an attempt from a lifecycle snapshot without opening a writer,
/// applying migrations, or creating collaboration state.
pub(crate) fn attempt_status_from_connection(
    connection: &rusqlite::Connection,
    token: &str,
    session_label: &str,
) -> Result<ResolutionAttemptStatus, ResolutionError> {
    validate_attempt_binding(token, "attempt token")?;
    validate_attempt_binding(session_label, "session label")?;
    let actual: Option<String> = connection
        .query_row(
            "SELECT value FROM meta WHERE key='schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let actual = actual
        .and_then(|version| version.parse::<i64>().ok())
        .unwrap_or_default();
    if actual < ASYNC_ATTEMPT_SCHEMA_VERSION {
        return Err(ResolutionError::UnsupportedSchema {
            required: ASYNC_ATTEMPT_SCHEMA_VERSION,
            actual,
        });
    }
    attempt_status_conn(connection, token, session_label)
}

/// Rebuild a packet only while the durable attempt remains exported. This
/// recovers a caller that crashed before dispatch while preventing a request
/// from being reissued after dispatch intent was recorded.
pub fn exported_attempt_packet(
    store: &mut CollaborationStore,
    repo: &Path,
    token: &str,
    session_label: &str,
) -> Result<(ResolutionRequest, ResolutionInputManifest), ResolutionError> {
    let status = attempt_status(store, token, session_label)?;
    if status.state != ResolutionAttemptState::Exported {
        return Err(invalid("attempt is no longer exportable"));
    }
    let request = load_request_bounded(
        store,
        repo,
        &status.request,
        request_record_limit(status.limits)?,
    )?;
    verify_attempt_inputs(&status, &request)?;
    let manifest = load_attempt_manifest(store, &status, &request)?;
    Ok((request, manifest))
}
