//! Reuse a finished preparation step's outputs across sessions by
//! copy-on-write clone.
//!
//! A session's preparation record only answers for that session, so every new
//! session ran every install step again, however many earlier sessions had
//! already prepared the identical lockfile. On the busiest repository 1.1% of
//! 1,781 preparations were cache hits, and the three steps still cost a median
//! 42 s, 13 s and 17 s although the package managers already imported from a
//! warm content store.
//!
//! A step that opts in with `restore = "clone"` or `restore = "seed"` leaves a
//! snapshot of its output directories in the repository's package store, under
//! a key that holds everything the result depends on: the step's definition,
//! the contents of its declared inputs, every runtime's verified probe output,
//! the operating system and the architecture. The next session whose key
//! matches clones the snapshot into its checkout (one `clonefile(2)` per output
//! root on APFS) instead of installing:
//!
//! * `clone`: the outputs are relocatable and complete, so the step's command
//!   does not run;
//! * `seed`: the command still runs, over a tree that is already what it
//!   would produce, so the package manager verifies and relinks instead of
//!   fetching and importing. Right for outputs that embed their own path.
//!
//! Inputs that differ produce another key, so a changed lockfile never sees
//! another lockfile's snapshot. Outputs that already exist are never replaced:
//! the step runs as before. A snapshot is a clone, so nothing a session does
//! later reaches it; it is published by atomic rename, and only the newest
//! [`SNAPSHOTS_KEPT_PER_STEP`] of each step are kept.

use super::PreparationStep;
use super::package_store::{self, RuntimeIdentity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "preparation_step_snapshot/clone.rs"]
mod clone;
#[path = "preparation_step_snapshot/keys.rs"]
mod keys;
#[path = "preparation_step_snapshot/manifest.rs"]
mod manifest;
#[path = "preparation_step_snapshot/placing.rs"]
mod placing;
#[path = "preparation_step_snapshot/stamps.rs"]
mod stamps;
#[path = "preparation_step_snapshot/write.rs"]
mod write;

use clone::clone_tree;
use keys::snapshots_dir;
pub(crate) use keys::step_key;
use keys::trimmed;
use manifest::read_manifest;
pub(crate) use manifest::restore;
use placing::place;
use placing::remove_any;
use placing::remove_best_effort;
use stamps::now_ms;
use stamps::unique_suffix;
pub(crate) use write::write;

/// The snapshot directory inside the repository's package store, so it shares
/// the store's lease and whole-store rotation.
pub(crate) const SNAPSHOT_DIR: &str = "step-snapshots";

/// Snapshots kept per step name; older ones are removed when a newer one is
/// published.
pub(crate) const SNAPSHOTS_KEPT_PER_STEP: usize = 2;

/// An unpublished snapshot older than this is a crashed writer's leftover.
const STALE_TEMPORARY_AGE: Duration = Duration::from_secs(3600);

const MANIFEST_FILE: &str = "manifest.json";

const DATA_DIR: &str = "data";

const MANIFEST_SCHEMA: u32 = 1;

const KEY_DOMAIN: &[u8] = b"aethyme-step-snapshot-v1";

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Manifest {
    schema_version: u32,
    key: String,
    step: String,
    outputs: Vec<String>,
    created_ms: u64,
}

/// Why a snapshot was not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MissReason {
    /// No snapshot exists for the key.
    Absent,
    /// A declared output already exists in the checkout; it is never replaced.
    OutputsPresent,
    /// The snapshot's manifest or data does not match the step.
    Invalid,
    /// The clone failed; the checkout was left as it was.
    CloneFailed,
    /// The volume cannot clone (or the store is on another volume).
    CloneUnsupported,
    /// A runtime's probe is unverified, so no key can be formed.
    UnverifiedRuntime,
    /// The key could not be computed.
    NoKey,
}

impl MissReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::OutputsPresent => "outputs_present",
            Self::Invalid => "invalid",
            Self::CloneFailed => "clone_failed",
            Self::CloneUnsupported => "clone_unsupported",
            Self::UnverifiedRuntime => "unverified_runtime",
            Self::NoKey => "no_key",
        }
    }
}

#[derive(Debug)]
pub(crate) enum RestoreOutcome {
    Restored { elapsed: Duration },
    Miss(MissReason),
}

/// What publishing a snapshot did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WriteOutcome {
    Written { elapsed: Duration, pruned: usize },
    AlreadyPresent,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preparation::{PreparationCachePolicy, PreparationRestore};

    fn step(restore: PreparationRestore) -> PreparationStep {
        PreparationStep {
            name: "deps".into(),
            command: vec!["install".into()],
            offline_command: None,
            inputs: vec!["lock.file".into()],
            outputs: vec!["vendor/".into()],
            cache: PreparationCachePolicy::RepositoryShared,
            shared_package_caches: Vec::new(),
            restore,
            required_for_hooks: false,
        }
    }

    fn verified(name: &str, output: &str) -> RuntimeIdentity {
        RuntimeIdentity {
            name: name.into(),
            executable: None,
            size: None,
            modified_ns: None,
            runtime_identity: Some(package_store::RuntimeIdentityState::Verified),
            probe_sha256: Some(output.into()),
            probe_summary: None,
            unverified_reason: None,
        }
    }

    /// A checkout with a lock file and a finished `vendor/` output.
    fn prepared_checkout(lock: &str) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("lock.file"), lock).unwrap();
        fs::create_dir_all(root.path().join("vendor/pkg")).unwrap();
        fs::write(root.path().join("vendor/pkg/lib.js"), vec![7_u8; 200_000]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("pkg/lib.js", root.path().join("vendor/link")).unwrap();
        root
    }

    fn fresh_checkout(lock: &str) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("lock.file"), lock).unwrap();
        root
    }

    /// A store beside the checkouts so a clone stays on one volume.
    fn store(parent: &Path) -> PathBuf {
        let store = parent.join("store");
        fs::create_dir_all(&store).unwrap();
        store
    }

    fn clone_supported(directory: &Path) -> bool {
        let probe = directory.join("clone-probe-source");
        fs::write(&probe, b"x").unwrap();
        let result = package_store::clone_file(&probe, &directory.join("clone-probe-copy")).is_ok();
        let _ = fs::remove_file(directory.join("clone-probe-copy"));
        let _ = fs::remove_file(probe);
        result
    }

    #[test]
    fn the_key_follows_input_contents_runtimes_and_the_step_definition() {
        let a = prepared_checkout("lock one");
        let b = fresh_checkout("lock one");
        let c = fresh_checkout("lock two");
        let step = step(PreparationRestore::Clone);
        let runtimes = [verified("node", "v24")];
        let key = |root: &Path, step: &PreparationStep, runtimes: &[RuntimeIdentity]| {
            step_key(root, step, runtimes)
        };
        assert_eq!(
            key(a.path(), &step, &runtimes),
            key(b.path(), &step, &runtimes),
            "a different checkout with the same inputs shares a key"
        );
        assert_ne!(
            key(a.path(), &step, &runtimes),
            key(c.path(), &step, &runtimes)
        );
        assert_ne!(
            key(a.path(), &step, &runtimes),
            key(a.path(), &step, &[verified("node", "v26")])
        );
        let mut other = step.clone();
        other.command = vec!["install".into(), "--other".into()];
        assert_ne!(
            key(a.path(), &step, &runtimes),
            key(a.path(), &other, &runtimes)
        );
        let mut unverified = verified("node", "v24");
        unverified.runtime_identity = Some(package_store::RuntimeIdentityState::Unverified);
        assert_eq!(
            key(a.path(), &step, &[unverified]),
            Err(MissReason::UnverifiedRuntime)
        );
    }

    #[test]
    fn a_snapshot_restores_into_another_checkout_with_its_bytes_and_links() {
        let work = tempfile::tempdir().unwrap();
        if !clone_supported(work.path()) {
            return;
        }
        let store = store(work.path());
        let source = prepared_checkout("lock one");
        let step = step(PreparationRestore::Clone);
        let key = step_key(source.path(), &step, &[]).unwrap();
        assert!(matches!(
            write(&store, &key, &step, source.path()).unwrap(),
            WriteOutcome::Written { .. }
        ));

        let target = fresh_checkout("lock one");
        let RestoreOutcome::Restored { .. } = restore(&store, &key, &step, target.path()) else {
            panic!("the snapshot must restore");
        };
        assert_eq!(
            fs::read(target.path().join("vendor/pkg/lib.js")).unwrap(),
            vec![7_u8; 200_000]
        );
        #[cfg(unix)]
        assert_eq!(
            fs::read_link(target.path().join("vendor/link")).unwrap(),
            Path::new("pkg/lib.js")
        );
        // Copy-on-write: a write in the checkout reaches neither the other
        // checkout nor the snapshot.
        fs::write(target.path().join("vendor/pkg/lib.js"), b"changed").unwrap();
        assert_eq!(
            fs::read(source.path().join("vendor/pkg/lib.js")).unwrap(),
            vec![7_u8; 200_000]
        );
        let again = fresh_checkout("lock one");
        assert!(matches!(
            restore(&store, &key, &step, again.path()),
            RestoreOutcome::Restored { .. }
        ));
        assert_eq!(
            fs::read(again.path().join("vendor/pkg/lib.js")).unwrap(),
            vec![7_u8; 200_000]
        );
    }

    #[test]
    fn inputs_that_differ_never_see_another_snapshot() {
        let work = tempfile::tempdir().unwrap();
        if !clone_supported(work.path()) {
            return;
        }
        let store = store(work.path());
        let source = prepared_checkout("lock one");
        let step = step(PreparationRestore::Clone);
        let key = step_key(source.path(), &step, &[]).unwrap();
        write(&store, &key, &step, source.path()).unwrap();

        let target = fresh_checkout("lock two");
        let other = step_key(target.path(), &step, &[]).unwrap();
        assert!(matches!(
            restore(&store, &other, &step, target.path()),
            RestoreOutcome::Miss(MissReason::Absent)
        ));
        assert!(!target.path().join("vendor").exists());
    }

    #[test]
    fn existing_outputs_are_never_replaced_and_a_broken_snapshot_is_refused() {
        let work = tempfile::tempdir().unwrap();
        if !clone_supported(work.path()) {
            return;
        }
        let store = store(work.path());
        let source = prepared_checkout("lock one");
        let step = step(PreparationRestore::Clone);
        let key = step_key(source.path(), &step, &[]).unwrap();
        write(&store, &key, &step, source.path()).unwrap();

        let target = fresh_checkout("lock one");
        fs::create_dir_all(target.path().join("vendor")).unwrap();
        fs::write(target.path().join("vendor/mine"), b"mine").unwrap();
        assert!(matches!(
            restore(&store, &key, &step, target.path()),
            RestoreOutcome::Miss(MissReason::OutputsPresent)
        ));
        assert_eq!(
            fs::read(target.path().join("vendor/mine")).unwrap(),
            b"mine"
        );

        // A snapshot whose data was removed is invalid, not half restored.
        fs::remove_dir_all(
            snapshots_dir(&store)
                .join(&key)
                .join(DATA_DIR)
                .join("vendor"),
        )
        .unwrap();
        let clean = fresh_checkout("lock one");
        assert!(matches!(
            restore(&store, &key, &step, clean.path()),
            RestoreOutcome::Miss(MissReason::Invalid)
        ));
        assert!(!clean.path().join("vendor").exists());
    }

    #[test]
    fn only_the_newest_snapshots_of_a_step_are_kept() {
        let work = tempfile::tempdir().unwrap();
        if !clone_supported(work.path()) {
            return;
        }
        let store = store(work.path());
        let step = step(PreparationRestore::Clone);
        let mut keys = Vec::new();
        for lock in ["one", "two", "three"] {
            let source = prepared_checkout(lock);
            let key = step_key(source.path(), &step, &[]).unwrap();
            write(&store, &key, &step, source.path()).unwrap();
            keys.push(key);
            // Manifests carry millisecond creation times.
            std::thread::sleep(Duration::from_millis(5));
        }
        let dir = snapshots_dir(&store);
        assert!(!dir.join(&keys[0]).exists(), "the oldest is pruned");
        assert!(dir.join(&keys[1]).exists());
        assert!(dir.join(&keys[2]).exists());
        // Writing a key that exists changes nothing.
        let source = prepared_checkout("three");
        assert_eq!(
            write(&store, &keys[2], &step, source.path()).unwrap(),
            WriteOutcome::AlreadyPresent
        );
    }
}
