//! Removing a pinned tree under a guard.

use super::*;

impl PinnedTreeRemoval {
    #[cfg(test)]
    pub(in super::super) fn remove<F>(
        self,
        keep_until_last: Option<&str>,
        deadline: Option<Instant>,
        before_directory_open: &mut F,
    ) -> io::Result<TreeRemoval>
    where
        F: FnMut() -> io::Result<()>,
    {
        self.remove_with_hooks(
            keep_until_last,
            deadline,
            before_directory_open,
            &mut || Ok(()),
        )
    }

    pub(in super::super) fn remove_with_progress_and_guard<M>(
        self,
        keep_until_last: Option<&str>,
        deadline: Option<Instant>,
        before_mutation: &mut M,
    ) -> Result<(TreeRemoval, usize), super::super::TreeRemovalError>
    where
        M: FnMut() -> io::Result<()>,
    {
        self.remove_with_hooks_and_progress(
            keep_until_last,
            deadline,
            &mut || Ok(()),
            &mut || Ok(()),
            before_mutation,
            |_| Ok(()),
        )
        .map(|(outcome, entries, _bytes)| (outcome, entries))
    }

    pub(in super::super) fn remove_with_progress_and_observed_file_bytes_and_guard<M>(
        self,
        keep_until_last: Option<&str>,
        deadline: Option<Instant>,
        before_mutation: &mut M,
    ) -> Result<(TreeRemoval, usize, u64), super::super::TreeRemovalError>
    where
        M: FnMut() -> io::Result<()>,
    {
        self.remove_with_hooks_and_progress(
            keep_until_last,
            deadline,
            &mut || Ok(()),
            &mut || Ok(()),
            before_mutation,
            |_| Ok(()),
        )
    }

    pub(in super::super) fn remove_trusting_listing_types_with_guard<M>(
        mut self,
        deadline: Option<Instant>,
        before_mutation: &mut M,
    ) -> Result<(TreeRemoval, usize), super::super::TreeRemovalError>
    where
        M: FnMut() -> io::Result<()>,
    {
        self.trust_listing_types = true;
        self.remove_with_hooks_and_progress(
            None,
            deadline,
            &mut || Ok(()),
            &mut || Ok(()),
            before_mutation,
            |_| Ok(()),
        )
        .map(|(outcome, entries, _bytes)| (outcome, entries))
    }
}
