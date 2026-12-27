//! The files and ignored paths a cleanup-resolve plan names.

use super::*;

/// One path from Git's collapsed ignored-root listing and the classification
/// assigned by the current cleanup policy.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IgnoredPath {
    pub path: String,
    pub classification: IgnoredPathClassification,
}

/// The disposition of an ignored root in the reviewed cleanup plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IgnoredPathClassification {
    DisposableDirectory,
    DisposableOutput,
    PreservedFile,
}

/// One untracked or protected ignored path the archive preserves.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedFile {
    /// Relative to the worktree root.
    pub path: String,
    pub bytes: u64,
    /// SHA-256 of the file's content, or of `symlink\0<target>` for a link.
    pub sha256: String,
    /// A symbolic link is archived as the link, never as what it points at.
    pub symlink: bool,
    /// Unix permission bits for a regular file. `None` for symlinks and on
    /// platforms that cannot represent Unix file modes.
    #[serde(default)]
    pub mode: Option<u32>,
}

/// What a confirmed resolve would preserve, and the digest that authorizes it.
pub(crate) struct CleanupResolveRetirementContext {
    pub(super) delivery_targets: Vec<String>,
    pub(super) live_checkouts: Vec<(i64, crate::auto_cleanup::ResolvedWorktreePath)>,
    pub(super) ancestry_memo: PlanAncestryMemo,
    pub(super) deadline: Option<Instant>,
}

impl CleanupResolveRetirementContext {}
