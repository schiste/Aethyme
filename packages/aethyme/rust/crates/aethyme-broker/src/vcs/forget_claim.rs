//! Holding the locks while one workspace is forgotten in jj.

use super::*;

impl<'a> WorkspaceForget<'a> {
    pub(super) fn acquire(root: &'a Path, name: &'a str, wait: Duration) -> Result<Self, String> {
        let lock = acquire(root, "workspace forget", Patience::Total(wait))?;
        Ok(Self {
            root,
            name,
            _lock: lock,
        })
    }

    /// Waits a moment, no more: the caller holds the lifecycle lock. After
    /// one such wait in vain this process does not wait again for
    /// [`retirement_wait::JJ_RETIREMENT_WAIT_PAUSE`], so a stuck holder costs a cleanup pass
    /// that moment once a minute, and a lane process that runs for an hour
    /// does not refuse every later checkout for one busy moment.
    pub(crate) fn try_retirement(root: &'a Path, branch: &'a str) -> Result<Self, String> {
        static WAITED_IN_VAIN: Mutex<Option<Instant>> = Mutex::new(None);
        let last = WAITED_IN_VAIN.lock().ok().and_then(|at| *at);
        let wait = retirement_lock_wait(last.map(|at| at.elapsed()));
        let admitted = Self::acquire(root, session_workspace_name(branch)?, wait);
        if admitted.is_err()
            && !wait.is_zero()
            && let Ok(mut at) = WAITED_IN_VAIN.lock()
        {
            *at = Some(Instant::now());
        }
        admitted
    }

    /// `--ignore-working-copy`: forgetting another workspace never needs a
    /// snapshot of the canonical checkout. With the snapshot, every forget
    /// the retirement lane and cleanup made on the busiest repository failed
    /// (20 of 20 in one morning), while the orphan lane's
    /// `--ignore-working-copy` forgets in the same worker all succeeded.
    ///
    /// Run from the registrar workspace when there is one: in the canonical
    /// checkout the forget exports refs, which opens every linked worktree.
    pub(crate) fn forget(self) -> Result<(), String> {
        run_jj_in_canonical_checkout(
            &crate::jj_registrar::directory(self.root),
            &[
                "--ignore-working-copy",
                "workspace",
                "forget",
                "--",
                self.name,
            ],
        )
        .map(|_| ())
    }
}
