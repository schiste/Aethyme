//! Names and limits of what a recovery archive holds.

use super::*;

pub(super) const AUTO_COMPACTION_STAGING_RESERVE: Duration = Duration::from_secs(10);

pub(super) const MAX_RECOVERY_BUNDLE_BYTES: u64 = 1024 * 1024 * 1024;

pub(super) const MAX_RECOVERY_BUNDLE_STDERR_BYTES: usize = 64 * 1024;

pub(super) const MAX_RECOVERY_BUNDLE_METADATA_OUTPUT_BYTES: usize = 64 * 1024;

pub(super) const MAX_RECOVERY_ARCHIVE_PREREQUISITE_REFS: usize = 128;

/// Directory beneath the host state directory holding one subdirectory of
/// archives per repository.
pub(super) const RECOVERY_ARCHIVE_DIRECTORY: &str = "recovery-archives";

/// The broker-owned directory beside a pool's checkouts holding the
/// retirement lane's archives, one subdirectory per repository key. Pool
/// scanners treat dot-named entries as infrastructure and never as
/// checkouts.
pub(crate) const POOL_RECOVERY_ARCHIVE_DIRECTORY: &str = ".aethyme-recovery-archives";

/// The marker naming the repository a pool archive directory belongs to.
pub(super) const POOL_RECOVERY_ARCHIVE_MARKER: &str = ".aethyme-recovery-archives-root.json";

pub(super) const BUNDLE_FILE: &str = "commits.bundle";

pub(super) const STAGED_PATCH_FILE: &str = "staged.patch";

pub(super) const UNSTAGED_PATCH_FILE: &str = "unstaged.patch";

pub(super) const UNTRACKED_DIRECTORY: &str = "untracked";

pub(super) const IGNORED_DIRECTORY: &str = "ignored";

pub(crate) const MANIFEST_FILE: &str = "manifest.json";

pub(super) const README_FILE: &str = "README.md";

pub(super) const MAX_RECOVERY_README_BYTES: u64 = 64 * 1024;

pub(super) const MAX_WORKTREE_SPECIAL_SCAN_ENTRIES: usize = 250_000;

pub(super) const MAX_WORKTREE_SPECIAL_SCAN_DEPTH: usize = 128;
