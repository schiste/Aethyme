//! Whether a push reached the remote.

use super::*;

impl GitTransferTrace {
    /// Whether a push stopped at its deadline was still inside its own
    /// `pre-push` hook: the hook started, never ended, and Git never entered
    /// `push_refs`, the one region that sends ref updates (it runs only after
    /// the hook exits zero). Nothing that can change a remote ref was sent,
    /// so the timeout is a plain failure, not an unknown outcome.
    ///
    /// Trace events alone cannot prove absence: Git stops writing Trace2 on a
    /// write error and keeps pushing. So this also requires a live trace with
    /// regions (the ref listing finished) and a child Git itself classes as
    /// the hook, and the caller acts on it only when a verified remote read
    /// also finds every destination still at its old value.
    pub(super) fn killed_in_pre_push_hook(&self) -> bool {
        !self.push_refs_started
            && self.remote_refs_list_finished
            && self.top_level_pre_push_hook_child
            && self.pre_push_hook_started_ms.is_some()
            && self.pre_push_hook_ms.is_none()
    }

    /// Whether the push provably ended before it could send any ref update.
    ///
    /// `git push` asks each remote URL for its refs inside
    /// `transport_push/get_refs_list` and only after leaving that region runs
    /// `pre-push` and enters `push_refs`, the one place ref updates are sent.
    /// A top-level process that entered the listing, never left it, never
    /// reached `push_refs` or a hook, and then exited non-zero died while
    /// connecting or reading the ref advertisement: DNS failure, refused or
    /// unreachable connection, TLS or SSH handshake failure, authentication,
    /// or a reset during the advertisement. Nothing that can change a remote
    /// ref was ever sent. This rests on Git's own region structure, not on its
    /// (localisable) messages. Anything less complete -- no trace, no exit
    /// event, a listing that finished for any URL -- proves nothing.
    pub(super) fn ended_before_remote_refs_listed(&self) -> bool {
        self.remote_refs_list_started
            && !self.remote_refs_list_finished
            && !self.push_refs_started
            && !self.pre_push_hook
            && self.exit_code.is_some_and(|code| code != 0)
    }

    pub(super) fn remote_contact(self) -> Option<RemoteContactEvidence> {
        if self.pre_push_hook_failed {
            Some(RemoteContactEvidence {
                remote_contact: if self.remote_transport {
                    "contacted"
                } else {
                    "not_contacted"
                },
                remote_write_contact: "not_contacted",
                remote_not_contacted: !self.remote_transport,
            })
        } else if self.remote_transport {
            Some(RemoteContactEvidence {
                remote_contact: "contacted",
                remote_write_contact: "unknown",
                remote_not_contacted: false,
            })
        } else {
            None
        }
    }
}

pub(super) fn inspect_git_transfer_trace(path: &Path) -> GitTransferTrace {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return GitTransferTrace::default();
    };
    parse_git_transfer_trace(&contents)
}
