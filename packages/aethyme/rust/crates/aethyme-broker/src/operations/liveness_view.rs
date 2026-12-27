//! What an operation's liveness shows.

use super::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct OperationLivenessView {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heartbeat_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heartbeat_age_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_age_seconds: Option<u64>,
}

/// Make the persisted liveness contract useful to status, operations list,
/// and blocked-call diagnostics without teaching each surface how to parse the
/// journal's free-form details JSON.
pub(crate) fn operation_liveness_view(operation: &CoordinatedOperation) -> OperationLivenessView {
    let liveness = operation
        .details_json
        .as_deref()
        .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
        .and_then(|details| details.get("operation_liveness").cloned());
    let heartbeat_at = liveness
        .as_ref()
        .and_then(|value| value.get("heartbeat_at"))
        .and_then(serde_json::Value::as_i64);
    let progress_at = liveness
        .as_ref()
        .and_then(|value| value.get("progress_at"))
        .and_then(serde_json::Value::as_i64);
    let now = unix_now_ms();
    let heartbeat_age_ms = heartbeat_at.map(|at| now.saturating_sub(at).max(0));
    let progress_age_ms = progress_at.map(|at| now.saturating_sub(at).max(0));
    // A payload this build cannot read says nothing about the holder, so it
    // must not be allowed to say the holder died. `schema_version` is written
    // by every writer; a newer one, or a missing timestamp, means "cannot
    // tell" -- and only a timestamp that is genuinely old means stale.
    // Absent means "written before the field existed", which this build reads
    // correctly; only a version from the future is genuinely unreadable. The
    // guard is against a later shape being misread with these keys, not
    // against the shape that predates the guard.
    let payload_readable = liveness
        .as_ref()
        .and_then(|value| value.get("schema_version"))
        .and_then(serde_json::Value::as_i64)
        .is_none_or(|version| version <= OPERATION_LIVENESS_SCHEMA_VERSION);
    let heartbeat_unreadable = !payload_readable || heartbeat_age_ms.is_none();
    let heartbeat_stale = heartbeat_age_ms
        .is_some_and(|age| age >= (OPERATION_HEARTBEAT_INTERVAL.as_millis() as i64 * 3));
    let progress_stale =
        progress_age_ms.is_none_or(|age| age >= OPERATION_STALL_AFTER.as_millis() as i64);
    let state = if operation.status != OperationStatus::Running {
        "not_running"
    } else if liveness.is_none() || heartbeat_unreadable {
        "unknown"
    } else if heartbeat_stale {
        "heartbeat_stale"
    } else if progress_stale {
        "progress_stale"
    } else {
        "active"
    };
    OperationLivenessView {
        state: state.into(),
        phase: liveness
            .as_ref()
            .and_then(|value| value.get("phase"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        progress: liveness
            .as_ref()
            .and_then(|value| value.get("progress"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        heartbeat_at,
        progress_at,
        heartbeat_age_seconds: heartbeat_age_ms.map(|age| age as u64 / 1_000),
        progress_age_seconds: progress_age_ms.map(|age| age as u64 / 1_000),
    }
}

pub(crate) fn operation_liveness_summary(operation: &CoordinatedOperation) -> String {
    let view = operation_liveness_view(operation);
    operation_liveness_view_summary(&view)
}

pub(crate) fn operation_liveness_view_summary(view: &OperationLivenessView) -> String {
    if view.state == "not_running" {
        return view.state.clone();
    }
    let heartbeat = view
        .heartbeat_age_seconds
        .map(humanize_duration)
        .unwrap_or_else(|| "unknown".into());
    let progress = view
        .progress_age_seconds
        .map(humanize_duration)
        .unwrap_or_else(|| "unknown".into());
    let phase = view.phase.as_deref().unwrap_or("unknown phase");
    let message = view.progress.as_deref().unwrap_or("no progress message");
    format!(
        "{}; phase {phase}; heartbeat {heartbeat} ago; progress {progress} ago ({message})",
        view.state
    )
}

/// Best-effort line protocol for wrapped commands. A downstream hook can
/// report progress without linking to the broker or opening its database.
pub(crate) fn emit_operation_progress(message: &str) {
    let Some(path) = std::env::var_os(BROKER_OPERATION_PROGRESS_ENV) else {
        return;
    };
    append_progress_event(Path::new(&path), message, None);
}
