//! Dirtiness under a deadline and output limits.

use super::*;

impl GitRepo {
    pub(crate) fn has_only_unstaged_tracked_deletions_until_with_limits(
        &self,
        policy: &crate::AutoCleanupPolicy,
        deadline: Instant,
        max_output_bytes: usize,
        max_path_fields: usize,
    ) -> Result<bool, GitError> {
        let entries = self.cleanup_status_entries_until_with_limits(
            deadline,
            max_output_bytes,
            max_path_fields,
            true,
        )?;
        Ok(only_unstaged_tracked_deletions(&entries, |path| {
            crate::auto_cleanup::classify_ignored(&self.root, path, policy).is_ok()
        }))
    }

    pub(crate) fn dirty_and_untracked_paths_until_with_limits(
        &self,
        deadline: Instant,
        max_output_bytes: usize,
        max_path_fields: usize,
    ) -> Result<(Vec<String>, Vec<String>), GitError> {
        let entries = self.cleanup_status_entries_until_with_limits(
            deadline,
            max_output_bytes,
            max_path_fields,
            false,
        )?;
        let mut dirty = Vec::with_capacity(entries.len());
        let mut untracked = Vec::new();
        for (status, path) in entries {
            if is_untracked_status(status) {
                untracked.push(path.clone());
            }
            dirty.push(path);
        }
        Ok((dirty, untracked))
    }

    pub(crate) fn untracked_paths_until_with_limits(
        &self,
        deadline: Instant,
        max_output_bytes: usize,
        max_path_fields: usize,
    ) -> Result<Vec<String>, GitError> {
        self.dirty_and_untracked_paths_until_with_limits(
            deadline,
            max_output_bytes,
            max_path_fields,
        )
        .map(|(_, untracked)| untracked)
    }

    pub(crate) fn is_dirty_until_with_limits(
        &self,
        deadline: Instant,
        max_output_bytes: usize,
        max_path_fields: usize,
    ) -> Result<bool, GitError> {
        self.dirty_and_untracked_paths_until_with_limits(
            deadline,
            max_output_bytes,
            max_path_fields,
        )
        .map(|(dirty, _)| !dirty.is_empty())
    }
}
