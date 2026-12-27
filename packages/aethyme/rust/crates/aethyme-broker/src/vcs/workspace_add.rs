//! Adding a jj workspace.

use super::*;

impl VcsBackend {
    /// Materialize a workspace after the caller has verified colocation.
    pub(crate) fn add_workspace(
        self,
        repository_root: &Path,
        name: &str,
        destination: &Path,
        revision: &str,
    ) -> Result<(), String> {
        self.add_workspace_within(
            repository_root,
            name,
            destination,
            revision,
            JJ_ADD_LOCK_WAIT,
        )
    }

    /// [`Self::add_workspace`] giving up after `wait` behind one holder of the
    /// workspace lock with an error naming it, instead of queueing without end.
    pub(crate) fn add_workspace_within(
        self,
        repository_root: &Path,
        name: &str,
        destination: &Path,
        revision: &str,
        wait: Duration,
    ) -> Result<(), String> {
        if self == Self::GitOnly {
            return Err("JJ workspace requested while the Git-only backend is active".into());
        }
        let path = destination
            .to_str()
            .ok_or_else(|| "JJ workspace destination is not valid UTF-8".to_string())?;
        crate::jj_workspace_add::add(repository_root, name, path, revision, wait)
    }
}
