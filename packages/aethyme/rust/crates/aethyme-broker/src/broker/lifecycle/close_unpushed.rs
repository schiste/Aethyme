//! Detecting and recording unpushed work on close.

use super::*;

impl Broker {
    /// Commits only this session's worktree holds, when the repository opted
    /// into the push lane and has a remote to push to; `None` otherwise.
    pub(crate) fn unpushed_close_check(&self, session: &Session) -> Option<(String, u32)> {
        let jj_snapshot = self.unpublished_jj_snapshot(session);
        if !crate::session_push::session_push_enabled(&self.repo)
            || self.repo.remotes().unwrap_or_default().is_empty()
        {
            return jj_snapshot;
        }
        let upstream = self
            .publication_baseline()
            .ok()
            .map(|(reference, _)| reference)
            .filter(|reference| reference.starts_with("refs/remotes/"));
        let integration_head = self.integration_head_snapshot().ok().map(|(_, head)| head);
        let (head, work) =
            session_off_remote_work(session, upstream.as_deref(), integration_head.as_deref())
                .ok()??;
        (work.commits > 0)
            .then_some((head, work.commits))
            .or(jj_snapshot)
    }

    /// JJ snapshots edits into `@`, which Git status reports as clean. Do not
    /// let finish remove the only checkout when that snapshot differs from
    /// the worktree's Git-visible head. The existing remote-commit check
    /// separately handles committed work; comparing against the latest main
    /// would mistake unrelated commits made after this session for local work.
    fn unpublished_jj_snapshot(&self, session: &Session) -> Option<(String, u32)> {
        if crate::vcs::VcsBackend::detect(&self.main_root).ok()
            != Some(crate::vcs::VcsBackend::JjColocated)
        {
            return None;
        }
        let worktree = Path::new(&session.worktree_path);
        if !worktree.join(".jj").exists() {
            return None;
        }
        let repo = GitRepo::discover(worktree).ok()?;
        let git_head = repo.head_commit().ok()?;
        let output = crate::vcs::working_copy_changes(worktree, &git_head);
        // JJ records uncommitted edits in `@` as it runs this diff. Edits Git
        // reports as uncommitted are no commit: every removal judges them as
        // such, and closing without removal leaves them in the checkout.
        // An unreadable status excuses nothing.
        let uncommitted = repo.uncommitted_summary().unwrap_or_default();
        let git_sees = |path: &str| {
            uncommitted
                .modified
                .iter()
                .chain(&uncommitted.untracked)
                .any(|entry| entry == path || (entry.ends_with('/') && path.starts_with(entry)))
        };
        match output {
            Ok(diff) if diff.lines().all(git_sees) => None,
            Ok(_) | Err(_) => {
                let jj_head = crate::vcs::run_jj(
                    worktree,
                    &["log", "-r", "@", "--no-graph", "-T", "commit_id"],
                )
                .ok()
                .filter(|head| !head.is_empty())
                .unwrap_or(git_head);
                Some((jj_head, 1))
            }
        }
    }

    pub(in super::super) fn record_abandoned_unpushed(
        &mut self,
        session: &Session,
        head: &str,
        unpushed_commits: u32,
        reason: &str,
    ) -> Result<(), BrokerOpError> {
        let payload = crate::events::session_abandoned_unpushed_payload(
            session.id,
            &session.branch,
            head,
            unpushed_commits,
            reason,
        );
        self.store.append_event(
            crate::events::BROKER_SESSION_ABANDONED_UNPUSHED,
            Some(session.id),
            Some(&payload),
        )?;
        Ok(())
    }
}
