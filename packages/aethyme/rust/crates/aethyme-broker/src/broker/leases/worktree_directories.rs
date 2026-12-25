//! Reconciling worktree directories with sessions.

use super::*;

impl Broker {
    /// Compare the directories under broker-owned worktree roots against the
    /// worktrees sessions actually claim (#176, ownership drift).
    ///
    /// `sized` walks every unclaimed directory to estimate its bytes, which is
    /// the expensive half. Counts are available without it, and the report says
    /// which of the two it is rather than leaving a caller to infer that zero
    /// bytes across sixteen directories means "unsized" and not "empty".
    ///
    /// Reporting only. A directory with no session row is a directory whose
    /// contents the broker cannot reason about, so naming it is the most this
    /// may do; nothing downstream removes on this evidence.
    pub fn reconcile_worktree_directories(
        &self,
        sized: bool,
    ) -> Result<WorktreeReconciliation, BrokerOpError> {
        self.reconcile_worktree_directories_until(sized, None)
    }

    pub(crate) fn reconcile_worktree_directories_until(
        &self,
        sized: bool,
        deadline: Option<std::time::Instant>,
    ) -> Result<WorktreeReconciliation, BrokerOpError> {
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            let mut summary = crate::worktree_reconcile::summarise(&[], 0);
            summary.complete = false;
            summary.sized = false;
            return Ok(summary);
        }
        let roots = self.broker_owned_worktree_roots()?;
        // Both sides are compared as the strings the broker itself produced,
        // which is sound only because they descend from one canonical root:
        // `Broker::open` canonicalises `main_root`, so a session started
        // through a symlinked checkout still records the real path, and
        // `read_dir` on a root derived from the same place yields the same
        // spelling. `a_worktree_reached_by_another_spelling_is_still_owned`
        // pins that invariant; if it ever stops holding, healthy worktrees
        // start being reported as drift rather than silently mismatching.
        let claims: Vec<(i64, String)> = self
            .store
            .live_sessions()?
            .into_iter()
            .chain(self.store.cleaned_sessions()?)
            .map(|session| (session.id, session.worktree_path.clone()))
            .collect();

        let mut observed = Vec::new();
        let mut complete = scan_worktree_roots(&roots, &mut observed, deadline, |root| {
            std::fs::read_dir(root)
        });

        let mut reconciled = crate::worktree_reconcile::reconcile(&observed, &claims);
        if sized {
            if let Some(deadline) = deadline {
                for entry in reconciled.iter_mut().filter(|entry| entry.unclaimed()) {
                    entry.estimated_bytes = crate::disk_headroom::directory_usage_bounded(
                        Path::new(&entry.path),
                        deadline,
                    )
                    .map(|usage| usage.bytes);
                    if entry.estimated_bytes.is_none() {
                        complete = false;
                        break;
                    }
                }
            } else if !size_unclaimed_directories(
                &mut reconciled,
                directory_size_without_following_links,
            ) {
                complete = false;
            }
        }
        let mut summary = crate::worktree_reconcile::summarise(&reconciled, roots.len());
        summary.complete = complete;
        if !complete {
            summary.sized = false;
        }
        Ok(summary)
    }

    /// The worktree roots this broker creates session worktrees in.
    ///
    /// Deliberately only these. A session may be adopted at any path --
    /// including the main checkout -- and sweeping the parent of an adopted
    /// worktree would enumerate unrelated repositories as broker drift.
    pub(in super::super) fn broker_owned_worktree_roots(
        &self,
    ) -> Result<Vec<PathBuf>, BrokerOpError> {
        let plan = self.worktree_root_plan()?;
        let mut roots = Vec::new();
        for root in [
            plan.preferred_root.clone(),
            plan.host_state_fallback_root.clone(),
            Some(plan.legacy_fallback_root),
        ]
        .into_iter()
        .flatten()
        {
            if is_real_directory(&root) && !roots.contains(&root) {
                roots.push(root);
            }
        }
        Ok(roots)
    }

    /// How long a session may go unattended before the broker treats its agent
    /// as gone, in milliseconds. `0` disables the lane.
    ///
    /// A malformed `.aethyme/broker.toml` disables abandonment rather than
    /// failing the caller. Every caller of this is a listing or status surface,
    /// and a retention typo must not make the broker unable to say what is
    /// running -- least of all when the operator is reading status precisely
    /// because something is wrong. Config errors still surface, loudly, from
    /// the retention commands that exist to report them.
    pub(in super::super) fn abandonment_window_ms(&self) -> i64 {
        crate::load_retention_policy(&self.main_root)
            .map(|policy| i64::from(policy.session_abandoned_after_hours) * 3_600_000)
            .unwrap_or(0)
    }
}
