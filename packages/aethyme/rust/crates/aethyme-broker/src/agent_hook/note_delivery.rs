//! Hand unread notes to the agent and acknowledge them.

use super::*;

/// Render every unread note for `session`, each with the command that
/// answers its sender, and acknowledge them so the next turn does not
/// repeat them. `broker advanced note list --session <id>` still shows them.
pub(super) fn deliver_notes(broker: &mut Broker, session: &Session) -> HookOutcome {
    let unread = broker
        .store()
        .unread_session_notes(session.id)
        .unwrap_or_default();
    let automation = broker
        .store()
        .unread_automation_notes(session.id)
        .unwrap_or_default();
    if unread.is_empty() && automation.is_empty() {
        return HookOutcome::Silent;
    }
    let mut lines = Vec::with_capacity((unread.len() + automation.len()) * 2);
    for note in &automation {
        if note.sender == "automation:lease-release" {
            let request_id = note
                .fingerprint
                .as_deref()
                .and_then(|value| value.strip_prefix("lease-release-request:"))
                .and_then(|value| value.parse::<i64>().ok());
            let Some(request_id) = request_id else {
                continue;
            };
            match broker.lease_release_request(request_id) {
                Ok(request)
                    if request.holder_session_id == session.id
                        && request.state == crate::lease_requests::RequestState::Pending => {}
                Ok(_) => {
                    crate::warn_unrecorded(
                        "acknowledge a resolved release request note",
                        broker.store().acknowledge_automation_note(note.id),
                    );
                    continue;
                }
                // An unavailable or pruned request cannot be safely presented
                // as actionable; retain the note for later inspection.
                Err(_) => continue,
            }
        }
        // An automation cannot be replied to; the note itself says what
        // failed and where it is tracked.
        lines.push(format!("Note from {}: {}", note.sender, note.message));
        crate::warn_unrecorded(
            "acknowledge a delivered automation note",
            broker.store().acknowledge_automation_note(note.id),
        );
    }
    for note in &unread {
        lines.push(format!(
            "Note from session {}: {}",
            note.sender_session_id, note.message
        ));
        lines.push(format!(
            "  reply: aethyme broker advanced note send --session {} --to-session {} --message \"…\"",
            session.id, note.sender_session_id
        ));
        // Delivered is acknowledged: the agent has it in context now, and
        // re-delivering it every turn would read as a new message.
        crate::warn_unrecorded(
            "acknowledge a delivered session note",
            broker.store().acknowledge_session_note(note.id),
        );
    }
    if lines.is_empty() {
        HookOutcome::Silent
    } else {
        HookOutcome::Context(lines.join("\n"))
    }
}
