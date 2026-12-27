//! Where session worktrees are placed.

use super::*;

pub const WORKTREE_ROOT_SCHEMA_VERSION: u32 = 1;

pub(crate) const WORKTREE_ROOT_MARKER: &str = ".aethyme-worktree-root.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeRootSource {
    HostState,
    /// `[worktrees] root` in the repository's `.aethyme/config.toml`.
    RepositoryConfig,
    EnvironmentOverride,
    LibraryOverride,
    RepositoryFallback,
}

impl WorktreeRootSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HostState => "host state",
            Self::RepositoryConfig => "repository config",
            Self::EnvironmentOverride => "environment override",
            Self::LibraryOverride => "library override",
            Self::RepositoryFallback => "repository fallback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorktreeRootPlan {
    pub schema_version: u32,
    pub repository_root: PathBuf,
    pub repository_key: String,
    pub preferred_root: Option<PathBuf>,
    pub preferred_source: Option<WorktreeRootSource>,
    /// Directory holding one subdirectory per repository key, when the layout
    /// is keyed. `None` for layouts that place worktrees directly under the
    /// configured root, where sibling directories are sessions rather than
    /// repositories and must never be swept as orphans.
    pub root_container: Option<PathBuf>,
    pub legacy_fallback_root: PathBuf,
    pub preferred_outside_repository: bool,
    /// Where new sessions go when the configured root cannot take them: the
    /// per-user host-state root. Present only for a configured root.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_state_fallback_root: Option<PathBuf>,
    /// Why the configured root cannot take a new session right now, or why
    /// the `[worktrees]` configuration was ignored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preferred_unavailable_reason: Option<String>,
    /// A captured storage context cannot be used for this repository. Unlike
    /// ordinary unavailable-root reasons, this is a fail-closed planning
    /// refusal: callers must not try another root or allocate a slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_context_refusal: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorktreePlacement {
    pub root: PathBuf,
    pub source: WorktreeRootSource,
    pub outside_repository: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct WorktreeRootMarker {
    pub(crate) schema_version: u32,
    pub(crate) repository_key: String,
    pub(crate) repository_root: PathBuf,
}
