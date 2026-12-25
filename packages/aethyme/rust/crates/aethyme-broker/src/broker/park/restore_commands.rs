//! The commands that bring a parked checkout back.

use super::*;

/// Commands that write in the session's checkout: for an open parked
/// session they recreate it first. Reads (`status`, `readiness`, `doctor`)
/// show the parked state and the command that restores, and `finish`, `close`
/// and `cleanup` close a parked session without a checkout.
pub(crate) fn command_restores_parked_checkout(subcommand: &str) -> bool {
    matches!(
        subcommand,
        "push"
            | "submit"
            | "exec"
            | "prepare"
            | "advance"
            | "sync"
            | "commit"
            | "git"
            | "gh"
            | "gates"
    )
}

/// The command that restores a parked session's checkout for a repository
/// that declares a preparation: it restores, then prepares.
pub(super) fn restore_and_prepare_command(session_id: i64) -> String {
    crate::preparation::prepare_command(session_id)
}

/// The harmless write command that restores a parked session's checkout for
/// a repository that declares no preparation.
pub(super) fn restore_only_command(session_id: i64) -> String {
    format!("aethyme broker advanced exec --session {session_id} -- true")
}
