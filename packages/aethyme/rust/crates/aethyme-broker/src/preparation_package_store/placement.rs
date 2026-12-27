//! Placing the shared store.

use super::*;

/// What one preparation used for package storage, and what it cost the
/// worktree volume. Persisted with the preparation record and exposed by
/// `submit prepare status --json`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PackageStoreReport {
    /// The directory holding the manager stores (`pnpm-store`, `npm-cache`,
    /// `uv-cache`, `pip-cache`).
    pub path: PathBuf,
    pub scope: PackageStoreScope,
    pub key: PackageStoreKey,
    /// Every runtime the preparation digest keyed on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtimes: Vec<RuntimeIdentity>,
    /// Whether the store and the checkout share a volume; `None` when it
    /// could not be determined. Sharing is impossible when this is false.
    pub same_volume: Option<bool>,
    pub import_method: PackageImportMethod,
    /// Store names linked from this digest directory to the shared store in
    /// this run (`$AETHYME_PREPARE_CACHE_DIR/<name>` compatibility).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compatibility_links: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_free_bytes_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_free_bytes_after: Option<u64>,
    /// Best effort: the worktree volume's free-space drop across all steps.
    /// Other writers on the volume add to it, and freed space hides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_bytes_allocated: Option<u64>,
    /// Which cache root this preparation used and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_root_placement: Option<CacheRootPlacement>,
    /// What sharing the prepared outputs by clone did, and the bytes the
    /// checkout's outputs still own alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_share: Option<super::super::output_share::OutputShareReport>,
}

/// Where the repository-shared cache root was placed for one preparation.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CacheRootPlacement {
    /// `[shared_cache] root` as configured (`auto` when omitted).
    pub configured: super::super::SharedCacheRoot,
    /// Where the root is: `host` or `worktree_volume`.
    pub resolved: super::super::SharedCacheRoot,
    /// Why `auto` resolved as it did, or why the worktree volume was not
    /// usable.
    pub reason: String,
}

/// The platform component of the store key, `<os>-<arch>`.
pub(crate) fn platform_component() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The repository-wide store directory for the digest directory `cache_dir`
/// (`<cache root>/<repository>/<digest>`):
/// `<cache root>/<repository>/packages/<os>-<arch>`.
pub(crate) fn shared_store_root(cache_dir: &Path) -> Option<PathBuf> {
    cache_dir.parent().map(|repository| {
        repository
            .join(SHARED_PACKAGE_STORE_DIR)
            .join(platform_component())
    })
}
