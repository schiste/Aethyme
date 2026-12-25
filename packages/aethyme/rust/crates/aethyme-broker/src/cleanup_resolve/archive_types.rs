//! What listing and owning recovery archives returns.

use super::*;

/// The complete manifest shape the broker has written. Unknown fields are
/// refused so a newer archive cannot be treated as empty by an older reader.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredManifest {
    pub(super) schema_version: u32,
    pub(super) created_at_ms: i64,
    #[serde(default)]
    pub(super) minimum_archive_retention_ms: Option<u64>,
    #[serde(default)]
    pub(super) retirement_record_sha256: Option<String>,
    pub(super) aethyme_version: String,
    pub(super) repository: String,
    pub(super) session_id: i64,
    pub(super) task: Option<String>,
    pub(super) worktree_path: String,
    pub(super) branch_ref: String,
    #[serde(default)]
    pub(super) branch_tip: Option<String>,
    #[serde(default)]
    pub(super) checkout_branch_ref: Option<String>,
    #[serde(default)]
    pub(super) checkout_branch_tip: Option<String>,
    #[serde(default)]
    pub(super) recovery_root_proofs_sha256: Option<String>,
    #[serde(default)]
    pub(super) recovery_root_proofs: Option<Vec<RecoveryRootProof>>,
    #[serde(default)]
    pub(super) delivery_targets_sha256: Option<String>,
    #[serde(default)]
    pub(super) prerequisite_refs: Option<Vec<RecoveryArchivePrerequisiteRef>>,
    pub(super) disposition: String,
    pub(super) head: String,
    pub(super) base: Option<String>,
    pub(super) delivery_targets: Vec<String>,
    pub(super) landing: serde_json::Value,
    pub(super) bundle: Option<String>,
    #[serde(default)]
    pub(super) bundle_bytes: Option<u64>,
    #[serde(default)]
    pub(super) bundle_sha256: Option<String>,
    pub(super) unlanded_commits: Vec<String>,
    pub(super) staged_patch: StoredPatch,
    pub(super) unstaged_patch: StoredPatch,
    pub(super) untracked_directory: String,
    pub(super) untracked_files: Vec<ArchivedFile>,
    /// Absent in archive schemas v1 through v3. `None` in schemas v2 through
    /// v4 is incomplete and therefore cannot establish that ignored data is absent.
    #[serde(default)]
    pub(super) ignored_directory: Option<String>,
    #[serde(default)]
    pub(super) ignored_paths: Option<Vec<IgnoredPath>>,
    #[serde(default)]
    pub(super) ignored_files: Option<Vec<ArchivedFile>>,
    #[serde(default)]
    pub(super) ignored_policy_sha256: Option<String>,
    #[serde(default)]
    pub(super) plan_digest: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredPatch {
    pub(super) file: String,
    pub(super) bytes: u64,
    pub(super) sha256: String,
}

/// An archive the broker can vouch for: this repository wrote it, for a
/// session this repository records.
#[derive(Debug)]
pub(crate) struct OwnedRecoveryArchive {
    pub path: PathBuf,
    pub session_id: i64,
    pub head: String,
    /// Every exact recovery root that must reach a current delivery target before GC can call the archive redundant.
    pub recovery_roots: Vec<RecoveryRootProof>,
    pub created_at_ms: i64,
    /// Immutable minimum archive age copied from the reviewed retirement plan.
    pub minimum_archive_retention_ms: Option<u64>,
    /// Exact repository-local refs retaining incremental-bundle prerequisites.
    /// These may only be removed after the complete archive tree is removed.
    pub prerequisite_refs: Vec<RecoveryArchivePrerequisiteRef>,
    /// Captured v6 archive identity used to validate the exact ref namespace.
    pub retirement_digest: Option<String>,
    pub prerequisite_targets: Vec<String>,
    /// Staged, unstaged, untracked or protected ignored changes -- work no
    /// commit carries, so no delivery target can ever hold it.
    pub holds_uncommitted: bool,
}

/// This repository's archive directory and what is in it.
#[derive(Debug)]
pub(crate) struct RecoveryArchiveScan {
    pub root: PathBuf,
    /// The pool-side directory, when a pool is bound and identified.
    pub pool_root: Option<PathBuf>,
    /// The directories on storage roots (`[placement]`) that exist.
    pub storage_roots: Vec<PathBuf>,
    pub owned: Vec<OwnedRecoveryArchive>,
    /// Everything else, with why the broker cannot vouch for it.
    pub unowned: Vec<(PathBuf, String)>,
    /// How many of the first `unowned` entries are archive directories whose
    /// own listing failed: what is in them is in no other field.
    pub root_failures: usize,
    /// Entries not classified because the scan reached its deadline.
    pub skipped_by_budget: usize,
    /// Those entries, in the order a resumed listing would reach them.
    pub not_listed: Vec<PathBuf>,
    /// The last entry the rotation classified: where an interrupted listing
    /// resumes. Never an entry classified ahead of it.
    pub last_listed: Option<PathBuf>,
    /// Entries classified ahead of the rotation (no size known yet).
    pub listed_first: usize,
}

/// How much of an archive [`Broker::owned_recovery_archive_with`] proves.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ArchiveProof {
    /// Manifest, identity, repository and session record only: cheap
    /// metadata for listing, sizing and classifying. Never enough to
    /// delete or restore on.
    Metadata,
    /// The whole tree, its integrity records, bundle and refs, before the
    /// archive's content is relied on or destroyed.
    Full { deadline: Option<Instant> },
}

#[cfg(test)]
pub(super) fn listing_stopped_for_test(listed: usize) -> bool {
    LISTING_STOPS_AFTER_FOR_TEST.with(|stop| stop.get().is_some_and(|stop| listed >= stop))
}

#[cfg(not(test))]
pub(super) fn listing_stopped_for_test(_listed: usize) -> bool {
    false
}

/// Whether an archive, by path, already has a usable size.
pub(super) type HasSize<'a> = &'a dyn Fn(&Path) -> bool;

/// The listing's share of what its deadline leaves once the directory
/// entries are read, as `(numerator, denominator)`; the rest is for the
/// caller's size walks. A listing that used it all left none, so nothing it
/// reached was ever walked until some listing completed.
pub(super) const LISTING_SHARE: (u32, u32) = (3, 4);

/// The part of that share, of the same whole, that entries with no size yet
/// may use ahead of the rotation: the rotation always keeps the larger part.
pub(super) const LISTING_FIRST_SHARE: (u32, u32) = (1, 4);
