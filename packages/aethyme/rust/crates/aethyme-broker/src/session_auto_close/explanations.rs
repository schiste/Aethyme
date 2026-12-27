//! Explaining an automatic close to whoever asks.

use super::*;

/// The note left for a session the broker just closed automatically.
pub(crate) fn close_note(session_id: i64, worktree_path: &str, payload: &str) -> String {
    let payload = serde_json::from_str::<Value>(payload).unwrap_or(Value::Null);
    format!(
        "The broker closed session {session_id} automatically: {}. Closing deleted nothing. \
         {}.",
        close_reason_text(&payload),
        continuation(worktree_path)
    )
}

/// What a session command refused on a closed session adds, when the
/// broker closed that session itself; `None` for a session closed by
/// `finish` or by an operator.
pub(crate) fn explain_automatic_close(
    store: &crate::BrokerStore,
    session_id: i64,
) -> Option<String> {
    let event = store.latest_session_abandoned_event(session_id).ok()??;
    let worktree_path = store.session(session_id).ok()?.worktree_path;
    let payload = event
        .payload_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .unwrap_or(Value::Null);
    Some(format!(
        "the broker closed session {session_id} automatically because {}; closing deleted \
         nothing. {}",
        close_reason_text(&payload),
        continuation(&worktree_path)
    ))
}

/// The refusal a session command prints for a closed session.
pub(crate) fn closed_session_refusal(store: &crate::BrokerStore, session_id: i64) -> String {
    let refusal = match explain_automatic_close(store, session_id) {
        Some(explanation) => format!(
            "session {session_id} is already closed; it cannot start new session work: \
             {explanation}"
        ),
        None => format!("session {session_id} is already closed; it cannot start new session work"),
    };
    match restore_required(store, session_id) {
        Some(action) => {
            // `--json` refusals carry the action as data too.
            REFUSAL_ACTION.with(|cell| *cell.borrow_mut() = Some(action.json()));
            crate::phase_telemetry::add(
                "closed_session_refusal_restore_required",
                std::time::Duration::ZERO,
            );
            format!("{refusal}; {}", action.text())
        }
        None => refusal,
    }
}
