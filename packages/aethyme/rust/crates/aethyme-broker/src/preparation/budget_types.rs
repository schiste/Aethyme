//! The shared cache budget and its modes.

use super::*;

/// Byte budget for the repository-shared preparation cache.
///
/// A shared cache is keyed by preparation digest, so a repository whose
/// lockfile changes between branches accumulates one store directory per
/// distinct input set. This setting is a pre-run rotation threshold, not a
/// write quota: a preparation step can exceed it, and active entries remain
/// protected while in use. Disabling the threshold preserves the historical
/// behavior, but does not bound growth across distinct inputs or clones.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SharedCacheBudget {
    /// Rotate this repository's shared cache above this many logical bytes.
    /// Omission or zero means 8 GiB; the store is never unbounded.
    #[serde(default = "default_shared_cache_max_bytes")]
    pub max_bytes: u64,
    /// Select the cache filesystem. `auto` (the default) uses the host root
    /// when it shares the checkout's volume and the worktree-volume root
    /// otherwise; `host` keeps the host root; worktree-volume uses the
    /// selected session's Aethyme-owned placement root. An explicit operator
    /// root was captured wins over all three.
    #[serde(default, serialize_with = "serialize_shared_cache_root")]
    pub root: SharedCacheRoot,
    /// How many sessions may run their preparation steps against this
    /// repository's shared cache at once. Omission means 1: every
    /// preparation holds the cache alone, as before 2026-11-11. A larger
    /// value is a statement about the repository's own commands, that they
    /// tolerate another copy of themselves writing the same cache directory
    /// (package-manager download stores do); rotation, sweeps and recovery
    /// still wait for every running preparation and then hold it alone.
    #[serde(
        default = "default_shared_cache_max_concurrent",
        skip_serializing_if = "is_default_shared_cache_max_concurrent"
    )]
    pub max_concurrent: u32,
    /// Where package-manager stores live. Omission means `repository`: one
    /// content-addressed store per repository, platform and manager, shared
    /// by every input set. `per_input` keys the stores by the preparation
    /// digest instead, so each distinct input set downloads and imports its
    /// packages afresh; choose it only for explicit isolation.
    #[serde(
        default,
        skip_serializing_if = "package_store::PackageStoreScope::is_repository"
    )]
    pub package_store: package_store::PackageStoreScope,
}

/// The most sessions `[shared_cache] max_concurrent` can admit at once.
pub(crate) const SHARED_CACHE_MAX_CONCURRENT: u32 = 6;

/// Units in a repository's shared-cache user pool. A preparation that shares
/// the cache holds `SHARED_CACHE_USER_UNITS / max_concurrent` of them and
/// anything that needs the cache alone holds all of them, so the two exclude
/// each other without either knowing the other's configuration. 60 divides
/// evenly by every allowed `max_concurrent`.
pub(super) const SHARED_CACHE_USER_UNITS: u32 = 60;

/// How long a completed budget check stands before a sharing preparation
/// takes the cache alone to repeat it, if the cache happens to be free.
pub(super) const SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS: i64 = 60 * 60 * 1000;

/// Past this age every sharing preparation waits for the cache alone, so a
/// host that is never idle still measures its cache once a day.
pub(super) const SHARED_CACHE_BUDGET_CHECK_OVERDUE_MS: i64 = 24 * 60 * 60 * 1000;

/// Bounds for the unfinished-rotation probe a sharing preparation runs once
/// it holds its share of the cache.
pub(super) const SHARED_CACHE_ROTATION_PROBE_BUDGET: Duration = Duration::from_secs(2);

pub(super) const SHARED_CACHE_ROTATION_PROBE_MAX_ENTRIES: usize = 4096;

/// When a cache root's last budget check completed, in the repository's
/// broker metadata; the suffix is a digest of the cache root.
pub(super) const SHARED_CACHE_BUDGET_CHECKED_KEY_PREFIX: &str =
    "preparation.shared_cache_budget_checked_at_ms.";

fn default_shared_cache_max_concurrent() -> u32 {
    1
}

fn is_default_shared_cache_max_concurrent(value: &u32) -> bool {
    *value == default_shared_cache_max_concurrent()
}

impl Default for SharedCacheBudget {
    fn default() -> Self {
        Self {
            max_bytes: default_shared_cache_max_bytes(),
            root: SharedCacheRoot::default(),
            max_concurrent: default_shared_cache_max_concurrent(),
            package_store: package_store::PackageStoreScope::default(),
        }
    }
}
