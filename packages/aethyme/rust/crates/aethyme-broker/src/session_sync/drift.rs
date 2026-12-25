//! How a session differs from the default branch.

use super::*;

impl crate::Broker {
    /// Refresh the default branch and compare a reused or adopted session's
    /// head with it, exactly as `push` does.
    pub(crate) fn reused_session_drift(
        &mut self,
        session: &Session,
    ) -> (
        Option<DefaultBranchDrift>,
        Option<String>,
        Option<crate::session_push::DefaultBranchRefreshEvidence>,
    ) {
        let main_root = self.main_root().to_path_buf();
        let Some(default) = tracked_default(self.repo_handle()) else {
            return (None, None, None);
        };
        let Some(head) = GitRepo::discover(Path::new(&session.worktree_path))
            .ok()
            .and_then(|worktree| worktree.head_commit().ok())
        else {
            return (
                None,
                Some("the session worktree has no readable HEAD".into()),
                None,
            );
        };
        let (drift, note, refresh) = self.fetch_and_measure_default_branch(
            session.id,
            &session.branch,
            &default,
            None,
            &head,
            &main_root,
        );
        (drift, note, Some(refresh))
    }

    /// How `branch` catches up: merge when it is published, rebase otherwise.
    /// Published means a remote-tracking ref exists, or the broker recorded
    /// pushing it (a pruned tracking ref must never lead to a rebase that then
    /// needs a force push).
    pub(crate) fn session_catch_up(&self, session_id: i64, remote: &str, branch: &str) -> CatchUp {
        let recorded = self
            .store_ref()
            .meta_get(&crate::session_push::pushed_oid_key(session_id))
            .ok()
            .flatten()
            .is_some();
        if recorded {
            return CatchUp::Merge;
        }
        CatchUp::for_branch(self.repo_handle(), remote, branch)
    }
}
