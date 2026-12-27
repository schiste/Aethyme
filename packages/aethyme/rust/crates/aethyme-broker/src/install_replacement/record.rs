//! The build a session records, and reading it back.

use super::*;

/// Record the build running this command as the session's installed build.
/// Best effort: a session exists whether or not this succeeds.
pub fn record(store: &mut crate::BrokerStore, session_id: i64) {
    let engine = crate::install_health::version_banner(crate::install_health::ENGINE_BINARY);
    if let Err(error) = store.append_event(
        crate::events::SESSION_INSTALL_RECORDED,
        Some(session_id),
        Some(&crate::events::session_install_recorded_payload(
            &crate::version::current_binary_build(),
            engine.as_deref(),
        )),
    ) {
        eprintln!("warning: could not record session {session_id}'s installed build: {error}");
    }
}

/// The session's recorded build, or `None` when it has none or it is unreadable.
pub fn recorded(store: &crate::BrokerStore, session_id: i64) -> Option<RecordedInstall> {
    let event = store.latest_session_install_event(session_id).ok()??;
    let payload: serde_json::Value = serde_json::from_str(event.payload_json.as_deref()?).ok()?;
    let text = |key: &str| payload.get(key)?.as_str().map(str::to_string);
    Some(RecordedInstall {
        version: text("version")?,
        revision: text("revision").or_else(|| text("describe")),
        describe: text("describe"),
        commit: text("commit"),
        recorded_at_ms: event.ts,
    })
}
