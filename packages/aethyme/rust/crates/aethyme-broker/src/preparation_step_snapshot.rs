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

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::PreparationStep;
use super::package_store::{self, RuntimeIdentity};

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

/// The key a step's snapshot is stored under, or why none can be formed. The
/// step's outputs are not part of the contents: they are what the key
/// stands for.
pub(crate) fn step_key(
    root: &Path,
    step: &PreparationStep,
    runtimes: &[RuntimeIdentity],
) -> Result<String, MissReason> {
    let mut hasher = Sha256::new();
    hasher.update(KEY_DOMAIN);
    hasher.update(std::env::consts::OS.as_bytes());
    hasher.update([0]);
    hasher.update(std::env::consts::ARCH.as_bytes());
    hasher.update([0]);
    let definition = serde_json::to_vec(step).map_err(|_| MissReason::NoKey)?;
    hasher.update(definition);
    let mut inputs = step.inputs.iter().collect::<Vec<_>>();
    inputs.sort();
    inputs.dedup();
    for relative in inputs {
        let (length, digest) =
            super::preparation_input_digest(&root.join(relative), relative, None)
                .map_err(|_| MissReason::NoKey)?;
        hasher.update(relative.as_bytes());
        hasher.update(length.to_le_bytes());
        hasher.update(digest);
    }
    let mut runtimes = runtimes.iter().collect::<Vec<_>>();
    runtimes.sort_by(|left, right| left.name.cmp(&right.name));
    for runtime in runtimes {
        let Some(probe) = runtime.probe_sha256.as_ref().filter(|_| runtime.verified()) else {
            return Err(MissReason::UnverifiedRuntime);
        };
        hasher.update(runtime.name.as_bytes());
        hasher.update([0]);
        hasher.update(probe.as_bytes());
        hasher.update([0]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn snapshots_dir(store: &Path) -> PathBuf {
    store.join(SNAPSHOT_DIR)
}

fn trimmed(output: &str) -> &str {
    output.trim_end_matches(['/', '\\'])
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

fn unique_suffix() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn read_manifest(snapshot: &Path) -> Option<Manifest> {
    let path = snapshot.join(MANIFEST_FILE);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return None;
    }
    let manifest = serde_json::from_slice::<Manifest>(&fs::read(path).ok()?).ok()?;
    (manifest.schema_version == MANIFEST_SCHEMA).then_some(manifest)
}

/// Whether any component of `relative` under `root` is a symlink or a
/// non-directory, so a clone never lands through one.
fn path_escapes_through_link(root: &Path, relative: &Path) -> io::Result<bool> {
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Ok(true),
            Ok(metadata) if !metadata.is_dir() && current != root.join(relative) => {
                return Ok(true);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

/// Clone the snapshot for `key` into `root`, all outputs or none.
pub(crate) fn restore(
    store: &Path,
    key: &str,
    step: &PreparationStep,
    root: &Path,
) -> RestoreOutcome {
    let snapshot = snapshots_dir(store).join(key);
    let Ok(metadata) = fs::symlink_metadata(&snapshot) else {
        return RestoreOutcome::Miss(MissReason::Absent);
    };
    if !metadata.is_dir() {
        return RestoreOutcome::Miss(MissReason::Invalid);
    }
    let valid = read_manifest(&snapshot)
        .is_some_and(|manifest| manifest.key == key && manifest.outputs == step.outputs);
    if !valid {
        return RestoreOutcome::Miss(MissReason::Invalid);
    }
    let sources = step
        .outputs
        .iter()
        .map(|output| snapshot.join(DATA_DIR).join(trimmed(output)))
        .collect::<Vec<_>>();
    if sources
        .iter()
        .any(|source| fs::symlink_metadata(source).is_err())
    {
        return RestoreOutcome::Miss(MissReason::Invalid);
    }
    let destinations = step
        .outputs
        .iter()
        .map(|output| root.join(trimmed(output)))
        .collect::<Vec<_>>();
    for (output, destination) in step.outputs.iter().zip(&destinations) {
        match path_escapes_through_link(root, Path::new(trimmed(output))) {
            Ok(false) => {}
            Ok(true) | Err(_) => return RestoreOutcome::Miss(MissReason::Invalid),
        }
        if fs::symlink_metadata(destination).is_ok() {
            return RestoreOutcome::Miss(MissReason::OutputsPresent);
        }
    }
    let started = Instant::now();
    let mut placed: Vec<&PathBuf> = Vec::new();
    for (source, destination) in sources.iter().zip(&destinations) {
        let result = place(source, destination);
        match result {
            Ok(()) => placed.push(destination),
            Err(_) => {
                for done in placed {
                    remove_best_effort(done);
                }
                return RestoreOutcome::Miss(MissReason::CloneFailed);
            }
        }
    }
    RestoreOutcome::Restored {
        elapsed: started.elapsed(),
    }
}

/// Clone `source` to a sibling temporary of `destination`, then rename it into
/// place, so a reader never sees a half-cloned output.
fn place(source: &Path, destination: &Path) -> io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("output has no parent"))?;
    fs::create_dir_all(parent)?;
    let name = destination
        .file_name()
        .ok_or_else(|| io::Error::other("output has no name"))?;
    let temporary = parent.join(format!(
        ".aethyme-restore-{}-{}",
        unique_suffix(),
        name.to_string_lossy()
    ));
    let result = clone_tree(source, &temporary).and_then(|()| fs::rename(&temporary, destination));
    if result.is_err() {
        remove_best_effort(&temporary);
    }
    result
}

/// Cleanup of a temporary or pruned snapshot whose failure changes nothing:
/// a leftover is retried by the next write and never read as a snapshot.
fn remove_best_effort(path: &Path) {
    let _ = remove_any(path);
}

fn remove_any(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Publish a snapshot of the step's finished outputs under `key`.
pub(crate) fn write(
    store: &Path,
    key: &str,
    step: &PreparationStep,
    root: &Path,
) -> io::Result<WriteOutcome> {
    let directory = snapshots_dir(store);
    package_store::ensure_real_directory(&directory)?;
    let published = directory.join(key);
    if fs::symlink_metadata(&published).is_ok() {
        return Ok(WriteOutcome::AlreadyPresent);
    }
    remove_stale_temporaries(&directory);
    let started = Instant::now();
    let temporary = directory.join(format!(".tmp-{}", unique_suffix()));
    fs::create_dir(&temporary)?;
    let built = (|| -> io::Result<()> {
        for output in &step.outputs {
            let destination = temporary.join(DATA_DIR).join(trimmed(output));
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            clone_tree(&root.join(trimmed(output)), &destination)?;
        }
        let manifest = Manifest {
            schema_version: MANIFEST_SCHEMA,
            key: key.to_owned(),
            step: step.name.clone(),
            outputs: step.outputs.clone(),
            created_ms: now_ms(),
        };
        fs::write(
            temporary.join(MANIFEST_FILE),
            serde_json::to_vec(&manifest).map_err(io::Error::other)?,
        )
    })();
    if let Err(error) = built {
        remove_best_effort(&temporary);
        return Err(error);
    }
    match fs::rename(&temporary, &published) {
        Ok(()) => {}
        Err(_) if fs::symlink_metadata(&published).is_ok() => {
            // A concurrent preparation published the same key first.
            remove_best_effort(&temporary);
            return Ok(WriteOutcome::AlreadyPresent);
        }
        Err(error) => {
            remove_best_effort(&temporary);
            return Err(error);
        }
    }
    let pruned = prune(&directory, &step.name, key);
    Ok(WriteOutcome::Written {
        elapsed: started.elapsed(),
        pruned,
    })
}

fn remove_stale_temporaries(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(".tmp-") {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > STALE_TEMPORARY_AGE);
        if stale {
            remove_best_effort(&entry.path());
        }
    }
}

/// Remove all but the newest [`SNAPSHOTS_KEPT_PER_STEP`] snapshots of `step`,
/// never `keep`. Returns how many were removed.
fn prune(directory: &Path, step: &str, keep: &str) -> usize {
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    let mut same_step = entries
        .flatten()
        .filter_map(|entry| {
            let manifest = read_manifest(&entry.path())?;
            (manifest.step == step).then(|| (manifest.created_ms, manifest.key, entry.path()))
        })
        .collect::<Vec<_>>();
    same_step.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let mut removed = 0;
    for (_, key, path) in same_step.into_iter().skip(SNAPSHOTS_KEPT_PER_STEP) {
        if key != keep && remove_any(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Clone a file or directory tree, symlinks kept as symlinks.
fn clone_tree(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        if clone_directory_at_once(source, destination).is_ok() {
            return Ok(());
        }
    }
    clone_tree_walk(source, destination)
}

/// APFS clones a whole directory tree in one call, which is far cheaper than
/// a call per file; symlinks are cloned as symlinks (`CLONE_NOFOLLOW`).
#[cfg(target_os = "macos")]
fn clone_directory_at_once(source: &Path, destination: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    const CLONE_NOFOLLOW: u32 = 0x0001;
    let source = CString::new(source.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let destination = CString::new(destination.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: both arguments are valid NUL-terminated strings that outlive
    // the call; clonefile(2) only reads them.
    if unsafe { libc::clonefile(source.as_ptr(), destination.as_ptr(), CLONE_NOFOLLOW) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn clone_tree_walk(source: &Path, destination: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    let kind = metadata.file_type();
    if kind.is_symlink() {
        #[cfg(unix)]
        {
            return std::os::unix::fs::symlink(fs::read_link(source)?, destination);
        }
        #[cfg(not(unix))]
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "symlinks cannot be cloned on this platform",
            ));
        }
    }
    if kind.is_dir() {
        fs::create_dir(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            clone_tree_walk(&entry.path(), &destination.join(entry.file_name()))?;
        }
        fs::set_permissions(destination, metadata.permissions())?;
        return Ok(());
    }
    if kind.is_file() {
        return package_store::clone_file(source, destination);
    }
    Err(io::Error::other("special files cannot be cloned"))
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
