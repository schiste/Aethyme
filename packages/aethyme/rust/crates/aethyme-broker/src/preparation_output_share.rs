//! Share the bytes of prepared worktree outputs between checkouts by
//! copy-on-write clone, and measure what each prepared checkout still owns.
//!
//! Package managers that import from a content store (pnpm's `auto` import,
//! uv's clone or hard-link modes) already share bytes between checkouts. A
//! tool that cannot, such as `pip install` into a virtual environment, writes
//! a private copy of every file into every checkout. On the busiest machine a
//! prepared checkout's Python environment was 574 MB, all of it private, and
//! 81% of its bytes were byte-identical to the same paths in another
//! checkout, while its `node_modules/` (1.7 GB, cloned by pnpm) owned 2.5 MB.
//!
//! After the steps succeed, this pass walks each output root and, for every
//! regular file of at least [`MIN_SHARED_FILE_BYTES`] that does not already
//! share its blocks, looks its SHA-256 up in a content-addressed pool kept
//! inside the repository's package store:
//!
//! * present: the file is replaced by a clone of the pool entry, which has the
//!   same bytes; the file keeps its own mode and timestamps;
//! * absent: the file is cloned into the pool, so the next checkout's
//!   identical file is shared with it.
//!
//! Correct for any tool, because only byte-identical content is substituted
//! and a clone is copy-on-write: a later write to the checkout's file never
//! reaches the pool or another checkout. Hard links are never used for that
//! reason. Files with more than one link are left alone (they are already
//! shared, or the tool relies on the link), and so is Python bytecode, which
//! embeds its source's path and modification time: on the busiest repository
//! 218 such files a preparation were hashed, cloned into the pool and hashed
//! again, and none was ever reused. The pass only runs where the
//! filesystem clones within the volume holding both the checkout and the pool;
//! anywhere else it reports why it was skipped and changes nothing.
//!
//! A root whose sampled large files all already share their blocks (a pnpm
//! `node_modules/` imported by clone) is skipped after the sample, so the
//! pass does not walk tens of thousands of files a package manager already
//! shares.

use super::package_store::{self, PackageImportMethod};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use verified::{EntryIdentity, KnownFrom, VerifiedEntries};

#[path = "preparation_output_share/clone_support.rs"]
mod clone_support;
#[path = "preparation_output_share/device.rs"]
mod device;
#[path = "preparation_output_share/file_facts.rs"]
mod file_facts;
#[path = "preparation_output_share/metadata.rs"]
mod metadata;
#[path = "preparation_output_share/owners.rs"]
mod owners;
#[path = "preparation_output_share/pass_types.rs"]
mod pass_types;
#[path = "preparation_output_share/pool.rs"]
mod pool;
#[path = "preparation_output_share/report.rs"]
mod report;
#[path = "preparation_output_share/roots.rs"]
mod roots;
#[path = "preparation_output_share/share_file.rs"]
mod share_file;
#[path = "preparation_output_share/sweep.rs"]
mod sweep;
#[path = "preparation_output_share/unshared.rs"]
mod unshared;
#[path = "preparation_output_verified.rs"]
mod verified;
#[path = "preparation_output_share/walk.rs"]
mod walk;

use clone_support::clone_unsupported;
use clone_support::restore_metadata;
#[cfg(unix)]
use device::device_of;
#[cfg(not(unix))]
use device::device_of;
use device::sha256_file;
#[cfg(unix)]
use file_facts::allocated_bytes;
#[cfg(not(unix))]
use file_facts::allocated_bytes;
#[cfg(unix)]
use file_facts::link_count;
#[cfg(not(unix))]
use file_facts::link_count;
#[cfg(unix)]
use metadata::same_file_state;
#[cfg(not(unix))]
use metadata::same_file_state;
#[cfg(unix)]
use metadata::set_mode;
#[cfg(not(unix))]
use metadata::set_mode;
use owners::Shared;
#[cfg(unix)]
use owners::process_alive;
#[cfg(not(unix))]
use owners::process_alive;
use owners::temporary_owner;
use pass_types::Pass;
use pass_types::Spent;
use pass_types::is_python_bytecode;
use pass_types::timed;
use pool::add_to_pool;
use pool::remove_temporary;
use pool::replace_with_pooled;
pub use report::OutputShareReport;
pub(crate) use roots::output_roots;
pub(crate) use roots::share_outputs;
#[cfg(test)]
use roots::share_outputs_settled;
#[cfg(test)]
pub(crate) use roots::skip_reason;
#[cfg(target_os = "macos")]
pub(crate) use unshared::unshared_bytes;
#[cfg(target_os = "linux")]
pub(crate) use unshared::unshared_bytes;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) use unshared::unshared_bytes;

/// The pool's directory inside the repository's package store
/// (`<repository>/packages/<os>-<arch>/output-pool`), so it shares the
/// store's lease, cap and whole-store rotation.
pub(crate) const OUTPUT_POOL_DIR: &str = "output-pool";

/// Smaller files are measured but never substituted. On the busiest
/// machine's Python environment, files of 64 KiB and more held 66% of the
/// bytes in 3% of the files, and 92% of those bytes were shareable: past
/// that size each substitution's fixed metadata cost (clone, mode, times,
/// rename) is small against the bytes it saves.
pub(crate) const MIN_SHARED_FILE_BYTES: u64 = 64 * 1024;

/// How long one preparation may spend sharing and measuring its outputs.
pub(crate) const OUTPUT_SHARE_BUDGET: Duration = Duration::from_secs(90);

/// Large files sampled from a root before deciding the tool already shares
/// it.
const ALREADY_SHARED_SAMPLE: usize = 32;

/// How often the pass calls back so the caller can renew its lease.
const TICK_INTERVAL: Duration = Duration::from_secs(5);

/// What the pass did with the outputs.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutputShareState {
    /// Every root was walked to the end.
    Complete,
    /// The pass stopped early (budget, lease, an unsupported clone); what it
    /// did stands and the rest of the outputs keep their own copies.
    Partial,
    /// Nothing was attempted; `fallback_reason` says why.
    Skipped,
}

/// How the unique-byte figures were obtained.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UniqueBytesMethod {
    /// The filesystem reported each file's unshared blocks (APFS private
    /// size, Linux FIEMAP shared-extent flags).
    BlockSharing,
    /// At least one file could not be asked; its allocated size was counted,
    /// so the figure is an upper bound.
    AllocatedUpperBound,
}

/// Everything the pass needs to know about where it runs.
pub(crate) struct OutputShareRequest<'a> {
    pub(crate) worktree: &'a Path,
    /// Relative to `worktree`, from [`output_roots`].
    pub(crate) roots: Vec<String>,
    /// The package store holding the pool.
    pub(crate) store: &'a Path,
    /// What the probe found the volume supports between store and checkout.
    pub(crate) import_method: PackageImportMethod,
    pub(crate) budget: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn payload(seed: u8) -> Vec<u8> {
        (0..(MIN_SHARED_FILE_BYTES as usize + 4096))
            .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    #[test]
    fn roots_are_the_outermost_ignored_directories_of_declared_outputs() {
        let worktree = tempfile::tempdir().unwrap();
        for directory in [
            "node_modules/.pnpm",
            "backend/.venv/bin",
            "backend/src",
            "linked-target",
        ] {
            fs::create_dir_all(worktree.path().join(directory)).unwrap();
        }
        write(&worktree.path().join("backend/.venv/bin/pytest"), b"#!");
        let ignored = ["node_modules", "backend/.venv", "node_modules/.pnpm"];
        let roots = output_roots(
            worktree.path(),
            [
                "node_modules/",
                "node_modules/.pnpm/",
                "backend/.venv/bin/pytest",
                "backend/src/",
                "missing/dir/",
                "../escape/",
            ],
            |paths| {
                Some(
                    paths
                        .iter()
                        .filter(|p| ignored.contains(&p.as_str()))
                        .cloned()
                        .collect(),
                )
            },
        );
        assert_eq!(roots, vec!["backend/.venv", "node_modules"]);
    }

    #[test]
    fn ignore_waves_share_prefixes_and_reject_incomplete_results() {
        let tree = tempfile::tempdir().unwrap();
        for name in ["backend/a", "backend/b", "dist/bin"] {
            fs::create_dir_all(tree.path().join(name)).unwrap();
        }
        let mut waves = Vec::new();
        let roots = output_roots(
            tree.path(),
            ["backend/a", "backend/b", "dist/bin"],
            |paths| {
                waves.push(paths.to_vec());
                if waves.len() == 1 {
                    Some(["dist".to_string()].into_iter().collect())
                } else {
                    None
                }
            },
        );
        assert!(roots.is_empty());
        assert_eq!(waves[0], ["backend", "dist"]);
        assert_eq!(waves[1], ["backend/a", "backend/b"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_output_directory_is_never_a_root() {
        let worktree = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), worktree.path().join("vendor")).unwrap();
        assert!(
            output_roots(worktree.path(), ["vendor/"], |_| panic!(
                "must not follow links"
            ))
            .is_empty()
        );
    }

    #[test]
    fn only_a_cloning_volume_shares_outputs() {
        let roots = vec!["vendor".to_string()];
        assert_eq!(skip_reason(PackageImportMethod::Clone, &roots), None);
        assert!(
            skip_reason(PackageImportMethod::Hardlink, &roots)
                .unwrap()
                .contains("hard link")
        );
        assert!(skip_reason(PackageImportMethod::Copy, &roots).is_some());
        assert!(skip_reason(PackageImportMethod::Clone, &[]).is_some());

        let worktree = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        write(&worktree.path().join("vendor/lib.so"), &payload(1));
        let report = share_outputs(
            &OutputShareRequest {
                worktree: worktree.path(),
                roots,
                store: store.path(),
                import_method: PackageImportMethod::Copy,
                budget: OUTPUT_SHARE_BUDGET,
            },
            &mut || true,
        );
        assert_eq!(report.state, Some(OutputShareState::Skipped));
        assert!(!store.path().join(OUTPUT_POOL_DIR).exists());
    }

    /// Two checkouts with the same large file: the first seeds the pool, the
    /// second's copy is replaced by a clone with its own mode and mtime.
    /// Runs only where the test directory can clone (APFS, btrfs, XFS).
    #[cfg(unix)]
    #[test]
    fn identical_large_files_are_shared_through_the_pool() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("store");
        fs::create_dir(&store).unwrap();
        if package_store::probe_import_method(&store, Some(true)) != PackageImportMethod::Clone {
            return;
        }
        let first = root.path().join("first");
        let second = root.path().join("second");
        let shared = payload(7);
        for checkout in [&first, &second] {
            write(&checkout.join("env/lib/big.so"), &shared);
            write(&checkout.join("env/lib/small.py"), b"print(1)\n");
        }
        write(&second.join("env/lib/own.so"), &payload(9));
        let file = second.join("env/lib/big.so");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old))
            .unwrap();
        let inode_before = fs::metadata(&file).unwrap().ino();

        let run = |checkout: &Path| {
            share_outputs(
                &OutputShareRequest {
                    worktree: checkout,
                    roots: vec!["env".into()],
                    store: &store,
                    import_method: PackageImportMethod::Clone,
                    budget: OUTPUT_SHARE_BUDGET,
                },
                &mut || true,
            )
        };
        let seeded = run(&first);
        assert_eq!(seeded.state, Some(OutputShareState::Complete));
        assert_eq!(seeded.files_added_to_pool, 1);
        assert_eq!(seeded.files_cloned_from_pool, 0);

        let shared_report = run(&second);
        assert_eq!(shared_report.files_cloned_from_pool, 1);
        assert_eq!(
            shared_report.files_added_to_pool, 1,
            "own.so seeds the pool"
        );
        assert_eq!(fs::read(&file).unwrap(), shared);
        let after = fs::metadata(&file).unwrap();
        assert_ne!(
            after.ino(),
            inode_before,
            "the file was replaced by a clone"
        );
        assert_eq!(after.permissions().mode() & 0o777, 0o755);
        assert_eq!(after.modified().unwrap(), old);
        assert_eq!(
            fs::read(second.join("env/lib/small.py")).unwrap(),
            b"print(1)\n"
        );
        // Copy on write: changing one checkout never reaches the pool or
        // the other checkout.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&file, b"changed").unwrap();
        assert_eq!(fs::read(first.join("env/lib/big.so")).unwrap(), shared);
        let pooled = fs::read_dir(store.join(OUTPUT_POOL_DIR))
            .unwrap()
            .flatten()
            .flat_map(|bucket| fs::read_dir(bucket.path()).unwrap().flatten())
            .map(|entry| fs::read(entry.path()).unwrap())
            .collect::<Vec<_>>();
        assert!(pooled.contains(&shared));
        // No temporary is left behind anywhere.
        for directory in [second.join("env/lib"), store.join(OUTPUT_POOL_DIR)] {
            for entry in walkdir(&directory) {
                assert!(!entry.to_string_lossy().contains(".aethyme-share-"));
            }
        }
        // A third run finds everything shared or already pooled.
        let again = run(&first);
        assert_eq!(again.files_added_to_pool, 0);
    }

    #[cfg(unix)]
    fn walkdir(directory: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut stack = vec![directory.to_path_buf()];
        while let Some(next) = stack.pop() {
            for entry in fs::read_dir(&next).unwrap().flatten() {
                if entry.file_type().unwrap().is_dir() {
                    stack.push(entry.path());
                }
                found.push(entry.path());
            }
        }
        found
    }

    #[cfg(unix)]
    #[test]
    fn hard_linked_files_and_a_lost_lease_are_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("store");
        fs::create_dir(&store).unwrap();
        if package_store::probe_import_method(&store, Some(true)) != PackageImportMethod::Clone {
            return;
        }
        let checkout = root.path().join("checkout");
        write(&checkout.join("env/a.so"), &payload(3));
        fs::hard_link(checkout.join("env/a.so"), checkout.join("env/b.so")).unwrap();
        let request = OutputShareRequest {
            worktree: &checkout,
            roots: vec!["env".into()],
            store: &store,
            import_method: PackageImportMethod::Clone,
            budget: OUTPUT_SHARE_BUDGET,
        };
        let report = share_outputs(&request, &mut || true);
        assert_eq!(report.files_left_alone, 2);
        assert_eq!(report.files_added_to_pool, 0);

        let stopped = share_outputs(&request, &mut || false);
        assert_eq!(stopped.state, Some(OutputShareState::Partial));
        assert_eq!(stopped.files_scanned, 0);
    }

    /// An entry whose bytes do not match its name is removed and counted,
    /// and the file it would have replaced keeps its own bytes. Needs no
    /// clone support: the entry is rejected before any clone.
    #[test]
    fn a_pool_entry_that_does_not_match_its_name_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("store");
        let checkout = root.path().join("checkout");
        let original = payload(11);
        write(&checkout.join("env/lib.so"), &original);
        let digest = sha256_file(&checkout.join("env/lib.so")).unwrap();
        let entry = store.join(OUTPUT_POOL_DIR).join(&digest[..2]).join(&digest);
        let mut forged = original.clone();
        forged[0] ^= 0xff;
        write(&entry, &forged);
        let report = share_outputs(
            &OutputShareRequest {
                worktree: &checkout,
                roots: vec!["env".into()],
                store: &store,
                import_method: PackageImportMethod::Clone,
                budget: OUTPUT_SHARE_BUDGET,
            },
            &mut || true,
        );
        assert_eq!(report.pool_entries_rejected, 1);
        assert_eq!(report.files_cloned_from_pool, 0);
        assert_eq!(report.files_left_alone, 1);
        assert!(!entry.exists(), "the forged entry is removed");
        assert_eq!(fs::read(checkout.join("env/lib.so")).unwrap(), original);
    }

    /// Python bytecode is counted and left alone: neither hashed nor pooled.
    /// Needs no clone support.
    #[test]
    fn python_bytecode_is_neither_hashed_nor_pooled() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("store");
        fs::create_dir(&store).unwrap();
        let checkout = root.path().join("checkout");
        let bytecode = payload(17);
        for name in ["env/__pycache__/a.cpython-313.pyc", "env/b.pyo"] {
            write(&checkout.join(name), &bytecode);
        }
        let report = share_outputs(
            &OutputShareRequest {
                worktree: &checkout,
                roots: vec!["env".into()],
                store: &store,
                import_method: PackageImportMethod::Clone,
                budget: OUTPUT_SHARE_BUDGET,
            },
            &mut || true,
        );
        assert_eq!(report.state, Some(OutputShareState::Complete));
        assert_eq!(report.files_scanned, 2);
        assert_eq!(report.files_skipped_bytecode, 2);
        assert_eq!(report.bytes_skipped_bytecode, 2 * bytecode.len() as u64);
        assert_eq!(report.files_added_to_pool + report.files_failed, 0);
        assert_eq!(report.unique_bytes_after, report.unique_bytes_before);
        assert_eq!(
            fs::read_dir(store.join(OUTPUT_POOL_DIR)).unwrap().count(),
            0
        );
    }

    /// A checkout file and the pool entry holding the same bytes, and a pass
    /// over them. An entry is verified before any clone, so what these tests
    /// assert does not need clone support.
    #[cfg(unix)]
    struct Pooled {
        _root: tempfile::TempDir,
        store: PathBuf,
        checkout: PathBuf,
        entry: PathBuf,
        bytes: Vec<u8>,
    }

    #[cfg(unix)]
    impl Pooled {
        fn new(seed: u8) -> Self {
            let root = tempfile::tempdir().unwrap();
            let store = root.path().join("store");
            let checkout = root.path().join("checkout");
            let bytes = payload(seed);
            let file = checkout.join("env/lib.so");
            write(&file, &bytes);
            let digest = sha256_file(&file).unwrap();
            let entry = store.join(OUTPUT_POOL_DIR).join(&digest[..2]).join(&digest);
            write(&entry, &bytes);
            Self {
                _root: root,
                store,
                checkout,
                entry,
                bytes,
            }
        }

        fn run(&self, settle: Duration) -> OutputShareReport {
            // A fresh copy each time: a pass that can clone replaces it.
            fs::remove_file(self.checkout.join("env/lib.so")).unwrap();
            write(&self.checkout.join("env/lib.so"), &self.bytes);
            let report = share_outputs_settled(
                &OutputShareRequest {
                    worktree: &self.checkout,
                    roots: vec!["env".into()],
                    store: &self.store,
                    import_method: PackageImportMethod::Clone,
                    budget: OUTPUT_SHARE_BUDGET,
                },
                settle,
                &mut || true,
            );
            assert_eq!(
                fs::read(self.checkout.join("env/lib.so")).unwrap(),
                self.bytes
            );
            assert!(!report.verification_record_write_failed);
            report
        }

        fn record(&self) -> PathBuf {
            self.store.join(OUTPUT_POOL_DIR).join(verified::RECORD_FILE)
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_with_a_recorded_identity_is_not_read_again() {
        let pooled = Pooled::new(19);
        let first = pooled.run(Duration::ZERO);
        assert_eq!(first.pool_entries_hashed, 1);
        assert_eq!(first.pool_entries_verified_by_record, 0);
        let second = pooled.run(Duration::ZERO);
        assert_eq!(second.pool_entries_hashed, 0);
        assert_eq!(second.pool_entries_verified_by_record, 1);
        assert_eq!(
            second.pool_bytes_verified_by_record,
            pooled.bytes.len() as u64
        );
        fs::write(pooled.record(), b"{").unwrap();
        let third = pooled.run(Duration::ZERO);
        assert!(third.verification_record_ignored);
        assert_eq!(third.pool_entries_hashed, 1);
        assert_eq!(
            pooled.run(Duration::ZERO).pool_entries_verified_by_record,
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_just_written_entry_is_hashed_again_by_the_next_pass() {
        let pooled = Pooled::new(23);
        assert_eq!(pooled.run(verified::SETTLE).pool_entries_hashed, 1);
        assert_eq!(pooled.run(verified::SETTLE).pool_entries_hashed, 1);
        assert!(!pooled.record().exists());
    }

    /// Every change to a recorded entry is hashed again and rejected, even
    /// one that keeps its size and restores its modification time.
    #[cfg(unix)]
    #[test]
    fn a_changed_entry_is_hashed_again_and_rejected() {
        let overwrite = |pooled: &Pooled| {
            let modified = fs::metadata(&pooled.entry).unwrap().modified().unwrap();
            // Past the coarsest timestamp tick a filesystem may use.
            std::thread::sleep(Duration::from_millis(50));
            let mut forged = pooled.bytes.clone();
            forged[0] ^= 0xff;
            fs::write(&pooled.entry, forged).unwrap();
            fs::File::options()
                .write(true)
                .open(&pooled.entry)
                .unwrap()
                .set_times(fs::FileTimes::new().set_modified(modified))
                .unwrap();
        };
        let replace = |pooled: &Pooled| {
            let mut forged = pooled.bytes.clone();
            forged[0] ^= 0xff;
            let other = pooled.entry.with_extension("other");
            fs::write(&other, forged).unwrap();
            fs::rename(&other, &pooled.entry).unwrap();
        };
        for change in [&overwrite as &dyn Fn(&Pooled), &replace] {
            let pooled = Pooled::new(29);
            pooled.run(Duration::ZERO);
            change(&pooled);
            let report = pooled.run(Duration::ZERO);
            assert_eq!(report.pool_entries_verified_by_record, 0);
            assert_eq!(report.pool_entries_hashed, 1);
            assert_eq!(report.pool_entries_rejected, 1);
            assert_eq!(report.files_cloned_from_pool, 0);
            assert!(!pooled.entry.exists());
        }
        // A truncated entry is refused on its size, record or not.
        let pooled = Pooled::new(29);
        pooled.run(Duration::ZERO);
        fs::write(&pooled.entry, &pooled.bytes[..100]).unwrap();
        let report = pooled.run(Duration::ZERO);
        assert_eq!(report.files_failed, 1);
        assert_eq!(report.pool_entries_verified_by_record, 0);
        assert_eq!(report.files_cloned_from_pool, 0);
    }

    /// A record naming the right entry with another file's identity (stale,
    /// forged, or a renumbered device) does not stop the entry's hash.
    #[cfg(unix)]
    #[test]
    fn a_record_for_another_identity_is_not_believed() {
        for field in ["dev", "ino"] {
            let pooled = Pooled::new(31);
            pooled.run(Duration::ZERO);
            let mut forged_entry = pooled.bytes.clone();
            forged_entry[0] ^= 0xff;
            fs::remove_file(&pooled.entry).unwrap();
            write(&pooled.entry, &forged_entry);
            let mut record: serde_json::Value =
                serde_json::from_slice(&fs::read(pooled.record()).unwrap()).unwrap();
            let name = pooled.entry.file_name().unwrap().to_str().unwrap();
            let mut identity = serde_json::to_value(
                EntryIdentity::of(&fs::symlink_metadata(&pooled.entry).unwrap()).unwrap(),
            )
            .unwrap();
            identity[field] = (identity[field].as_u64().unwrap() + 1).into();
            record["entries"][name]["identity"] = identity;
            fs::write(pooled.record(), record.to_string()).unwrap();
            let report = pooled.run(Duration::ZERO);
            assert!(!report.verification_record_ignored);
            assert_eq!(report.pool_entries_rejected, 1, "{field}");
        }
    }

    /// An entry swapped between its verification and its clone is not used.
    #[cfg(unix)]
    #[test]
    fn an_entry_replaced_after_its_verification_is_not_cloned_from() {
        let root = tempfile::tempdir().unwrap();
        if package_store::probe_import_method(root.path(), Some(true)) != PackageImportMethod::Clone
        {
            return;
        }
        let entry = root.path().join("entry");
        let path = root.path().join("lib.so");
        let temporary = root.path().join(".aethyme-share-1-1.tmp");
        write(&entry, &payload(1));
        write(&path, &payload(1));
        let pooled = fs::symlink_metadata(&entry).unwrap();
        let original = fs::symlink_metadata(&path).unwrap();
        let swapped = root.path().join("swapped");
        write(&swapped, &payload(2));
        fs::rename(&swapped, &entry).unwrap();
        assert!(!replace_with_pooled(&entry, &pooled, &temporary, &path, &original).unwrap());
        assert_eq!(fs::read(&path).unwrap(), payload(1));
    }

    /// A clone whose bytes no longer hash to the digest computed earlier
    /// (the file changed in between) is never published.
    #[cfg(unix)]
    #[test]
    fn a_pool_entry_is_published_only_when_its_clone_hashes_to_its_name() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("bucket");
        fs::create_dir(&bucket).unwrap();
        if package_store::probe_import_method(&bucket, Some(true)) != PackageImportMethod::Clone {
            return;
        }
        let source = root.path().join("source.so");
        write(&source, &payload(13));
        let digest = sha256_file(&source).unwrap();
        let temporary = bucket.join(".aethyme-share-1-1.tmp");
        let entry = bucket.join(&digest);
        let stale = "0".repeat(64);
        assert!(!add_to_pool(&source, &temporary, &bucket.join(&stale), &stale).unwrap());
        assert!(!bucket.join(&stale).exists());
        remove_temporary(&temporary);
        assert!(add_to_pool(&source, &temporary, &entry, &digest).unwrap());
        assert_eq!(sha256_file(&entry).unwrap(), digest);
    }

    #[test]
    fn only_exact_temporary_names_name_an_owner() {
        assert_eq!(temporary_owner(".aethyme-share-123-4.tmp"), Some(123));
        for name in [
            ".aethyme-share-123-4.tmp.keep",
            "x.aethyme-share-123-4.tmp",
            ".aethyme-share-12a-4.tmp",
            ".aethyme-share-123-.tmp",
            ".aethyme-share--4.tmp",
            ".aethyme-share-123.tmp",
        ] {
            assert_eq!(temporary_owner(name), None, "{name}");
        }
    }

    /// Temporaries of a dead process are swept from the walked roots and the
    /// pool's buckets; a live owner's, a directory and other names are kept.
    #[cfg(unix)]
    #[test]
    fn stale_temporaries_of_dead_processes_are_swept() {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("store");
        let checkout = root.path().join("checkout");
        let in_root = checkout.join(format!("env/.aethyme-share-{dead}-1.tmp"));
        let in_pool = store
            .join(OUTPUT_POOL_DIR)
            .join("ab")
            .join(format!(".aethyme-share-{dead}-2.tmp"));
        let live = checkout.join(format!("env/.aethyme-share-{}-3.tmp", std::process::id()));
        let other = checkout.join(format!("env/.aethyme-share-{dead}-4.tmp.keep"));
        for path in [&in_root, &in_pool, &live, &other] {
            write(path, b"partial");
        }
        let directory = checkout.join(format!("env/.aethyme-share-{dead}-5.tmp"));
        fs::create_dir_all(&directory).unwrap();
        let report = share_outputs(
            &OutputShareRequest {
                worktree: &checkout,
                roots: vec!["env".into()],
                store: &store,
                import_method: PackageImportMethod::Clone,
                budget: OUTPUT_SHARE_BUDGET,
            },
            &mut || true,
        );
        assert_eq!(report.stale_temporaries_removed, 2);
        assert!(!in_root.exists() && !in_pool.exists());
        assert!(live.exists() && other.exists() && directory.is_dir());
    }

    #[test]
    fn unshared_bytes_of_a_fresh_file_is_its_data_or_unknown() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fresh");
        let file = fs::File::create(&path).unwrap();
        std::io::Write::write_all(&mut &file, &payload(5)).unwrap();
        file.sync_all().unwrap();
        // tmpfs answers nothing; ext4, APFS, btrfs and XFS report the
        // unshared data of a file nobody cloned.
        if let Some(bytes) = unshared_bytes(&path) {
            assert!(bytes >= MIN_SHARED_FILE_BYTES, "{bytes}");
        }
    }

    #[test]
    fn the_metric_carries_counters_not_paths() {
        let mut report = OutputShareReport::skipped("reason");
        report.roots = vec!["secret/path".into()];
        let metric = report.metric(PackageImportMethod::Copy);
        assert_eq!(metric["roots"], 1);
        assert_eq!(metric["import_method"], "copy");
        assert_eq!(metric["fallback_reason"], "reason");
        assert!(!metric.to_string().contains("secret/path"));
    }
}
