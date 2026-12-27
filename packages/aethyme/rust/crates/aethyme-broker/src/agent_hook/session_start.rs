//! The `SessionStart` outcome and its guidance.

use super::*;

/// Register activity for the current session or guide an unbound checkout.
pub(super) fn on_session_start(
    broker: &mut Broker,
    cwd: &std::path::Path,
    session: Option<&Session>,
    held: &[Session],
) -> HookOutcome {
    let Some(session) = session else {
        if !held.is_empty() {
            let information = session_coordination(broker, None).information;
            return append_context(
                HookOutcome::Context(render_held_start(broker, held)),
                render_repository_information(&information),
            );
        }
        let tab_session = host_tab_name().and_then(|tab| {
            broker
                .store()
                .live_sessions()
                .ok()?
                .iter()
                .find(|other| {
                    !other.status.is_closed() && other.tab_name.as_deref() == Some(tab.as_str())
                })
                .map(|other| (other.id, other.worktree_path.clone()))
        });
        let information = session_coordination(broker, None).information;
        let context = HookOutcome::Context(render_unbound_start(cwd, tab_session));
        return append_context(context, render_repository_information(&information));
    };
    if session.status.is_closed() {
        return HookOutcome::Context(format!(
            "Aethyme session {} is closed.\nNext: aethyme broker start --reuse --task \"<follow-up task>\" --short-name \"<short name>\"",
            session.id
        ));
    }
    if touch(broker, Some(session)).is_err() {
        return HookOutcome::Deny(format!(
            "Aethyme: session {} was closed before this turn began. Start or adopt a fresh session before editing.",
            session.id
        ));
    }
    HookOutcome::Silent
}

/// The host tab this agent runs in, when the host exports one — the same
/// variables `broker start` records as a session's `tab_name`. It is the only
/// signal that ties an agent sitting in the wrong checkout to the session it
/// registered, so without it the hook does not guess.
fn host_tab_name() -> Option<String> {
    ["AETHYME_SESSION_TAB_NAME", "AETHYME_CHAU7_TAB_NAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .filter(|value| !value.trim().is_empty())
}

pub(super) fn render_unbound_start(
    checkout: &std::path::Path,
    tab_session: Option<(i64, String)>,
) -> String {
    let mut text = format!(
        "Aethyme: this checkout ({}) has no broker session.",
        checkout.display()
    );
    let next = match tab_session {
        Some((id, worktree)) => {
            text.push_str(&format!(
                "\nSession {id} is registered for this tab in another worktree."
            ));
            format!("cd '{}'", worktree.replace('\'', "'\\''"))
        }
        None => "aethyme broker start --task \"<task>\" --short-name \"<short name>\"".into(),
    };
    format!("{text}\nNext: {next}")
}

/// The sessions this agent process holds, when its directory is none of their
/// worktrees: after a compaction the agent no longer remembers them, and
/// "no broker session" would send it to start a duplicate.
fn render_held_start(broker: &Broker, held: &[Session]) -> String {
    let mut lines = Vec::new();
    for session in held.iter().take(MAX_HELD_SESSIONS) {
        lines.push(format!(
            "Aethyme: this agent holds session {} in another worktree.",
            session.id
        ));
        lines.extend(reminder(
            broker.main_root(),
            broker.store_ref(),
            session,
            Moment::ContextStart,
        ));
        lines.push(format!(
            "Next: cd '{}'",
            session.worktree_path.replace('\'', "'\\''")
        ));
    }
    if held.len() > MAX_HELD_SESSIONS {
        lines.push(format!(
            "{} more held session(s): aethyme broker advanced agents",
            held.len() - MAX_HELD_SESSIONS
        ));
    }
    lines.push(
        "For unrelated work: aethyme broker start --task \"<task>\" --short-name \"<short name>\""
            .into(),
    );
    lines.join("\n")
}
