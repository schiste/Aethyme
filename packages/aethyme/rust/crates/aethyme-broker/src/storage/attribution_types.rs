//! What attribution reports.

use super::*;

pub const STORAGE_ATTRIBUTION_SCHEMA_VERSION: u32 = 1;

/// Whether one host worktree root with no ownership marker can be proved to
/// belong to the invoking repository, and whether this run recorded it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageAttribution {
    pub root: PathBuf,
    pub attributable: bool,
    /// True only when this run wrote the marker.
    pub marked: bool,
    /// Git worktrees under the root that this repository has registered.
    pub registered_worktree_count: usize,
    pub reason: String,
}

/// `broker gc storage attribute`: the host roots with no ownership marker,
/// judged against the invoking repository (#257).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageAttributionReport {
    pub schema_version: u32,
    pub storage_root: PathBuf,
    pub repository_root: PathBuf,
    pub repository_key: String,
    /// Whether markers were written (`--apply`) or only reported.
    pub applied: bool,
    pub roots: Vec<StorageAttribution>,
}

/// The invoking repository as attribution evidence: its host-storage key and
/// every worktree path its Git registrations name.
pub(super) struct ThisRepository {
    pub(super) main_root: PathBuf,
    pub(super) key: String,
    pub(super) registered: BTreeSet<PathBuf>,
}

impl ThisRepository {
    pub(super) fn observe(main_root: &Path) -> Result<Self, StorageError> {
        let repo = GitRepo::discover(main_root)?;
        let key = crate::host_state::repository_key(main_root, Some(&repo.git_common_dir()?));
        let registered = repo
            .worktree_paths()?
            .iter()
            .map(|path| normalise(path))
            .collect();
        Ok(Self {
            main_root: normalise(main_root),
            key,
            registered,
        })
    }
}

pub(super) enum Attribution {
    ThisRepository { registered: usize },
    Unattributable(String),
}
