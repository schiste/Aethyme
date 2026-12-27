//! The snapshots the broker takes of its sessions' checkouts.

use super::*;

impl super::super::Broker {
    /// Snapshot the checkout `worktree` of `session`, within `deadline`.
    pub(crate) fn snapshot_checkout(
        &self,
        session: &crate::Session,
        worktree: &Path,
        deadline: Instant,
    ) -> Result<Snapshot, SnapshotError> {
        // A sandboxed process cannot write the repository's Git directory:
        // no attempt, no failure, and the work waits for another context.
        if crate::sandbox_context::current_process_sandboxed() {
            let error = SnapshotError::Sandboxed;
            crate::phase_telemetry::add(error.counter(), Duration::ZERO);
            return Err(error);
        }
        let registered = matches!(crate::git::checked_worktree_git_dir(worktree), Ok(Some(_)));
        let orphan = if registered {
            None
        } else {
            self.orphan_snapshot_target(session)
        };
        if !registered && orphan.is_none() {
            return Err(SnapshotError::Io(
                "the checkout has no Git registration and no recorded head".into(),
            ));
        }
        let request = SnapshotRequest {
            session_id: session.id,
            close_reason: format!("{:?}", session.status).to_lowercase(),
            orphan,
        };
        let result = snapshot_checkout_at(worktree, &request, deadline);
        if let Err(error) = &result {
            crate::phase_telemetry::add(error.counter(), Duration::ZERO);
            error.record_sample();
        }
        result
    }

    /// The recorded head of a checkout whose registration is gone: the
    /// session branch's tip, else the last accepted or adopted head.
    fn orphan_snapshot_target(&self, session: &crate::Session) -> Option<Orphan> {
        let common_dir = self.repo_handle().git_common_dir().ok()?;
        let tip = crate::git::run_snapshot_git(
            &SnapshotGitCall {
                cwd: self.main_root(),
                env: &[],
                index: None,
                stdin: None,
                owned_group: false,
            },
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{}^{{commit}}", session.branch),
            ],
        )
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());
        let head = tip
            .or_else(|| session.accepted_session_head.clone())
            .or_else(|| session.adopted_head.clone())
            .filter(|head| is_object_id(head))?;
        Some(Orphan { common_dir, head })
    }

    /// Snapshot before a removal path acts. A failure is recorded and
    /// otherwise ignored: the paths that call this keep their own proofs.
    /// The retirement decision uses [`Self::snapshot_for_retirement_within`],
    /// where a failure is a hard stop.
    pub(crate) fn snapshot_before_removal_within(
        &self,
        session: &crate::Session,
        worktree: &Path,
        budget: Duration,
    ) {
        if let Err(error) = self.snapshot_for_retirement_within(session, worktree, budget) {
            // Skipped, not failed: counted by `snapshot_checkout`.
            if matches!(error, SnapshotError::Sandboxed) {
                return;
            }
            crate::phase_telemetry::attach(
                "checkout_snapshot_last_failure",
                serde_json::json!(error.cause()),
            );
        }
    }

    /// [`Self::snapshot_checkout`] under its own budget, apart from the
    /// caller's Git deadline: the removal that follows keeps all of the time
    /// it was granted. The failure is returned.
    pub(crate) fn snapshot_for_retirement_within(
        &self,
        session: &crate::Session,
        worktree: &Path,
        budget: Duration,
    ) -> Result<Snapshot, SnapshotError> {
        crate::git::without_git_deadline(|| {
            self.snapshot_checkout(session, worktree, Instant::now() + budget)
        })
    }
}
