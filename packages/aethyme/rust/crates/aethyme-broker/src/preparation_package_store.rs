//! Repository-wide package-manager stores shared by every preparation input
//! set, and the link capability between such a store and the checkouts it
//! feeds.
//!
//! The repository-shared preparation cache gives each distinct input set (each
//! preparation digest) its own directory. Package-manager content stores are
//! content addressed, so keying them by the preparation digest only forces a
//! full download and a full new copy of every package whenever any declared
//! input changes: a lockfile edit, a backend requirement, a helper script.
//! The broker therefore keeps one store per repository, platform and manager
//! beside the digest directories, under the same captured cache root, the
//! same repository lease and the same whole-store rotation.
//!
//! The store key is `(cache root, repository identity, OS, architecture,
//! manager directory)`. What else makes a stored file valid is the manager's
//! own business and it already keys on it: pnpm writes under a store-layout
//! version directory (`v10/`) and keys post-install side effects by platform
//! and Node version, uv and pip key wheels by interpreter tags. A lockfile or
//! runtime change therefore never reuses a wrong file; it only adds the files
//! that differ. Worktree outputs (`node_modules/`, `.venv/`) stay keyed by the
//! full preparation digest, runtime identities included.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[path = "preparation_package_store/caps.rs"]
mod caps;
#[path = "preparation_package_store/cloning.rs"]
mod cloning;
#[path = "preparation_package_store/identity.rs"]
mod identity;
#[path = "preparation_package_store/linking.rs"]
mod linking;
#[path = "preparation_package_store/placement.rs"]
mod placement;
#[path = "preparation_package_store/probe.rs"]
mod probe;
#[path = "preparation_package_store/probe_cache.rs"]
mod probe_cache;
#[path = "preparation_package_store/probe_output.rs"]
mod probe_output;
#[path = "preparation_package_store/retire.rs"]
mod retire;
#[path = "preparation_package_store/symlinks.rs"]
mod symlinks;
#[path = "preparation_package_store/volume_pressure.rs"]
mod volume_pressure;
#[path = "preparation_package_store/volumes.rs"]
mod volumes;

pub(crate) use caps::is_retired_store_name;
pub(crate) use caps::store_cap;
pub(crate) use caps::store_idle;
pub(crate) use caps::write_store_cap;
#[cfg(target_os = "macos")]
pub(crate) use cloning::clone_file;
#[cfg(target_os = "linux")]
pub(crate) use cloning::clone_file;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) use cloning::clone_file;
pub(crate) use linking::ensure_real_directory;
pub(crate) use linking::ensure_shared_store;
pub(crate) use linking::link_digest_directory;
pub use placement::CacheRootPlacement;
pub use placement::PackageStoreReport;
pub(crate) use placement::platform_component;
pub(crate) use placement::shared_store_root;
#[cfg(test)]
pub(crate) use probe::probe_summary;
pub(crate) use probe::run_runtime_probe;
pub(crate) use probe_cache::CachedProbe;
pub(crate) use probe_cache::parse_probe_cache;
pub(crate) use probe_cache::probe_cache_key;
pub(crate) use probe_cache::probe_cache_path;
pub(crate) use probe_cache::write_probe_cache;
#[cfg(unix)]
use probe_output::collect_probe_output;
#[cfg(not(unix))]
use probe_output::collect_probe_output;
pub(crate) use retire::retire_shared_store;
pub(crate) use retire::store_exceeds;
#[cfg(unix)]
use symlinks::symlink_directory;
#[cfg(not(unix))]
use symlinks::symlink_directory;
pub(crate) use volume_pressure::allocated_between;
pub(crate) use volume_pressure::volume_free_bytes;
pub(crate) use volume_pressure::volume_under_pressure;
pub(crate) use volumes::probe_import_method;
#[cfg(target_os = "linux")]
use volumes::remove_probe_file;
#[cfg(unix)]
pub(crate) use volumes::same_volume;
#[cfg(not(unix))]
pub(crate) use volumes::same_volume;

/// The repository-level directory holding shared package-manager stores. It
/// sits beside the 12-hex digest directories, which it can never collide with.
pub(crate) const SHARED_PACKAGE_STORE_DIR: &str = "packages";

/// Where a repository's package-manager stores live.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PackageStoreScope {
    /// One store per repository, platform and manager, shared by every input
    /// set. The default.
    #[default]
    Repository,
    /// One store per preparation digest: every distinct input set downloads
    /// and imports its packages afresh. Explicit isolation only.
    PerInput,
}

impl PackageStoreScope {
    pub(crate) fn is_repository(&self) -> bool {
        *self == Self::Repository
    }
}

/// The cheapest way the filesystem lets a package manager import a file from
/// the store into a checkout, in the order pnpm's default `auto` import tries
/// them. This is the filesystem's capability, probed by the broker; the tool
/// may still be configured to choose differently.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PackageImportMethod {
    /// Copy-on-write clone: APFS `clonefile(2)` or Linux `FICLONE`. New
    /// checkouts allocate metadata only.
    Clone,
    /// Hard link: shared bytes, shared inode.
    Hardlink,
    /// Full copy: the store is on another volume, or neither primitive works.
    Copy,
}

/// The components of the shared package-store key, so a reader can see what
/// two sessions must agree on to share it.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PackageStoreKey {
    pub repository: String,
    pub os: String,
    pub arch: String,
}

/// Whether a runtime's probe output keys the prepared state.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeIdentityState {
    /// The probe ran to a zero exit; its output digest is in the key.
    Verified,
    /// The probe could not start, failed or timed out. The key falls back to
    /// the executable identity plus a per-run nonce, so no other run shares
    /// it and the next preparation probes again.
    Unverified,
}

/// One runtime the preparation declares: the executable its probe resolves
/// to (canonical path, size, modification time) and, once a preparation has
/// run the probe, a digest of what it printed.
///
/// The prepared state is keyed on the probe *output*: a runtime reached
/// through another interpreter (a Python probe launched through Node) is
/// judged by its output like any other. The executable identity only lets a
/// status read or a storage sweep, which never run a probe, find the output a
/// preparation recorded for that exact executable.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct RuntimeIdentity {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_ns: Option<u64>,
    /// Absent until a preparation has run the probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_identity: Option<RuntimeIdentityState>,
    /// SHA-256 of the probe's standard output, when verified. Raw output is
    /// never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_sha256: Option<String>,
    /// A version-shaped extract of the first output line: at most 64
    /// characters from `[A-Za-z0-9 ._+:/()-]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_summary: Option<String>,
    /// Why the probe is unverified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified_reason: Option<String>,
}

/// How long one runtime probe may run before its process group is killed.
///
/// A probe cut off here makes the preparation skip the shared snapshot and
/// the next one start over, so the limit must be far above what a healthy
/// probe takes on a busy host. At 5 s, `pnpm --version` on an overloaded Mac
/// was cut off often enough that 44 of 362 dependency installs in one day
/// ran without the snapshot (median 313 s instead of 79 s) and 19 checkouts
/// were prepared again, which kept the host overloaded.
pub(crate) const RUNTIME_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// A probe slower than this is counted, to show how often the host is that
/// busy. It was the limit until 2026-12-23.
pub(crate) const RUNTIME_PROBE_SLOW: std::time::Duration = std::time::Duration::from_secs(5);

/// The most standard output read from one probe; more is a failure.
const RUNTIME_PROBE_MAX_OUTPUT: usize = 64 * 1024;

/// After the probe exits, how long its output pipe may stay open (held by a
/// leftover grandchild) before the probe counts as failed.
const RUNTIME_PROBE_PIPE_GRACE: std::time::Duration = std::time::Duration::from_millis(200);

/// Prefix of a shared store renamed away by a rotation. Nothing references a
/// retired store, so it is removed without the repository lease.
pub(crate) const RETIRED_PACKAGE_STORE_PREFIX: &str = "packages-retired-";

/// Byte cap on a repository's shared package store when its own
/// `[shared_cache] max_bytes` is not known (storage sweeps).
pub(crate) const DEFAULT_PACKAGE_STORE_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// The file in `<repository>/packages/` holding the repository's configured
/// `[shared_cache] max_bytes`, written by each preparation so storage sweeps,
/// which do not read repository configuration, apply the same cap.
pub(crate) const STORE_CAP_FILE: &str = ".aethyme-store-cap";

/// A shared store no preparation has used for this long is retired by the
/// storage sweep, so a store whose cache root preparations no longer use
/// (after `[shared_cache] root = "auto"` moved them to the checkouts' volume,
/// for example) is not kept forever below its cap.
pub(crate) const PACKAGE_STORE_IDLE_AFTER: std::time::Duration =
    std::time::Duration::from_secs(7 * 24 * 60 * 60);

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 2] = ["pnpm-store", "uv-cache"];

    fn digest_dir(root: &Path, key: &str) -> PathBuf {
        let path = root.join("repository").join(key);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn shared_store_sits_beside_digest_directories_keyed_by_platform() {
        let root = tempfile::tempdir().unwrap();
        let cache_dir = digest_dir(root.path(), "0123456789ab");
        let store = shared_store_root(&cache_dir).unwrap();
        assert_eq!(
            store,
            root.path()
                .join("repository")
                .join(SHARED_PACKAGE_STORE_DIR)
                .join(platform_component())
        );
        assert!(platform_component().contains(std::env::consts::ARCH));
    }

    #[cfg(unix)]
    #[test]
    fn two_digest_directories_resolve_to_one_store() {
        let root = tempfile::tempdir().unwrap();
        let first = digest_dir(root.path(), "0123456789ab");
        let second = digest_dir(root.path(), "ba9876543210");
        assert_eq!(
            link_digest_directory(&first, &NAMES).unwrap(),
            vec!["pnpm-store".to_string(), "uv-cache".to_string()]
        );
        link_digest_directory(&second, &NAMES).unwrap();
        fs::write(first.join("pnpm-store").join("content"), "package").unwrap();
        assert_eq!(
            fs::read_to_string(second.join("pnpm-store").join("content")).unwrap(),
            "package"
        );
        assert!(
            fs::symlink_metadata(first.join("pnpm-store"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let store = shared_store_root(&first).unwrap().join("pnpm-store");
        assert!(
            !fs::symlink_metadata(&store)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        // A second call links nothing new.
        assert!(link_digest_directory(&first, &NAMES).unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_real_directory_from_the_earlier_layout_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let cache_dir = digest_dir(root.path(), "0123456789ab");
        fs::create_dir(cache_dir.join("pnpm-store")).unwrap();
        fs::write(cache_dir.join("pnpm-store").join("old"), "kept").unwrap();
        let linked = link_digest_directory(&cache_dir, &NAMES).unwrap();
        assert_eq!(linked, vec!["uv-cache".to_string()]);
        let metadata = fs::symlink_metadata(cache_dir.join("pnpm-store")).unwrap();
        assert!(metadata.is_dir() && !metadata.file_type().is_symlink());
        assert_eq!(
            fs::read_to_string(cache_dir.join("pnpm-store").join("old")).unwrap(),
            "kept"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_store_directory_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let cache_dir = digest_dir(root.path(), "0123456789ab");
        fs::create_dir_all(
            root.path()
                .join("repository")
                .join(SHARED_PACKAGE_STORE_DIR),
        )
        .unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), shared_store_root(&cache_dir).unwrap())
            .unwrap();
        assert!(ensure_shared_store(&cache_dir, &NAMES).is_err());
        assert!(link_digest_directory(&cache_dir, &NAMES).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn same_volume_compares_devices() {
        let root = tempfile::tempdir().unwrap();
        let left = root.path().join("left");
        let right = root.path().join("right");
        fs::create_dir(&left).unwrap();
        fs::create_dir(&right).unwrap();
        assert_eq!(same_volume(&left, &right), Some(true));
        assert_eq!(same_volume(&left, &root.path().join("missing")), None);
    }

    #[test]
    fn another_volume_can_only_copy() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            probe_import_method(root.path(), Some(false)),
            PackageImportMethod::Copy
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_probe_prefers_clone_then_hardlink_and_cleans_up() {
        let root = tempfile::tempdir().unwrap();
        let method = probe_import_method(root.path(), Some(true));
        // tmpfs and ext4 cannot clone but can hard link; APFS, btrfs and XFS
        // clone. Copy would mean even hard links failed on one directory.
        assert_ne!(method, PackageImportMethod::Copy);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_runtime_probe_is_judged_by_its_output_and_bounded() {
        let root = tempfile::tempdir().unwrap();
        let shell = fs::canonicalize("/bin/sh").unwrap();
        let probe = |script: &str, timeout_ms: u64| {
            run_runtime_probe(
                root.path(),
                &shell,
                &["sh".into(), "-c".into(), script.into()],
                std::time::Duration::from_millis(timeout_ms),
            )
        };
        let first = probe("echo v1.2.3", 5_000).unwrap();
        assert_eq!(first.summary.as_deref(), Some("v1.2.3"));
        assert_eq!(probe("echo v1.2.3", 5_000).unwrap().sha256, first.sha256);
        assert_ne!(probe("echo v1.2.4", 5_000).unwrap().sha256, first.sha256);
        // A healthy probe on an overloaded host can take longer than 5 s.
        assert!(RUNTIME_PROBE_TIMEOUT >= RUNTIME_PROBE_SLOW * 4);
        // Failures never produce an output digest.
        assert!(
            probe("echo v1.2.3; exit 3", 5_000)
                .unwrap_err()
                .contains("status 3")
        );
        assert!(
            probe("sleep 30", 200)
                .unwrap_err()
                .contains("did not finish")
        );
        assert!(
            probe("(sleep 30 &) ; echo started", 5_000)
                .unwrap_err()
                .contains("kept its output open")
        );
        assert!(
            run_runtime_probe(
                root.path(),
                &root.path().join("missing"),
                &["missing".into()],
                RUNTIME_PROBE_TIMEOUT
            )
            .is_err()
        );
    }

    #[test]
    fn a_probe_summary_keeps_only_a_version_shaped_extract() {
        assert_eq!(
            probe_summary(b"\n  v24.15.0\nsecond").as_deref(),
            Some("v24.15.0")
        );
        assert_eq!(
            probe_summary(b"token=abc$%^&*\"'secret").as_deref(),
            Some("tokenabcsecret")
        );
        assert_eq!(probe_summary(&[b'9'; 200]).map(|s| s.len()), Some(64));
        assert_eq!(probe_summary(b"$$$"), None);
    }

    #[test]
    fn the_probe_cache_lives_in_the_checkout_git_directory() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(probe_cache_path(root.path()), None);
        fs::create_dir(root.path().join(".git")).unwrap();
        assert_eq!(
            probe_cache_path(root.path()),
            Some(root.path().join(".git/aethyme-runtime-probes.json"))
        );
        let linked = tempfile::tempdir().unwrap();
        let gitdir = root.path().join(".git/worktrees/linked");
        fs::create_dir_all(&gitdir).unwrap();
        fs::write(
            linked.path().join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        let path = probe_cache_path(linked.path()).unwrap();
        assert_eq!(path, gitdir.join("aethyme-runtime-probes.json"));
        let mut entries = std::collections::BTreeMap::new();
        entries.insert(
            "key".to_string(),
            CachedProbe {
                sha256: "abc".into(),
                summary: Some("v1".into()),
                recorded_at_ms: 1,
            },
        );
        write_probe_cache(&path, &entries).unwrap();
        assert_eq!(parse_probe_cache(&fs::read(&path).unwrap()), entries);
        assert!(parse_probe_cache(b"not json").is_empty());
    }

    #[test]
    fn the_cache_key_changes_with_the_executable_and_the_command() {
        let identity = RuntimeIdentity {
            name: "node".into(),
            executable: Some(PathBuf::from("/usr/bin/node")),
            size: Some(1),
            modified_ns: Some(2),
            runtime_identity: None,
            probe_sha256: None,
            probe_summary: None,
            unverified_reason: None,
        };
        let command = vec!["node".to_string(), "--version".to_string()];
        let key = probe_cache_key("node", &command, &identity);
        let mut reinstalled = identity.clone();
        reinstalled.modified_ns = Some(3);
        assert_ne!(probe_cache_key("node", &command, &reinstalled), key);
        assert_ne!(
            probe_cache_key("node", &["node".to_string(), "-v".to_string()], &identity),
            key
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_rotation_retires_the_shared_store_and_bounds_its_measurement() {
        let root = tempfile::tempdir().unwrap();
        let repository = root.path().join("repository");
        let store = repository
            .join(SHARED_PACKAGE_STORE_DIR)
            .join("linux-x86_64/pnpm-store");
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("file"), vec![0_u8; 1000]).unwrap();
        let shared = repository.join(SHARED_PACKAGE_STORE_DIR);
        let far = std::time::Instant::now() + std::time::Duration::from_secs(30);
        assert_eq!(store_exceeds(&shared, 999, far, 1_000), Some(true));
        assert_eq!(store_exceeds(&shared, 1_000, far, 1_000), Some(false));
        assert_eq!(store_exceeds(&shared, 1_000, far, 1), None);
        let retired = retire_shared_store(&repository).unwrap().unwrap();
        assert!(is_retired_store_name(
            retired.file_name().unwrap().to_str().unwrap()
        ));
        assert!(!shared.exists());
        assert!(retired.join("linux-x86_64/pnpm-store/file").is_file());
        assert_eq!(retire_shared_store(&repository).unwrap(), None);
        assert!(!is_retired_store_name("packages-retired-"));
        assert!(!is_retired_store_name("packages"));
    }

    #[test]
    fn a_sweep_applies_the_recorded_configured_cap() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(store_cap(root.path()), DEFAULT_PACKAGE_STORE_MAX_BYTES);
        write_store_cap(root.path(), 1234).unwrap();
        assert_eq!(store_cap(root.path()), 1234);
        write_store_cap(root.path(), 0).unwrap();
        assert_eq!(store_cap(root.path()), DEFAULT_PACKAGE_STORE_MAX_BYTES);
        fs::write(root.path().join(STORE_CAP_FILE), "garbage").unwrap();
        assert_eq!(store_cap(root.path()), DEFAULT_PACKAGE_STORE_MAX_BYTES);
    }

    #[test]
    fn a_store_is_idle_a_week_after_its_last_preparation() {
        let root = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        assert!(!store_idle(root.path(), now), "no record is never idle");
        write_store_cap(root.path(), 0).unwrap();
        assert!(!store_idle(root.path(), now));
        assert!(!store_idle(
            root.path(),
            now + PACKAGE_STORE_IDLE_AFTER - std::time::Duration::from_secs(3600)
        ));
        assert!(store_idle(
            root.path(),
            now + PACKAGE_STORE_IDLE_AFTER + std::time::Duration::from_secs(1)
        ));
    }

    #[test]
    fn allocation_is_the_free_space_drop() {
        assert_eq!(allocated_between(Some(10), Some(4)), Some(6));
        assert_eq!(allocated_between(Some(4), Some(10)), Some(0));
        assert_eq!(allocated_between(None, Some(10)), None);
    }

    #[test]
    fn the_default_scope_is_repository_wide() {
        assert_eq!(PackageStoreScope::default(), PackageStoreScope::Repository);
        assert_eq!(
            serde_json::to_value(PackageStoreScope::PerInput).unwrap(),
            "per_input"
        );
    }
}
