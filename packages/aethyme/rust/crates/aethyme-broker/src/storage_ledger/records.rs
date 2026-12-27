//! Roots, entries and the walk over them.

use super::*;

/// One root Aethyme writes in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Root {
    pub path: PathBuf,
    pub kind: RootKind,
    /// Worktree roots: the main checkouts of the repositories whose
    /// configured worktree root it is.
    #[serde(default)]
    pub repositories: Vec<PathBuf>,
}

impl Root {
    pub fn new(path: &Path, kind: RootKind) -> Self {
        Self {
            path: path.to_path_buf(),
            kind,
            repositories: Vec::new(),
        }
    }

    /// Whether a command running in `cwd` writes to this root: always for
    /// the host state and cache; for a worktree root only from inside it or
    /// from one of its repositories.
    pub fn written_from(&self, cwd: Option<&Path>) -> bool {
        match self.kind {
            RootKind::WorktreeRoot => cwd.is_some_and(|cwd| {
                cwd.starts_with(&self.path)
                    || self
                        .repositories
                        .iter()
                        .any(|repository| cwd.starts_with(repository))
            }),
            _ => true,
        }
    }
}

/// One measured child of an entry (an archive, a gate cache key, an index).
/// Two-level classes name it `<group>/<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Child {
    pub name: String,
    pub bytes: u64,
    /// The most recent change inside it; 0 when unknown.
    pub newest_ms: u64,
    /// Its own status-change time; 0 when unknown.
    #[serde(default)]
    pub ctime_ms: u64,
    /// Recovery archives: the manifest's creation time and minimum
    /// retention.
    #[serde(default)]
    pub created_ms: Option<u64>,
    #[serde(default)]
    pub min_retention_ms: Option<u64>,
    /// Recovery archives: the session the manifest names.
    #[serde(default)]
    pub session_id: Option<i64>,
    /// Recovery archives: an owner's keep marker exempts it from expiry.
    #[serde(default)]
    pub kept: bool,
}

/// A walk in progress, persisted so the next pass resumes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Walk {
    /// Children not started yet.
    pub children_left: Vec<String>,
    /// The child being walked, its pending paths and what was found so far.
    pub current: Option<String>,
    pub pending: Vec<PathBuf>,
    pub usage: Usage,
    pub done: Vec<Child>,
    /// Bytes of the foreign entries walked so far ([`FOREIGN_CHILD`]).
    #[serde(default)]
    pub foreign_bytes: u64,
}

/// One top-level entry of a root, as last measured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub root: PathBuf,
    pub root_kind: RootKind,
    pub name: String,
    pub class: Class,
    /// The volume (device) the root is on.
    pub device: u64,
    /// Meaningful only when `measured`.
    pub bytes: u64,
    pub measured: bool,
    pub entries: u64,
    pub oldest_ms: u64,
    pub newest_ms: u64,
    /// 0 until first measured.
    pub measured_at_ms: u64,
    /// Kept for classes that are evicted child by child.
    #[serde(default)]
    pub children: Vec<Child>,
    /// A walk the deadline interrupted.
    #[serde(default)]
    pub walk: Option<Walk>,
    /// Recovery archives: bytes of the entries under the directory that are
    /// not archives ([`foreign_archive_entries`]), counted into `bytes` so
    /// the class total matches the disk, never evicted.
    #[serde(default)]
    pub foreign_bytes: u64,
}

impl Item {
    pub fn path(&self) -> PathBuf {
        self.root.join(&self.name)
    }
}
