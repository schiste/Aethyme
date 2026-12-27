//! Advisories shown with a session command.

use super::*;

/// Whether [`surface_command_advisories`] runs for this command at all.
/// Internal hooks are not interactive broker commands: pre-commit remains
/// quiet on success, while post-commit surfaces through run_post_commit after
/// its conflict radar and therefore does not print twice. Sessionless
/// automation and GC service administration act for no session.
pub(super) fn surfaces_command_advisories(subcommand: &str, parsed: &Parsed) -> bool {
    !(matches!(subcommand, "hooks" | "readiness" | "storage")
        || sessionless_automation_command(subcommand, parsed)
        || gc_service_administration(subcommand, parsed))
}

/// Every broker invocation associated with a live session surfaces its
/// outstanding durable advisories and unread local notes on stderr. Stdout
/// remains untouched so all existing `--json` contracts stay parseable. This
/// is best effort: notification failure never changes command behavior, and
/// the delivery metric path never creates broker state for an offline read.
pub(super) fn surface_command_advisories(subcommand: &str, parsed: &Parsed) {
    if !surfaces_command_advisories(subcommand, parsed) {
        return;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let Ok(checkout) = crate::GitRepo::discover(&cwd) else {
        return;
    };
    let Ok(main_root) = checkout.main_root() else {
        return;
    };
    if !main_root.join(crate::BROKER_DB_RELPATH).is_file() {
        return;
    }
    let store = if parsed.read_only_snapshot {
        crate::BrokerStore::open_snapshot_in_repo(&main_root)
    } else {
        crate::BrokerStore::open_in_repo(&main_root)
    };
    let Ok(mut store) = store else {
        return;
    };
    let session_id = parsed.session.or_else(|| {
        store
            .session_for_worktree(checkout.root().to_string_lossy().as_ref())
            .ok()
            .flatten()
            .map(|session| session.id)
    });
    let Some(session_id) = session_id else {
        return;
    };
    let Ok(advisories) = store.outstanding_advisories_for_session(session_id) else {
        return;
    };
    if !parsed.read_only_snapshot {
        crate::warn_unrecorded(
            "record advisory delivery",
            store.record_advisories_shown(&advisories, crate::AdvisoryDeliverySurface::Command),
        );
    }
    for line in crate::advisories::session_notice_lines(&advisories) {
        eprintln!("{line}");
    }
    if let Ok(notes) = store.unread_session_notes(session_id) {
        for note in notes {
            eprintln!(
                "Unread broker note {} from session {}: {}",
                note.id, note.sender_session_id, note.message
            );
            eprintln!(
                "  acknowledge: aethyme broker advanced note ack --session {} --id {}",
                session_id, note.id
            );
        }
    }
    if let Ok(notes) = store.unread_automation_notes(session_id) {
        for note in notes {
            eprintln!(
                "Unread note {} from {}: {}",
                note.id, note.sender, note.message
            );
            eprintln!(
                "  acknowledge: aethyme broker advanced note ack --session {} --automation-id {}",
                session_id, note.id
            );
        }
    }
}
