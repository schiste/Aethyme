//! Classifying a stale session's work.

use super::*;

impl crate::Broker {
    /// The class, and whether the working tree was examined when the class
    /// depended on it. A status listing that could not finish (its deadline
    /// cut it, Git failed) answers `Unpushed`, the protective class, with
    /// `false`: the session was not examined, which must never be recorded
    /// or remembered as uncommitted work.
    pub(crate) fn stale_work_class_examined(
        &self,
        session: &crate::Session,
        tree: TreeCheck,
    ) -> (StaleWorkClass, bool) {
        let started = std::time::Instant::now();
        let (class, examined) = self.stale_work_class_uncounted(session, tree);
        crate::phase_telemetry::add(class.telemetry_name(), Duration::ZERO);
        crate::phase_telemetry::add("stale_work_classification", started.elapsed());
        (class, examined)
    }

    /// [`Self::stale_work_class`] without its counters. Evidence is read
    /// lazily, cheapest first, and only as far as it can still change the
    /// answer: refs first (HEAD, the branch tip, ancestry, remote-tracking
    /// refs); a class that is already `Unpushed`, the most protective, needs
    /// nothing more. Only a less protective class asks the working tree,
    /// because uncommitted work makes any session unpushed, and that answer
    /// is remembered per session while HEAD, the branch tip and the index
    /// are unchanged (at most [`CLEAN_CACHE_TTL_MS`]). On the busiest
    /// repository the working-tree status took ~15 s per session, 38 of 45
    /// classified sessions were unpushed anyway, and 15 were kept for the
    /// lane's deadline.
    fn stale_work_class_uncounted(
        &self,
        session: &crate::Session,
        tree: TreeCheck,
    ) -> (StaleWorkClass, bool) {
        let worktree = Path::new(&session.worktree_path);
        let repo = self.repo_handle();
        let branch_tip = repo.resolve_ref(&format!("refs/heads/{}", session.branch));
        // A park that held unsaved work keeps it in its snapshot, not on the
        // branch: closing it is the most protective class's call (the longer
        // window and the closing-soon notice), never a clean close.
        if self.parked_holds_unsaved_work(session) {
            crate::phase_telemetry::add("stale_work_classification_parked_unsaved", Duration::ZERO);
            return (StaleWorkClass::Unpushed, true);
        }
        // A checkout that is gone holds nothing beyond its branch.
        let checkout_exists = std::fs::symlink_metadata(worktree).is_ok();
        let head = if checkout_exists {
            crate::git::GitRepo::discover(worktree)
                .ok()
                .and_then(|checkout| checkout.head_commit().ok())
        } else {
            branch_tip.clone()
        };
        let class = self.stale_ref_class(session, head.clone(), branch_tip.clone());
        if class == StaleWorkClass::Unpushed || !checkout_exists {
            crate::phase_telemetry::add("stale_work_classification_refs_only", Duration::ZERO);
            return (class, true);
        }
        match self.checkout_clean_remembered(
            session,
            worktree,
            head.as_deref(),
            branch_tip.as_deref(),
            tree,
        ) {
            Some(true) => (class, true),
            Some(false) => (StaleWorkClass::Unpushed, true),
            None => (StaleWorkClass::Unpushed, false),
        }
    }
}
