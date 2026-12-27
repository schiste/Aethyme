//! The recorded scratch directory of a session.

use super::*;

/// What the broker recorded about one scratch directory it created.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ScratchRecord {
    pub(crate) session_id: i64,
    /// The worktree pool (canonical when created) holding the container.
    pub(crate) pool: PathBuf,
    /// The directory's name inside the container.
    pub(crate) entry: String,
    pub(crate) device: u64,
    pub(crate) inode: u64,
    pub(crate) created_ms: i64,
    /// Replaced by a fresh directory (`start --reuse`): retired even while
    /// the session stays open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) superseded: bool,
    /// Why the last retirement attempt kept it, and how many attempts kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) keep: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) attempts: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl ScratchRecord {
    /// The directory's path.
    pub(crate) fn path(&self) -> PathBuf {
        self.pool.join(SCRATCH_CONTAINER).join(&self.entry)
    }

    /// The key records are stored under: the path, as text.
    pub(crate) fn key(&self) -> String {
        self.path().to_string_lossy().into_owned()
    }
}

/// Every recorded scratch directory of a repository, by [`ScratchRecord::key`].
pub(crate) type ScratchRecords = BTreeMap<String, ScratchRecord>;
