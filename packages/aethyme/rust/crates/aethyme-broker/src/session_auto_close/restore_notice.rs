//! The notice that a closed session's checkout must be restored.

use super::*;

/// The `restore_required` action of a session whose checkout was retired
/// and left a tombstone: where, and the one command that restores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestoreRequired {
    pub session_id: i64,
    pub path: std::path::PathBuf,
    pub command: String,
}

impl RestoreRequired {
    pub(crate) fn text(&self) -> String {
        format!(
            "restore_required: its checkout was retired with all its work saved; restore it at the same path with `{}`",
            self.command
        )
    }

    /// The structured form `--json` errors carry under `error.action`.
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "code": "restore_required",
            "session_id": self.session_id,
            "path": self.path,
            "command": self.command,
        })
    }
}

/// For a session whose checkout was retired and left a tombstone: the
/// `restore_required` action and its one command.
pub(crate) fn restore_required(
    store: &crate::BrokerStore,
    session_id: i64,
) -> Option<RestoreRequired> {
    let session = store.session(session_id).ok()?;
    let path = std::path::Path::new(&session.worktree_path);
    crate::broker::is_checkout_tombstone(path).then(|| RestoreRequired {
        session_id,
        path: path.to_path_buf(),
        command: crate::broker::restore_command(path),
    })
}

/// For a command run from a checkout without `--session`: when the latest
/// session of this checkout is closed and the broker closed it itself, the
/// explanation; the command itself is not refused here.
pub(crate) fn closed_checkout_notice(
    store: &crate::BrokerStore,
    worktree_path: &str,
) -> Option<String> {
    let session = store
        .latest_session_for_worktree_any_state(worktree_path)
        .ok()??;
    if session.cleanup_state == crate::SessionCleanupState::Open {
        return None;
    }
    explain_automatic_close(store, session.id).map(|explanation| {
        format!(
            "this checkout's session {} is closed: {explanation}",
            session.id
        )
    })
}
