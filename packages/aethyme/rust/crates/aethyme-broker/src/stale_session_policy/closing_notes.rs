//! The closing-soon notes.

use super::*;

/// When the latest closing-soon note for `session_id` was left, and that
/// note's id while it is unread; `None` when none was ever left.
pub(crate) fn latest_closing_soon_note(
    store: &crate::BrokerStore,
    session_id: i64,
) -> Result<Option<(i64, Option<i64>)>, crate::BrokerError> {
    // The newest by the time it was left (then by id), whatever order the
    // store lists notes in.
    Ok(store
        .automation_notes(session_id)?
        .into_iter()
        .filter(|note| {
            note.sender == crate::session_auto_close::NOTE_SENDER
                && note.fingerprint.as_deref() == Some(CLOSING_SOON_NOTE_FINGERPRINT)
        })
        .max_by_key(|note| (note.created_at, note.id))
        .map(|note| {
            (
                note.created_at,
                note.acknowledged_at.is_none().then_some(note.id),
            )
        }))
}

/// Whether a test asked the next closing-soon note write to fail.
pub(crate) fn closing_soon_note_write_fails_for_test() -> bool {
    #[cfg(test)]
    {
        FAIL_NEXT_NOTE.with(std::cell::Cell::take)
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// The closing-soon note left for one session.
pub(crate) fn closing_soon_note(
    session_id: i64,
    class: StaleWorkClass,
    due_at_ms: i64,
    now_ms: i64,
) -> String {
    let hours = due_at_ms.saturating_sub(now_ms).max(0) / HOUR_MS;
    format!(
        "Session {session_id} has been idle with no live agent and {}; the broker closes it \
         automatically in about {hours} hour(s). Closing deletes nothing: committed work stays \
         on the session branch, a pull request is left as it is, and anything uncommitted goes \
         into a verified recovery archive before the checkout is retired. Any broker command \
         for this session, or a commit in its checkout, resets the idle clock; after a close, \
         `aethyme broker start --reuse` from the checkout (or with its path) resumes it.",
        class.describe()
    )
}
