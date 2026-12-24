//! Acquiring a pooled slot.

use super::*;

impl ExactTreeVerificationSlot {
    /// One of `size` stable slots, so up to `size` verifications run at once.
    ///
    /// A single repository-wide slot made merge verification strictly serial:
    /// measured at a flat ~8.6 submissions per hour whatever the number of
    /// submitting sessions, because gates ran sequentially inside one lock.
    /// Nothing about a slot requires two *different* verifications to share a
    /// directory -- each needs a stable, complete, non-nested checkout of its
    /// own tree.
    ///
    /// A fixed pool rather than one directory per commit, for two reasons.
    /// Each slot keeps a stable path, which is what lets build tools reuse
    /// path-sensitive fingerprints from one verification to the next; a fresh
    /// path per merge commit makes every verification start cold, and a merge
    /// commit is new on every submission even when the tree is not. And the
    /// set of directories stays bounded instead of growing by one lock file
    /// per verification forever.
    ///
    /// Slot 0 is the plain `namespace` placement, so the checkout every
    /// existing installation keeps warm stays the first one used. A free slot
    /// is taken without waiting; when all are busy this polls until one is
    /// released. Locks are `flock`s, so a holder that dies releases its slot.
    #[cfg(test)]
    pub(crate) fn acquire_pooled(
        main_root: &Path,
        namespace: &str,
        size: usize,
    ) -> Result<Self, BrokerOpError> {
        Self::acquire_pooled_reporting(main_root, namespace, size, Duration::MAX, &mut |_| {})
    }

    /// [`Self::acquire_pooled`], calling `on_wait` with the time waited as
    /// soon as every slot is found busy and then every `report_every` until
    /// one frees, so a caller can say it is queued instead of looking hung.
    #[cfg(test)]
    pub(crate) fn acquire_pooled_reporting(
        main_root: &Path,
        namespace: &str,
        size: usize,
        report_every: Duration,
        on_wait: &mut dyn FnMut(Duration),
    ) -> Result<Self, BrokerOpError> {
        let root_plan = default_worktree_root_plan(main_root);
        Self::acquire_pooled_reporting_with_worktree_root_plan(
            main_root,
            namespace,
            size,
            &root_plan,
            report_every,
            on_wait,
        )
    }

    pub(crate) fn acquire_pooled_reporting_with_worktree_root_plan(
        main_root: &Path,
        namespace: &str,
        size: usize,
        root_plan: &crate::WorktreeRootPlan,
        report_every: Duration,
        on_wait: &mut dyn FnMut(Duration),
    ) -> Result<Self, BrokerOpError> {
        Self::acquire_pooled_until(
            main_root,
            namespace,
            size,
            root_plan,
            report_every,
            &mut |waited, report| {
                if report {
                    on_wait(waited);
                }
                false
            },
        )
        .map(|slot| slot.expect("this slot acquisition never redirects"))
    }
}
