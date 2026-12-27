//! What a command reads and what is stored about a worktree.

use super::*;

/// What a command read about a worktree before it decided to scan or reuse.
pub(crate) struct Observed {
    pub(super) key: String,
    /// `<epoch>:<counter>` as the watcher last published it.
    pub(super) token: String,
    pub(super) base: String,
    pub(super) index: IndexStamp,
}

#[cfg(test)]
impl Observed {
    pub(crate) fn token(&self) -> &str {
        &self.token
    }
}

/// The identity of a worktree's index file. `git add`, `git rm --cached`
/// and `git mv` change the answer without touching the worktree's files,
/// and each of them rewrites the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct IndexStamp {
    pub(super) modified_secs: u64,
    pub(super) modified_nanos: u32,
    pub(super) len: u64,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Answer {
    pub(super) token: String,
    pub(super) base: String,
    pub(super) index: IndexStamp,
    pub(super) recorded_at_ms: u64,
    pub(super) files: Vec<String>,
}
