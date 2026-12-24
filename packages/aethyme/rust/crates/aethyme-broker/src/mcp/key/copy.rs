use super::*;

impl CopyChoice {
    /// The root that paths in the key are written relative to.
    pub(super) fn copy_root(&self) -> Option<&Path> {
        match self.kind {
            CopyKind::Stable => self.stable_root.as_deref(),
            CopyKind::Worktree => self.session_worktree.as_deref(),
        }
    }
}

impl std::fmt::Debug for EnvValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EnvValues({} variables, values redacted)", self.0.len())
    }
}
