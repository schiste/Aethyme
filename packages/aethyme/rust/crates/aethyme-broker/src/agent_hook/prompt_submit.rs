//! The `UserPromptSubmit` outcome.

use super::*;

/// Deliver scoped coordination changes at turn boundaries.
pub(super) fn on_user_prompt_submit(
    broker: &mut Broker,
    session: Option<&Session>,
    held: &[Session],
) -> HookOutcome {
    let Some(session) = session else {
        return held.iter().take(MAX_HELD_SESSIONS).fold(
            HookOutcome::Silent,
            |outcome, session| {
                append_context(
                    outcome,
                    reminder(
                        broker.main_root(),
                        broker.store_ref(),
                        session,
                        Moment::Prompt,
                    ),
                )
            },
        );
    };
    if touch(broker, Some(session)).is_err() {
        return HookOutcome::Deny(format!(
            "Aethyme: session {} was closed before this turn began. Start or adopt a fresh session before editing.",
            session.id
        ));
    }
    let notes = deliver_notes(broker, session);
    let task = reminder(
        broker.main_root(),
        broker.store_ref(),
        session,
        Moment::Prompt,
    );
    let notes = append_context(notes, task);
    let notes = append_context(notes, own_view_update(broker, session, false));
    append_context(notes, peer_view_update(broker, session, false))
}
