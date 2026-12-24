//! The session, failure and gate sections.

use super::*;

pub(super) fn render_session(snapshot: &ReportSnapshot) -> Option<String> {
    let session = snapshot.session.as_ref()?;
    let mut value = format!(
        "- ID: {}\n- Branch: `{}`\n- Origin: {}\n- Status: {}",
        session.id,
        session.branch,
        session.origin.as_str(),
        session.status.as_str()
    );
    if let Some(diff_base) = session.diff_base.as_deref() {
        write!(value, "\n- Diff base: `{diff_base}`").expect("writing to String cannot fail");
    }
    Some(value)
}

pub(super) fn render_last_failure(snapshot: &ReportSnapshot) -> Option<String> {
    let failure = snapshot.last_known_failure.as_ref()?;
    Some(match failure {
        ReportLastFailure::BrokerCommand {
            command_surface,
            failure_class,
            session_id,
            operation_id,
            queue_entry_id,
            recorded_at,
            exit_code,
        } => format!(
            "Command `{command_surface}` failed with class `{failure_class}` at {recorded_at} (session {}, operation {}, queue entry {}, exit code {exit_code}).",
            session_id.map_or_else(|| "unknown".into(), |value| value.to_string()),
            operation_id.map_or_else(|| "unknown".into(), |value| value.to_string()),
            queue_entry_id.map_or_else(|| "unknown".into(), |value| value.to_string()),
        ),
        ReportLastFailure::Session {
            session_id,
            recorded_at,
            exit_code,
        } => format!("Session {session_id} exited with code {exit_code} at {recorded_at}."),
        ReportLastFailure::Operation {
            operation_id,
            recorded_at,
            status,
            exit_code,
        } => format!(
            "Operation {operation_id} was {} at {recorded_at} (exit code {}).",
            status.as_str(),
            exit_code.map_or_else(|| "unknown".into(), |value| value.to_string())
        ),
        ReportLastFailure::Gate {
            gate,
            tree_hash,
            recorded_at,
            status,
            failure_class,
            exit_code,
            cache_source,
        } => format!(
            "Gate `{gate}` was {} for tree `{tree_hash}` at {recorded_at} (class {}, exit code {}, source {}).",
            status.as_str(),
            failure_class.map_or("unknown", |value| value.as_str()),
            exit_code.map_or_else(|| "unknown".into(), |value| value.to_string()),
            match cache_source {
                crate::ReportGateCacheSource::Executed => "executed",
                crate::ReportGateCacheSource::CacheHit => "cache_hit",
            }
        ),
    })
}

pub(super) fn render_gates(snapshot: &ReportSnapshot) -> Option<String> {
    (!snapshot.gates.is_empty()).then(|| {
        snapshot
            .gates
            .iter()
            .map(|gate| {
                format!(
                    "- `{}`: {} on `{}` ({})",
                    gate.gate,
                    gate.status.as_str(),
                    gate.tree_hash,
                    match gate.cache_source {
                        crate::ReportGateCacheSource::Executed => "executed",
                        crate::ReportGateCacheSource::CacheHit => "cache hit",
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}
