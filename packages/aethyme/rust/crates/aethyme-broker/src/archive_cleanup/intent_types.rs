//! The archive-cleanup intent record and its bounds.

use super::*;

pub(crate) const ARCHIVE_CLEANUP_INTENT_SCHEMA_VERSION: u32 = 1;

/// Bump this when residual path or disposable-directory interpretation changes.
pub(crate) const ARCHIVE_CLEANUP_POLICY_VERSION: u32 = 2;

pub(super) const MAX_INTENT_FILE_BYTES: u64 = 32 * 1024 * 1024;

pub(super) const MAX_RESIDUAL_ENTRIES: usize = 50_000;

pub(super) const MAX_RESIDUAL_PATH_BYTES: usize = 2 * 1024 * 1024;

pub(super) const MAX_RELATIVE_PATH_BYTES: usize = 4096;

pub(super) const MAX_DISPOSABLE_ROOTS: usize = 50_000;

pub(super) const MAX_RELATIVE_PATH_COMPONENTS: usize = 256;

pub(super) const MAX_TOTAL_PATH_COMPONENTS: usize = 500_000;

pub(super) const MAX_IDENTITY_STRING_BYTES: usize = 256 * 1024;

pub(super) const INTENT_DIRECTORY_RELATIVE: &str = ".aethyme/run/archive-cleanup-intents";

/// Immutable bindings captured before any archived worktree removal starts.
///
/// The record is deliberately separate from the recovery archive directory,
/// so writing it cannot change the archive manifest or its verified file set.
///
/// The `*_device` fields are mount-scoped: macOS renumbers an external volume
/// when it returns in another disk slot. Today nothing compares them: no
/// production code writes an intent, and the only reader refuses cleanup
/// whenever an intent exists, whatever it records. A recovery consumer that
/// later compares them with live objects must go through
/// `volume_identity::same_volume` with a volume UUID recorded at write time,
/// as the other durable identity records do, instead of comparing devices
/// exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArchiveCleanupIntent {
    pub(crate) schema_version: u32,
    pub(crate) policy_version: u32,
    pub(crate) session_id: i64,
    pub(crate) repository_key: String,
    pub(crate) repository_root: String,
    pub(crate) worktree_path: String,
    pub(crate) branch_ref: String,
    pub(crate) branch_tip: String,
    pub(crate) head: String,
    pub(crate) plan_digest: String,
    pub(crate) archive_path: String,
    pub(crate) archive_manifest_sha256: String,
    pub(crate) ignored_policy_sha256: String,
    pub(crate) root_generation_sha256: String,
    pub(crate) worktree_device: u64,
    pub(crate) worktree_inode: u64,
    pub(crate) git_pointer_device: u64,
    pub(crate) git_pointer_inode: u64,
    pub(crate) git_admin_path: String,
    pub(crate) git_admin_device: u64,
    pub(crate) git_admin_inode: u64,
    pub(crate) git_common_path: String,
    pub(crate) git_common_device: u64,
    pub(crate) git_common_inode: u64,
    pub(crate) mount_identity_sha256: String,
    /// Only policy-classified ignored directories may be omitted from the
    /// residual snapshot. Standalone ignored files must remain explicit.
    pub(crate) disposable_ignored_directory_roots: Vec<String>,
    /// Complete pre-removal snapshot of the entries that must be retained.
    pub(crate) residual_entries: Vec<ArchiveCleanupResidualEntry>,
}

/// One non-disposable entry captured from the worktree before removal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArchiveCleanupResidualEntry {
    /// Normalized, slash-separated path relative to the worktree root.
    pub(crate) path: String,
    pub(crate) kind: ArchiveCleanupResidualKind,
    pub(crate) device: u64,
    pub(crate) inode: u64,
    pub(crate) mode: u32,
    pub(crate) bytes: u64,
    /// SHA-256 of regular-file bytes or symlink target bytes. Directories
    /// have no content digest; their children are separate entries.
    pub(crate) sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ArchiveCleanupResidualKind {
    RegularFile,
    Symlink,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IntentWriteError {
    Invalid(String),
    Existing,
    Io(String),
}
