//! Content-addressed builds and provision templates (#1219).
//!
//! **Builds.** A component's `build` whose output is cacheable (`build_output`,
//! or `serve_dir` for `static`) and that declares `cache_inputs` is keyed by
//! an input digest: the component, its command, its `env`, the values of
//! `pass_env` and `cache_env`, the content of every tracked or
//! untracked-but-not-ignored file matching `cache_inputs` (globset, like
//! rules; a deleted file, a symlink or a submodule counts by what it is), and
//! the OS and architecture. A cached build runs with exactly those inputs:
//! none of the environment's own bindings (`AETHYME_ENV_*` ports, namespace,
//! receipts), which differ per worktree and would otherwise be baked into an
//! output served to every other worktree. The output is stored once per
//! (repository, component, digest) and shared by every worktree and clone; a
//! hit is materialised with a copy-on-write clone where the filesystem
//! supports it (`cp -c` on APFS, `--reflink=auto` on Linux). The output path
//! must be a subdirectory of the worktree (validated): it is replaced on a
//! hit.
//!
//! **Templates.** A component with `template`, `template_destroy` and
//! `template_inputs` gets a template per digest of those inputs. Aethyme
//! never clones databases; it guarantees the template for the digest exists
//! before `provision` runs and passes `AETHYME_ENV_TEMPLATE_ID`. Templates
//! live outside Aethyme (in a database server), so eviction runs the
//! component's `template_destroy`, with the component's `env` and `pass_env`
//! and the hook timeout, in the cache's own directory: it must not depend on
//! a worktree, which may be long gone by then.
//!
//! **Coalescing and use.** Building, ensuring and evicting one digest all run
//! under one exclusive host key (`aethyme-env-build|template:<repository>:
//! <component>:<digest>`), so concurrent builders run it once and prune
//! never evicts an entry while it is being made. An environment records each
//! entry it uses under that key, before relying on it; prune keeps every
//! entry a live environment uses, and when it cannot tell what a live
//! environment uses, it evicts nothing.
//!
//! The cache lives in `<host state>/environments/cache/`, bounded by
//! [`DEFAULT_CACHE_MAX_BYTES`] (`AETHYME_ENV_CACHE_MAX_BYTES`); `env cache
//! prune` evicts least recently used entries no live environment uses.
//! `broker gc plan` reports a repository's part of it and proposes the builds
//! prune would evict, and `gc apply` evicts each through the same key and use
//! check, and only if nobody used it since the plan (#1275).

use super::compile::CompiledComponent;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod build_jobs;
mod cached_build;
mod copying;
mod declaration;
mod entries;
mod eviction;
mod gc_inventory;
mod holders;
mod host_gc;
mod idle_builds;
mod idle_schedule;
mod in_use;
mod input_digest;
mod keys;
mod naming;
mod planned_eviction;
mod planned_lock;
mod prune;
mod publishing;
mod template_jobs;
mod templates;
mod use_records;

use copying::directory_bytes;
pub use copying::materialize;
use declaration::valid_cache_env;
pub use declaration::{is_worktree_subdirectory, output_of};
use entries::cache_entries;
pub use gc_inventory::gc_inventory;
pub use holders::coalesce_wait;
#[cfg(test)]
pub(super) use holders::holder_path;
pub use host_gc::{host_gc_evict, host_gc_inventory};
pub(crate) use host_gc::{host_gc_evict_in, host_gc_inventory_in};
use idle_schedule::attach_prune_counters;
#[cfg(test)]
pub(crate) use idle_schedule::idle_prune_due;
pub(crate) use idle_schedule::prune_idle_builds_if_due;
use in_use::{entries_in_use, entries_in_use_until};
pub use input_digest::input_digest;
pub use keys::{build_digest, template_digest};
pub(super) use naming::repository_dir;
use naming::{cache_gc_deadline, io, short};
use planned_lock::{planned_build_cache_lock, template_prune_identity};
use publishing::{budget_bytes, last_used, publish_build, single_path_component};

pub const CACHE_DIRECTORY: &str = "cache";

pub const BUILDS: &str = "builds";

pub const TEMPLATES: &str = "templates";

pub const COMPLETE: &str = ".complete";

/// The entry's exclusive key, so prune can take it before evicting.
pub const KEY_FILE: &str = ".key";

pub const OUTPUT: &str = "output";

pub const USES_FILE: &str = "cache-uses.json";

pub const MAX_BYTES_ENV: &str = "AETHYME_ENV_CACHE_MAX_BYTES";

pub const DEFAULT_CACHE_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;

pub const TEMPLATE_ID_VARIABLE: &str = "AETHYME_ENV_TEMPLATE_ID";

const COALESCE_WAIT: Duration = Duration::from_secs(1800);

/// Prune never waits long for an entry someone is using right now.
const PRUNE_WAIT: Duration = Duration::from_secs(2);

const CACHE_GC_MAX_DURATION: Duration = Duration::from_secs(3);

/// Prune walks every build's tree once, so its inventory gets a budget far
/// beyond the 3 s that suits a plan's single repository: measured on
/// 2026-12-02, seven ordinary builds (about 110 MB each) overran 3 s and the
/// whole prune was refused with `deadline_exceeded`.
const PRUNE_INVENTORY_BUDGET: Duration = Duration::from_secs(120);

/// Each eviction gets its own budget, so one slow entry cannot starve the
/// ones after it.
const PRUNE_ENTRY_BUDGET: Duration = Duration::from_secs(60);

/// The user's standing rule: no build artifact older than a day.
pub const IDLE_BUILD_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1_000;

/// Pause after each unattended eviction.
const IDLE_PRUNE_PACE: Duration = Duration::from_millis(250);

/// Unattended idle pruning runs at most this often.
pub const IDLE_PRUNE_INTERVAL_MS: i64 = 60 * 60 * 1_000;

/// The most one unattended run spends.
const IDLE_PRUNE_MAX_BUDGET: Duration = Duration::from_secs(300);

/// Less than this left in the calling run: wait for a later one.
const IDLE_PRUNE_MIN_BUDGET: Duration = Duration::from_secs(5);

const IDLE_PRUNE_STAMP: &str = "cache-idle-prune.at";

const CACHE_GC_MAX_USE_BYTES: usize = 16 * 1024 * 1024;

const CACHE_GC_MAX_USE_PATHS: usize = 100_000;

/// What one template entry needs to be evicted later, without the worktree
/// that created it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateMarker {
    pub template_id: String,
    pub template_destroy: String,
    /// The component's `env`, given to `template_destroy` as to `template`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Host variables passed through, by name (values are read at eviction).
    #[serde(default)]
    pub pass_env: Vec<String>,
    /// The exclusive key the template was made under.
    pub key: String,
    pub created_at: i64,
    /// The component's `template_keep` (or its prebuild's `keep`) when the
    /// template was made: prune keeps this many of the newest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<usize>,
}

/// One template to make sure of (#1237): from an environment, or from a
/// prebuild with no environment at all.
pub struct TemplateJob<'a> {
    pub repository: &'a str,
    pub component: &'a CompiledComponent,
    /// Where the hook runs and the digest was computed.
    pub worktree: &'a Path,
    pub vars: BTreeMap<String, String>,
    pub log: PathBuf,
    pub timeout: Duration,
    /// The environment that relies on it, recorded before it does.
    pub env_id: Option<&'a str>,
    /// Templates of this component to keep; a fresh build prunes to it.
    pub keep: Option<usize>,
    /// Stops the hook early with a reason (a preemptible prebuild).
    pub stop: Option<&'a mut dyn FnMut() -> Option<String>>,
}

/// One cacheable build to make sure of without an environment (#1366): a
/// prebuild builds in its own checkout and publishes the output.
pub struct BuildJob<'a> {
    pub repository: &'a str,
    pub component: &'a CompiledComponent,
    pub worktree: &'a Path,
    pub log: PathBuf,
    pub timeout: Duration,
    pub stop: Option<&'a mut dyn FnMut() -> Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsuredTemplate {
    pub id: String,
    pub digest: String,
    /// Whether this call ran the hook.
    pub built: bool,
    /// Older templates a fresh build evicted down to `keep`.
    pub pruned: Vec<PathBuf>,
}

/// Cache entries a live environment depends on, recorded under each entry's
/// key as it is ensured.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheUses {
    pub entries: Vec<PathBuf>,
}

/// Beside the cache (never inside it: cache GC refuses unknown entries
/// there): one record per cache key being built right now.
pub const HOLDERS: &str = "cache-holders";

/// A waiter's margin past the holder's deadline (cleanup, publication).
const HOLDER_MARGIN_MS: i64 = 60_000;

/// Who holds a cache key and until when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HolderRecord {
    pub pid: u32,
    pub until_ms: i64,
}

/// Removes the holder record when the build ends, however it ends.
struct HolderGuard(Option<PathBuf>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CacheEntry {
    pub kind: &'static str,
    pub component: String,
    pub digest: String,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<i64>,
    pub in_use: bool,
    #[serde(skip)]
    pub key: Option<String>,
    pub path: PathBuf,
}

/// Which templates a keep-N prune considers.
struct TemplateKeep {
    repository_dir: String,
    component: String,
    keep: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PruneReport {
    pub evicted: Vec<PathBuf>,
    pub kept: Vec<(PathBuf, String)>,
    /// Set when nothing was evicted because live use could not be known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

#[cfg(test)]
mod cache_gc_lock_tests {
    use super::*;

    fn candidate(cache_key: Option<String>) -> crate::GcEnvironmentCacheCandidate {
        crate::GcEnvironmentCacheCandidate {
            path: "/host/environments/cache/builds/tmprepo/component/0123456789abcdef".into(),
            repository: "tmprepo".into(),
            component: "component".into(),
            digest: "0123456789abcdef".into(),
            cache_root: "/host/environments/cache".into(),
            cache_root_device: 1,
            cache_root_inode: 2,
            entry_device: 1,
            entry_inode: 3,
            cache_key,
            deletion_started: false,
            estimated_bytes: 1,
            estimated_inodes: Some(1),
            last_used_at_ms: Some(1),
            reason: "test".into(),
        }
    }

    #[test]
    fn gc_recovers_the_exact_historical_build_lock_from_the_key() {
        let repository = "/tmp/repo";
        let digest = format!("0123456789abcdef{}", "a".repeat(48));
        let key = format!("aethyme-env-build:{repository}:component:{digest}");

        let candidate = candidate(Some(key.clone()));
        let lock = planned_build_cache_lock(&candidate).unwrap();

        assert_eq!(lock, (repository, key.as_str()));
    }

    #[test]
    fn gc_refuses_cache_candidates_without_a_matching_historical_build_lock() {
        let missing = planned_build_cache_lock(&candidate(None)).unwrap_err();
        assert!(missing.contains("environment_cache_lock_key_missing"));

        let mismatched = planned_build_cache_lock(&candidate(Some(
            "aethyme-env-build:/tmp/other:component:0123456789abcdefaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        )))
        .unwrap_err();
        assert!(mismatched.contains("environment_cache_lock_key_invalid"));
    }

    #[test]
    fn gc_inventory_retains_an_entry_without_a_shared_build_lock() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("environments");
        let entry = root
            .join(CACHE_DIRECTORY)
            .join(BUILDS)
            .join(repository_dir("/tmp/repo"))
            .join("component")
            .join("0123456789abcdef");
        std::fs::create_dir_all(entry.join(OUTPUT)).unwrap();
        std::fs::write(entry.join(COMPLETE), b"").unwrap();
        std::fs::write(entry.join(OUTPUT).join("app.bin"), b"payload").unwrap();

        let (inventory, candidates) = gc_inventory(None, &root, "/tmp/repo", 0, None);

        let inventory = inventory.unwrap();
        assert!(inventory.complete);
        assert_eq!(inventory.reclaimable_bytes, Some(0));
        assert!(candidates.is_empty());
        assert!(
            inventory
                .refused
                .as_deref()
                .is_some_and(|reason| reason.contains("environment_cache_lock_key_missing"))
        );
        assert!(entry.join(COMPLETE).exists());
        assert!(entry.join(OUTPUT).join("app.bin").exists());
    }
}
