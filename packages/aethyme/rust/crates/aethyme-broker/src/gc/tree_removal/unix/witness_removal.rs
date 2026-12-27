//! Removing a tree that has a verified witness.

use super::*;

impl PinnedTreeRemoval {
    pub(in super::super) fn remove_with_observed_file_bytes(
        self,
        keep_until_last: Option<&str>,
        deadline: Option<Instant>,
    ) -> Result<(TreeRemoval, u64), super::super::TreeRemovalError> {
        self.remove_with_hooks_and_progress(
            keep_until_last,
            deadline,
            &mut || Ok(()),
            &mut || Ok(()),
            &mut || Ok(()),
            |_| Ok(()),
        )
        .map(|(outcome, _entries, bytes)| (outcome, bytes))
    }

    pub(in super::super) fn remove_verified_witness_with_progress_and_guard<F, M>(
        self,
        witness_name: &str,
        deadline: Option<Instant>,
        validate: F,
        before_mutation: &mut M,
    ) -> Result<(TreeRemoval, usize), super::super::TreeRemovalError>
    where
        F: FnOnce(&[u8]) -> io::Result<()>,
        M: FnMut() -> io::Result<()>,
    {
        self.remove_with_hooks_and_progress(
            Some(witness_name),
            deadline,
            &mut || Ok(()),
            &mut || Ok(()),
            before_mutation,
            validate,
        )
        .map(|(outcome, entries, _bytes)| (outcome, entries))
    }

    pub(in super::super) fn remove_verified_witness_with_progress_and_guard_refusing_special_nodes<
        F,
        M,
    >(
        mut self,
        witness_name: &str,
        deadline: Option<Instant>,
        validate: F,
        before_mutation: &mut M,
    ) -> Result<(TreeRemoval, usize), super::super::TreeRemovalError>
    where
        F: FnOnce(&[u8]) -> io::Result<()>,
        M: FnMut() -> io::Result<()>,
    {
        self.refuse_special_nodes = true;
        self.remove_with_hooks_and_progress(
            Some(witness_name),
            deadline,
            &mut || Ok(()),
            &mut || Ok(()),
            before_mutation,
            validate,
        )
        .map(|(outcome, entries, _bytes)| (outcome, entries))
    }
}
