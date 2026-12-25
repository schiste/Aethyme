//! The thread-local isolation used to verify a graph snapshot.

use super::*;

struct RestoreGraphVerificationGit(pub(super) bool);

impl Drop for RestoreGraphVerificationGit {
    fn drop(&mut self) {
        GRAPH_VERIFICATION_GIT.with(|enabled| enabled.set(self.0));
    }
}

/// Suppress inherited Git environment and global/system configuration for
/// synchronous graph verification and disposable quick tests, restoring any
/// outer scope on drop. The repository's local `.git/config` remains in
/// effect.
pub(crate) struct GraphVerificationGitGuard {
    pub(in super::super) _restore: RestoreGraphVerificationGit,
    pub(in super::super) _not_send: std::marker::PhantomData<std::rc::Rc<()>>,
}

pub(crate) fn graph_verification_git_guard() -> GraphVerificationGitGuard {
    let previous = GRAPH_VERIFICATION_GIT.with(|enabled| enabled.replace(true));
    GraphVerificationGitGuard {
        _restore: RestoreGraphVerificationGit(previous),
        _not_send: std::marker::PhantomData,
    }
}

pub(in super::super) fn graph_verification_git_enabled() -> bool {
    GRAPH_VERIFICATION_GIT.with(std::cell::Cell::get)
}
