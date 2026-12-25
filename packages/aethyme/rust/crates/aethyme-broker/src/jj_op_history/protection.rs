//! Collecting the operations a trim must keep.

use super::*;

impl Protected {
    /// Everything reachable from the heads; any missing or unreadable
    /// operation or view is an error.
    pub(crate) fn from_heads(repo: &Path) -> Result<Self, WalkError> {
        let mut protected = Self::default();
        protected.extend_from_heads(repo)?;
        Ok(protected)
    }

    fn extend_from_heads(&mut self, repo: &Path) -> Result<(), WalkError> {
        let heads = read_heads(repo)?;
        self.extend(repo, heads.iter().cloned().collect(), true)?;
        self.heads = heads;
        Ok(())
    }

    /// Also each workspace's operation with every ancestor that still
    /// exists: what JJ loads before a command in that workspace.
    pub(super) fn extend_from_workspaces(
        &mut self,
        repo: &Path,
        workspaces: &[Workspace],
    ) -> Result<(), WalkError> {
        for workspace in workspaces {
            self.extend(repo, vec![workspace.operation.clone()], false)?;
        }
        Ok(())
    }

    /// Heads and workspaces, re-read.
    pub(super) fn refresh(&mut self, repo: &Path) -> Result<(), WalkError> {
        self.extend_from_heads(repo)?;
        let workspaces = discover_workspaces(repo, &self.heads)?;
        self.extend_from_workspaces(repo, &workspaces)
    }
}
