use super::*;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_content_reads::hash_regular_file_at;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_content_reads::hash_symlink_at;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_content_reads::read_bounded_regular_file_at;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_content_reads::read_orphan_directory_names;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_contents_removal::remove_orphan_directory_contents;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_disposable_checks::path_is_under_disposable_prefix;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_disposable_checks::tracked_tree_contains_directory;
use orphan_disposable_checks::validate_disposable_prefixes;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_entry_checks::git_pointer_matches_proof;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_entry_checks::mode_has_type;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_entry_checks::orphan_kind;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_entry_checks::relative_orphan_path;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_entry_removal::unlink_orphan_entry;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_errno::current_errno;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_errno::reset_errno;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_hashing::unix_file_identity;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_mount_checks::ensure_orphan_directory_bindings;
#[cfg(target_os = "linux")]
use orphan_mount_checks::mount_identity;
#[cfg(target_os = "macos")]
use orphan_mount_checks::mount_identity;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_mount_checks::verify_regular_file_mount;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_open::open_directory_at;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_open::open_directory_chain;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_open::open_regular_file_at;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_residue_checks::collect_orphan_residue;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_stat::c_name;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_stat::filesystem_identity;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_stat::stat_at;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use orphan_tree_removal::remove_authorized_orphan_tree;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use orphan_tree_removal::remove_authorized_orphan_tree;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg(test)]
use orphan_tree_removal::remove_orphan_residue_pass;
#[cfg(unix)]
use orphan_volume_checks::orphan_object_volume_matches;
#[cfg(unix)]
use orphan_volume_checks::rebind_orphan_proof_devices;
#[cfg(not(unix))]
use orphan_volume_checks::rebind_orphan_proof_devices;
use ownership_witness::ownership_inspection_error;
use ownership_witness::read_bounded_ownership_witness;
use ownership_witness::read_bounded_ownership_witness_with_metadata;
#[cfg(test)]
use size_estimates::size_warm_candidates;
use size_estimates::worktree_size_estimate;
#[cfg(test)]
use status_limits::archive_cleanup_deadline;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::ffi::{CStr, CString, OsString};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::fs::File;
use std::io::Read;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::fs::MetadataExt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::Component;

mod ancestry_verdict;
mod archive_guard_checks;
mod archive_guard_cohort_checks;
mod archive_item_verdict;
mod checkout_use_checks;
mod claimed_removal;
mod cleanup_removal;
mod eligibility_verdict;
mod gate_headroom;
mod interrupted_finish_checks;
mod interrupted_finish_removal;
mod interrupted_orphan_checks;
mod item_tips_verdict;
mod item_verdict;
mod landing_checks;
mod lifecycle_claim;
mod live_checkout_checks;
mod orphan_budget_checks;
mod orphan_budget_records;
mod orphan_content_reads;
mod orphan_contents_removal;
mod orphan_directory_entries;
mod orphan_disposable_checks;
mod orphan_entry_checks;
mod orphan_entry_removal;
mod orphan_errno;
mod orphan_hashing;
mod orphan_mount_checks;
mod orphan_open;
mod orphan_residue_checks;
mod orphan_root_checks;
mod orphan_stat;
mod orphan_tree_removal;
mod orphan_volume_checks;
mod orphan_worktree_removal;
mod ownership_witness;
mod plan_observed;
mod plan_recorded;
mod plan_scan_core;
mod plan_scanned;
mod plan_uninspected;
mod provenance_verdict;
mod registered_removal;
mod removal_path_checks;
mod removed_session_records_removal;
mod retention_report;
mod session_removal;
mod size_estimates;
mod status_limits;
mod trash_removal;
mod worktree_ownership_checks;

pub(super) use checkout_use_checks::ensure_lifecycle_session_unchanged;
use checkout_use_checks::overlapping_live_checkout;
use removal_path_checks::require_worktree_path_absent;
use removal_path_checks::tombstone_at_checkout_path;
use removal_path_checks::worktree_path_is_real_directory;

const WORKTREE_OWNERSHIP_WITNESS_MAX_BYTES: u64 = 8 * 1024;

const CLEANUP_TARGET_SNAPSHOT_UNAVAILABLE: &str = "the cleanup plan could not resolve primary HEAD, so session eligibility was not checked against a target bound to the plan";

#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_ORPHAN_RESIDUE_ENTRIES: usize = 100_000;

// A full retry can enumerate once for inventory and once for removal, up to
// three times. Keep one total cap across those traversals and any refill retry.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_ORPHAN_RESIDUE_ENUMERATED_ENTRIES: usize = MAX_ORPHAN_RESIDUE_ENTRIES * 8;

// This also bounds the temporary per-directory name vectors while the full
// inventory and removal walks share one operation budget.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_ORPHAN_RESIDUE_ENUMERATED_NAME_BYTES: usize = 32 * 1024 * 1024;

// Includes each retained relative map key and its duplicated leaf name.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_ORPHAN_RESIDUE_SNAPSHOT_PATH_BYTES: usize = 16 * 1024 * 1024;

#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_ORPHAN_RESIDUE_DEPTH: usize = 128;

const MAX_ORPHAN_DISPOSABLE_PREFIXES: usize = 16_384;

const MAX_ORPHAN_DISPOSABLE_PREFIX_BYTES: usize = 4_097;

const MAX_ORPHAN_DISPOSABLE_PREFIX_TOTAL_BYTES: usize = 8 * 1024 * 1024;

#[cfg(any(target_os = "linux", target_os = "macos"))]
const ORPHAN_RESIDUE_SCAN_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Clone, Copy)]
enum CleanupDeliveryTargets<'a> {
    /// Resolve fresh for one direct cleanup inspection.
    Fresh,
    /// Reuse the targets bound into a cleanup plan.
    Snapshot(&'a [String]),
    /// Recovery preserves every commit absent from these targets. It needs
    /// complete checkout inspection, not an exact-content landing search.
    ArchivePreservation {
        targets: &'a [String],
        ancestry_memo: Option<&'a crate::cleanup_resolve::PlanAncestryMemo>,
    },
    /// The plan's initial primary HEAD lookup failed, so its target set is not
    /// suitable for proving that any session's work is represented.
    SnapshotUnavailable,
}

enum CleanupProvenanceAssessment {
    Checked(Box<CleanupProvenance>, String),
    ArchivePreservation { ancestry_proven: bool },
}

#[derive(Clone, Copy)]
struct CleanupStatusLimits {
    deadline: std::time::Instant,
    output_bytes: usize,
    path_fields: usize,
}

#[derive(Clone, Copy)]
enum CleanupArchiveGuard<'a> {
    LegacySpawned {
        plan: &'a crate::CleanupResolvePlan,
        archive_path: &'a Path,
    },
    Retirement {
        plan: &'a crate::CleanupResolvePlan,
        archive_path: &'a Path,
        allow_adopted: bool,
        expected_cohort: Option<&'a crate::auto_cleanup::ClosedArtifactCheckoutCohort>,
    },
}

struct CleanupInspectionContext<'a> {
    branch_tips: Option<&'a std::collections::BTreeMap<String, String>>,
    live_checkouts: &'a [(i64, crate::auto_cleanup::ResolvedWorktreePath)],
    delivery_targets: CleanupDeliveryTargets<'a>,
    landing_cache: &'a mut crate::representation::LandingVerdictCache,
    status_limits: CleanupStatusLimits,
    size_deadline: Option<std::time::Instant>,
    allow_adopted_path: bool,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrphanResidueKind {
    Directory,
    RegularFile,
    Symlink,
    Special,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone)]
struct OrphanResidueEntry {
    name: std::ffi::CString,
    kind: OrphanResidueKind,
    device: u64,
    inode: u64,
    tracked_object_id: Option<String>,
    tracked_executable: Option<bool>,
    pointer_sha256: Option<String>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
struct PinnedOrphanRoot {
    _ancestors: Vec<std::fs::File>,
    ancestry_bindings: Vec<OrphanDirectoryBinding>,
    parent: std::fs::File,
    root: std::fs::File,
    name: std::ffi::CString,
    identity: (u64, u64),
    root_generation_sha256: String,
    filesystem_identity: Vec<u8>,
    mount_identity: Vec<u8>,
}

struct BoundedOwnershipWitness {
    bytes: Vec<u8>,
    metadata: std::fs::Metadata,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
enum OrphanBlobHasher {
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy)]
struct OrphanFsMetadata {
    device: u64,
    inode: u64,
    mode: u32,
    size: u64,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrphanRemovePass {
    Complete,
    Retry,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Clone)]
struct OrphanDirectoryBinding {
    parent_fd: RawFd,
    name: CString,
    identity: (u64, u64),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
struct OrphanResidueBudget {
    deadline: std::time::Instant,
    enumerated_entries: usize,
    enumerated_name_bytes: usize,
    traversal_entries: usize,
    snapshot_path_bytes: usize,
    max_enumerated_entries: usize,
    max_enumerated_name_bytes: usize,
    max_snapshot_path_bytes: usize,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
struct OrphanDirectoryEntries(*mut libc::DIR);

/// A failed removal through the trash, and whether Git's removal may answer
/// it (see [`Broker::remove_checkout_through_trash_classified`]).
pub(super) struct TrashRemoveFailure {
    pub(super) error: BrokerOpError,
    pub(super) git_fallback: bool,
}

#[cfg(test)]
mod cleanup_size_ownership_tests {
    use super::{size_warm_candidates, worktree_size_estimate};
    use crate::measurement::{SizeRecords, SizeScan};
    use crate::{CleanupDisposition, CleanupPlan, CleanupWorktreePlan, SessionOrigin};

    fn worktree_plan(
        path: &str,
        present: bool,
        disposition: CleanupDisposition,
    ) -> CleanupWorktreePlan {
        CleanupWorktreePlan {
            session_id: 1,
            worktree_path: path.to_owned(),
            worktree_present: present,
            branch_ref: "refs/heads/test".to_owned(),
            branch_tip: None,
            delete_branch: false,
            origin: SessionOrigin::Spawned,
            disposition,
            provenance: None,
            estimated_bytes: None,
            estimated_inodes: None,
            reason: String::new(),
            inspection_commands: Vec::new(),
            force_cleanup_command: String::new(),
        }
    }

    #[test]
    fn warm_candidates_skip_unsafe_and_absent_worktrees_but_keep_owned_dirty_entries() {
        let plan = CleanupPlan {
            worktrees: vec![
                worktree_plan("/unsafe", true, CleanupDisposition::UnsafePath),
                worktree_plan("/owned-dirty", true, CleanupDisposition::Dirty),
                worktree_plan(
                    "/owned-unproven",
                    true,
                    CleanupDisposition::UnprovenProvenance,
                ),
                worktree_plan("/absent", false, CleanupDisposition::Eligible),
            ],
            ..CleanupPlan::default()
        };

        assert_eq!(
            size_warm_candidates(&plan),
            vec!["/owned-dirty", "/owned-unproven"]
        );
    }

    #[test]
    fn unowned_replacement_is_not_measured_or_reported_from_cache() {
        let temp = tempfile::tempdir().unwrap();
        let broker_root = temp.path().join("broker-worktrees");
        let replacement = temp.path().join("replaced-session-path");
        std::fs::create_dir_all(&broker_root).unwrap();
        std::fs::create_dir_all(&replacement).unwrap();
        assert!(!replacement.starts_with(&broker_root));

        let key = replacement.to_string_lossy().into_owned();
        let mut records = SizeRecords::default();
        records.record_usage(&key, 4096, Some(3), 1);
        let mut measurement_calls = 0;
        let measured = worktree_size_estimate(
            &replacement,
            &key,
            true,
            false,
            SizeScan::Measure,
            &mut records,
            |_| {
                measurement_calls += 1;
                panic!("an unowned path must not be traversed for size")
            },
        );
        assert_eq!(measured, (None, None));
        assert_eq!(measurement_calls, 0);

        let recorded = worktree_size_estimate(
            &replacement,
            &key,
            true,
            false,
            SizeScan::Recorded,
            &mut records,
            |_| {
                measurement_calls += 1;
                None
            },
        );
        assert_eq!(recorded, (None, None));
        assert_eq!(measurement_calls, 0);
    }

    #[test]
    fn owned_existing_path_is_measured_once_and_recorded() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("owned-worktree");
        std::fs::create_dir(&path).unwrap();
        let key = path.to_string_lossy().into_owned();
        let mut records = SizeRecords::default();
        let mut measurement_calls = 0;

        let estimate = worktree_size_estimate(
            &path,
            &key,
            true,
            true,
            SizeScan::Measure,
            &mut records,
            |measured_path| {
                measurement_calls += 1;
                assert_eq!(measured_path, path.as_path());
                Some(crate::disk_headroom::DirectoryUsage {
                    bytes: 8192,
                    inodes: 5,
                })
            },
        );

        assert_eq!(estimate, (Some(8192), Some(5)));
        assert_eq!(measurement_calls, 1);
        assert_eq!(
            records
                .get(&key)
                .map(|record| (record.bytes, record.inodes)),
            Some((8192, Some(5)))
        );
    }

    #[test]
    fn absent_path_is_zero_without_measuring() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("absent-worktree");
        let key = path.to_string_lossy().into_owned();
        let mut records = SizeRecords::default();
        let mut measurement_calls = 0;

        let estimate = worktree_size_estimate(
            &path,
            &key,
            false,
            false,
            SizeScan::Measure,
            &mut records,
            |_| {
                measurement_calls += 1;
                panic!("an absent path must not be measured")
            },
        );

        assert_eq!(estimate, (Some(0), Some(0)));
        assert_eq!(measurement_calls, 0);
        assert_eq!(records.get(&key), None);
    }
}

#[cfg(test)]
mod ownership_witness_tests {
    use super::{WORKTREE_OWNERSHIP_WITNESS_MAX_BYTES, read_bounded_ownership_witness};
    #[cfg(unix)]
    use std::time::Duration;

    #[test]
    fn ownership_witness_reads_are_size_bounded() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("marker");
        std::fs::write(&path, b"small marker").unwrap();
        assert_eq!(
            read_bounded_ownership_witness(&path).unwrap().as_deref(),
            Some(&b"small marker"[..])
        );

        std::fs::write(
            &path,
            vec![b'x'; WORKTREE_OWNERSHIP_WITNESS_MAX_BYTES as usize + 1],
        )
        .unwrap();
        assert!(read_bounded_ownership_witness(&path).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn ownership_witness_open_rejects_symlinks_and_does_not_block_on_fifos() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target");
        let linked = temp.path().join("linked-marker");
        std::fs::write(&target, b"target marker").unwrap();
        symlink(&target, &linked).unwrap();
        assert!(read_bounded_ownership_witness(&linked).unwrap().is_none());

        let fifo = temp.path().join("fifo-marker");
        let output = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .output()
            .unwrap();
        assert!(output.status.success());
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            assert!(sender.send(read_bounded_ownership_witness(&fifo)).is_ok());
        });
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(1)),
            Ok(Ok(None))
        ));
    }
}

#[cfg(test)]
mod registered_removal_failure_tests {
    use super::CleanupStatusLimits;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use super::{
        MAX_ORPHAN_RESIDUE_ENUMERATED_ENTRIES, MAX_ORPHAN_RESIDUE_ENUMERATED_NAME_BYTES,
        ORPHAN_RESIDUE_SCAN_BUDGET, OrphanRemovePass, OrphanResidueBudget, PinnedOrphanRoot,
        collect_orphan_residue, open_directory_at, remove_orphan_residue_pass,
        tracked_tree_contains_directory,
    };
    use crate::{SessionCleanupState, SessionOrigin, SessionStatus, git::with_git_deadline};
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use std::ffi::CString;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use std::os::fd::AsRawFd;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    #[test]
    fn archive_removal_has_one_bounded_proof_budget() {
        let now = std::time::Instant::now();
        assert_eq!(
            super::archive_cleanup_deadline(now, None, None),
            now + Duration::from_secs(60),
        );
        let outer = now + Duration::from_secs(8);
        let worker = now + Duration::from_secs(4);
        assert_eq!(
            super::archive_cleanup_deadline(now, Some(outer), Some(worker)),
            worker,
        );
        assert_eq!(
            super::archive_cleanup_deadline(now, Some(worker), Some(outer)),
            worker,
        );
        let expired = now - Duration::from_secs(1);
        assert_eq!(
            super::archive_cleanup_deadline(now, Some(expired), None),
            expired,
        );
        assert_eq!(
            super::archive_cleanup_deadline(now, None, Some(expired)),
            expired,
        );
    }

    #[test]
    fn removal_budget_wiring_preserves_status_and_worker_limits() {
        let before = std::time::Instant::now();
        let ordinary = CleanupStatusLimits::for_removal(None, 123, 456, false);
        let archive = CleanupStatusLimits::for_removal(None, 123, 456, true);
        let after = std::time::Instant::now();
        assert!(ordinary.deadline >= before + Duration::from_secs(15));
        assert!(ordinary.deadline <= after + Duration::from_secs(15));
        assert!(archive.deadline >= before + Duration::from_secs(60));
        assert!(archive.deadline <= after + Duration::from_secs(60));
        assert_eq!((archive.output_bytes, archive.path_fields), (123, 456));
        let outer = before + Duration::from_secs(2);
        let _guard = crate::git::limit_git_until(outer);
        let bounded = CleanupStatusLimits::for_removal(None, 123, 456, true);
        assert_eq!(bounded.deadline, outer);
    }

    fn initialized_repository(root: &Path) -> std::path::PathBuf {
        let repository = root.join("repository");
        std::fs::create_dir_all(&repository).unwrap();
        git(&repository, &["init", "-q", "-b", "main"]);
        git(&repository, &["config", "user.name", "Cleanup test"]);
        git(
            &repository,
            &["config", "user.email", "cleanup@example.invalid"],
        );
        git(&repository, &["commit", "--allow-empty", "-qm", "initial"]);
        repository
    }

    fn git(root: &Path, args: &[&str]) {
        let mut command = Command::new("git");
        let git_keys = std::env::vars_os()
            .map(|(key, _)| key)
            .chain(command.get_envs().map(|(key, _)| key.to_os_string()))
            .filter(|key| key.to_string_lossy().starts_with("GIT_"))
            .collect::<Vec<_>>();
        for key in git_keys {
            command.env_remove(key);
        }
        let output = command.args(args).current_dir(root).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn remove_worktree_admin_directory(worktree: &Path) {
        let pointer = std::fs::read_to_string(worktree.join(".git")).unwrap();
        let gitdir = pointer
            .trim()
            .strip_prefix("gitdir:")
            .expect("linked worktree has a gitdir pointer")
            .trim();
        let gitdir = Path::new(gitdir);
        let gitdir = if gitdir.is_absolute() {
            gitdir.to_path_buf()
        } else {
            worktree.join(gitdir)
        };
        std::fs::remove_dir_all(gitdir).unwrap();
    }

    #[test]
    fn force_cleanup_refuses_a_nonterminal_session_without_changing_its_checkout() {
        let owner = tempfile::tempdir().unwrap();
        let repository = initialized_repository(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let session = broker.start_worktree("continuing work", None).unwrap();
        let worktree = Path::new(&session.worktree_path).to_path_buf();
        let evidence = worktree.join("must-survive.txt");
        std::fs::write(&evidence, b"still in use").unwrap();
        let branch_ref = format!("refs/heads/{}", session.branch);

        let error = broker.cleanup(session.id, true).unwrap_err();

        assert!(matches!(
            error,
            crate::BrokerOpError::CleanupSessionNotTerminal { id, .. } if id == session.id
        ));
        assert!(worktree.is_dir());
        assert_eq!(std::fs::read(evidence).unwrap(), b"still in use");
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Open
        );
        assert!(broker.repo.resolve_ref(&branch_ref).is_some());
    }

    #[test]
    fn cleaned_session_does_not_authorize_removing_a_recreated_path() {
        let owner = tempfile::tempdir().unwrap();
        let repository = initialized_repository(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let session = broker
            .start_worktree("already-cleaned path reuse", None)
            .unwrap();
        let worktree = Path::new(&session.worktree_path).to_path_buf();
        broker.close(session.id).unwrap();

        let closed = broker.store().session(session.id).unwrap();
        assert_eq!(closed.status, SessionStatus::Closed);
        assert_eq!(closed.cleanup_state, SessionCleanupState::Closed);
        assert!(worktree.is_dir());

        broker.cleanup(session.id, false).unwrap();
        let cleaned = broker.store().session(session.id).unwrap();
        assert_eq!(cleaned.status, SessionStatus::Cleaned);
        assert_eq!(cleaned.cleanup_state, SessionCleanupState::Cleaned);
        assert!(!worktree.exists());
        broker.cleanup(session.id, false).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        let replacement = worktree.join("new-owner-data.txt");
        std::fs::write(&replacement, b"not this session's checkout").unwrap();

        let error = broker.cleanup(session.id, true).unwrap_err();

        assert!(matches!(
            error,
            crate::BrokerOpError::CleanupSessionNotTerminal { id, state }
                if id == session.id && state.contains("recreated")
        ));
        assert_eq!(
            std::fs::read(replacement).unwrap(),
            b"not this session's checkout"
        );
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Cleaned
        );
    }

    #[test]
    fn adopted_archive_path_requires_an_exact_nonprimary_linked_worktree() {
        let owner = tempfile::tempdir().unwrap();
        let repository = initialized_repository(owner.path());
        let linked = owner.path().join("adopted-linked-worktree");
        let linked_arg = linked.to_string_lossy().into_owned();
        git(
            &repository,
            &[
                "worktree",
                "add",
                "-b",
                "adopted-cleanup-fixture",
                &linked_arg,
            ],
        );
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let adopted = broker.adopt(&linked, Some("exact adopted path")).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);

        assert_eq!(adopted.origin, SessionOrigin::Adopted);
        assert!(
            broker
                .registered_adopted_worktree_matches(
                    &adopted,
                    Path::new(&adopted.worktree_path),
                    deadline,
                )
                .unwrap()
        );

        let mut primary_target = adopted.clone();
        primary_target.worktree_path = repository.to_string_lossy().into_owned();
        assert!(
            !broker
                .registered_adopted_worktree_matches(&primary_target, &repository, deadline,)
                .unwrap()
        );

        let foreign_parent = owner.path().join("foreign");
        let foreign_repository = initialized_repository(&foreign_parent);
        let mut foreign_target = adopted.clone();
        foreign_target.worktree_path = foreign_repository.to_string_lossy().into_owned();
        assert!(!broker
            .registered_adopted_worktree_matches(
                &foreign_target,
                &foreign_repository,
                deadline,
            )
            .unwrap());

        #[cfg(unix)]
        {
            let alias = owner.path().join("adopted-path-alias");
            std::os::unix::fs::symlink(&linked, &alias).unwrap();
            let mut symlink_target = adopted.clone();
            symlink_target.worktree_path = alias.to_string_lossy().into_owned();
            assert!(
                !broker
                    .registered_adopted_worktree_matches(&symlink_target, &alias, deadline)
                    .unwrap()
            );
        }
    }

    fn repository_with_ignored_cleanup_fixture(root: &Path) -> std::path::PathBuf {
        let repository = initialized_repository(root);
        std::fs::write(
            repository.join(".gitignore"),
            "/.aethyme/\n/target/\n/local-dataset/\n",
        )
        .unwrap();
        std::fs::write(repository.join("README.md"), "tracked fixture\n").unwrap();
        git(&repository, &["add", ".gitignore", "README.md"]);
        git(&repository, &["commit", "-qm", "cleanup fixture"]);
        std::fs::create_dir_all(repository.join(".aethyme")).unwrap();
        std::fs::write(
            repository.join(".aethyme/config.toml"),
            "[cleanup]\nstrict = false\n",
        )
        .unwrap();
        repository
    }

    #[test]
    fn unavailable_landing_proof_does_not_mask_checkout_inspection_failure() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let session = broker
            .start_worktree("unavailable proof preflight", None)
            .unwrap();
        let worktree = Path::new(&session.worktree_path);
        let limits = || {
            CleanupStatusLimits::new(
                None,
                crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
                crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            )
        };
        let (disposition, reason, provenance) = broker
            .cleanup_eligibility_with_provenance(worktree, limits(), |_| {
                Err(crate::BrokerOpError::RepresentationUnavailable {
                    reason: "deterministic exhausted landing budget".into(),
                })
            })
            .unwrap();
        assert_eq!(disposition, crate::CleanupDisposition::UnprovenProvenance);
        assert!(reason.contains("deterministic exhausted landing budget"));
        assert!(provenance.is_none());
        assert!(worktree.exists());

        let error = broker.cleanup_eligibility_with_provenance(worktree, limits(), |_| {
            Err(crate::BrokerOpError::CleanupResolveRefused {
                id: session.id,
                reason: "non-representation failure".into(),
            })
        });
        assert!(matches!(
            error,
            Err(crate::BrokerOpError::CleanupResolveRefused { .. })
        ));

        std::fs::write(worktree.join("retained-untracked.txt"), "unique work").unwrap();
        let (disposition, _, _) = broker
            .cleanup_eligibility_with_provenance(worktree, limits(), |_| {
                panic!("dirty preflight must precede landing inspection")
            })
            .unwrap();
        assert_eq!(disposition, crate::CleanupDisposition::Dirty);

        let (disposition, _, _) = broker
            .cleanup_eligibility_with_provenance(
                worktree,
                CleanupStatusLimits::new(None, 1, 1),
                |_| panic!("incomplete status must not become unavailable landing proof"),
            )
            .unwrap();
        assert_eq!(disposition, crate::CleanupDisposition::InspectionFailed);
        assert_eq!(
            std::fs::read_to_string(worktree.join("retained-untracked.txt")).unwrap(),
            "unique work"
        );
    }

    fn start_represented_cleanup_session(
        broker: &mut crate::Broker,
        label: &str,
    ) -> (crate::Session, std::path::PathBuf) {
        start_landed_cleanup_session(broker, label, aethyme_testkit::MergeStyle::MergeCommit)
    }

    /// A squash landing represents the session head without making it
    /// reachable, so cleanup still needs an archive to remove the checkout.
    fn start_landed_cleanup_session(
        broker: &mut crate::Broker,
        label: &str,
        style: aethyme_testkit::MergeStyle,
    ) -> (crate::Session, std::path::PathBuf) {
        let session = broker.start_worktree(label, None).unwrap();
        let worktree = Path::new(&session.worktree_path).to_path_buf();
        std::fs::write(worktree.join("session-change.txt"), "represented\n").unwrap();
        git(&worktree, &["add", "session-change.txt"]);
        git(&worktree, &["commit", "-qm", "represented cleanup head"]);
        // The recovery fixture must represent the session head before
        // cleanup starts: land it the way work lands, by pull request.
        aethyme_testkit::land_as_pull_request(broker.main_root(), &session.branch, style);
        (session, worktree)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn create_pending_archive_cleanup_intent(
        broker: &crate::Broker,
        session: &crate::Session,
        worktree: &Path,
    ) -> std::path::PathBuf {
        let branch_ref = format!("refs/heads/{}", session.branch);
        let checkout = crate::git::GitRepo::discover(worktree).unwrap();
        let proof = checkout
            .finish_cleanup_recovery_proof(&branch_ref)
            .expect("spawned checkout has a root generation witness");
        let main_root = broker.main_root().canonicalize().unwrap();
        let common_dir = broker.main_git_common_dir().unwrap();
        let intent = crate::archive_cleanup::ArchiveCleanupIntent {
            schema_version: crate::archive_cleanup::ARCHIVE_CLEANUP_INTENT_SCHEMA_VERSION,
            policy_version: crate::archive_cleanup::ARCHIVE_CLEANUP_POLICY_VERSION,
            session_id: session.id,
            repository_key: crate::host_state::repository_key(&main_root, Some(&common_dir)),
            repository_root: main_root.to_string_lossy().into_owned(),
            worktree_path: proof.worktree_path,
            branch_ref: proof.branch_ref,
            branch_tip: proof.branch_tip,
            head: proof.head,
            plan_digest: "a".repeat(64),
            archive_path: main_root
                .join("recovery-archives")
                .join(format!("{}-archive", session.id))
                .to_string_lossy()
                .into_owned(),
            archive_manifest_sha256: "b".repeat(64),
            ignored_policy_sha256: "c".repeat(64),
            root_generation_sha256: proof.root_generation_sha256.unwrap(),
            worktree_device: proof.worktree_device,
            worktree_inode: proof.worktree_inode,
            git_pointer_device: proof.git_pointer_device,
            git_pointer_inode: proof.git_pointer_inode,
            git_admin_path: proof.git_admin_path,
            git_admin_device: proof.git_admin_device,
            git_admin_inode: proof.git_admin_inode,
            git_common_path: proof.git_common_path,
            git_common_device: proof.git_common_device,
            git_common_inode: proof.git_common_inode,
            mount_identity_sha256: "d".repeat(64),
            disposable_ignored_directory_roots: Vec::new(),
            residual_entries: Vec::new(),
        };
        let directory = crate::archive_cleanup::intent_directory(&main_root);
        std::fs::create_dir_all(&directory).unwrap();
        crate::host_state::protect_host_state_path(&directory, true).unwrap();
        let path = crate::archive_cleanup::intent_path(&directory, session.id).unwrap();
        crate::archive_cleanup::write_new(&path, &intent).unwrap();
        path
    }

    fn persist_finish_cleanup_intent(
        broker: &mut crate::Broker,
        session: &crate::Session,
        worktree: &Path,
    ) -> crate::events::FinishCleanupRecoveryProof {
        persist_finish_cleanup_intent_with_schema(broker, session, worktree, 3)
    }

    fn persist_finish_cleanup_intent_with_schema(
        broker: &mut crate::Broker,
        session: &crate::Session,
        worktree: &Path,
        schema_version: u8,
    ) -> crate::events::FinishCleanupRecoveryProof {
        let branch_ref = format!("refs/heads/{}", session.branch);
        let checkout = crate::git::GitRepo::discover(worktree).unwrap();
        let mut proof = checkout
            .finish_cleanup_recovery_proof(&branch_ref)
            .expect("the represented linked checkout must yield a durable recovery proof");
        proof.schema_version = schema_version;
        if schema_version < 3 {
            proof.root_generation_sha256 = None;
        }
        if schema_version >= 2 {
            let policy = crate::AutoCleanupPolicy::load(broker.main_root()).unwrap();
            proof.disposable_ignored_root_prefixes =
                crate::auto_cleanup::disposable_ignored_directory_prefixes(worktree, &policy)
                    .unwrap();
        }
        let payload = crate::events::session_finish_cleanup_started_payload_with_proof(
            true,
            true,
            Some(&proof),
        );
        broker
            .store()
            .begin_finish_cleanup(session.id, &payload)
            .unwrap();
        proof
    }

    fn advance_schema_floor(database: &Path) {
        let mut conn = rusqlite::Connection::open(database).unwrap();
        let tx = conn.transaction().unwrap();
        let newer = crate::SCHEMA_VERSION + 1;
        for key in ["schema_version", "min_compatible_schema"] {
            assert_eq!(
                tx.execute(
                    "UPDATE meta SET value=?2 WHERE key=?1",
                    rusqlite::params![key, newer.to_string()]
                )
                .unwrap(),
                1
            );
        }
        tx.commit().unwrap();
    }

    fn assert_new_schema_refusal(error: &crate::BrokerOpError) {
        assert!(
            matches!(error, crate::BrokerOpError::Store(crate::BrokerError::SchemaTooNew { found, supported })
            if *found == crate::SCHEMA_VERSION + 1 && *supported == crate::SCHEMA_VERSION),
            "{error:?}"
        );
    }

    #[test]
    fn incomplete_bounded_status_keeps_a_closed_cleanup_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = repository_with_ignored_cleanup_fixture(tmp.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "bounded status refusal");
        broker.close(session.id).unwrap();

        let first = worktree.join("untracked-one.txt");
        let second = worktree.join("untracked-two.txt");
        std::fs::write(&first, "keep one\n").unwrap();
        std::fs::write(&second, "keep two\n").unwrap();
        let closed_session = broker.store().session(session.id).unwrap();
        let _claim = broker.claim_worktree_lifecycle().unwrap();

        let error = broker
            .cleanup_under_lifecycle_claim_with_status_limits(
                &closed_session,
                false,
                None,
                CleanupStatusLimits::new(None, 1024 * 1024, 1),
            )
            .unwrap_err();
        assert!(
            error.to_string().contains("cleanup inspection failed"),
            "an incomplete status inventory must become an explicit cleanup refusal: {error}"
        );
        assert!(
            worktree.is_dir(),
            "incomplete inspection removed the checkout"
        );
        assert_eq!(std::fs::read(first).unwrap(), b"keep one\n");
        assert_eq!(std::fs::read(second).unwrap(), b"keep two\n");
    }

    /// A live producer (it holds the checkout's lock) is a hard stop for
    /// cleanup, forced or not; so is a marker whose producer is not proved
    /// gone. The marker a producer proved gone left behind is not: the
    /// snapshot-era removal rules pass it, and the checkout goes.
    #[cfg(unix)]
    #[test]
    fn a_live_artifact_producer_stops_cleanup_and_only_a_proved_gone_producers_marker_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let root = repository_with_ignored_cleanup_fixture(tmp.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "stale artifact marker cleanup");
        broker.close(session.id).unwrap();
        let producing = crate::file_lock::artifact_use::begin_artifact_use(
            broker.main_root(),
            &worktree,
            session.id,
            "test:live-gate",
        )
        .unwrap();

        for force in [false, true] {
            let error = broker.cleanup(session.id, force).unwrap_err();
            assert!(
                matches!(
                    error,
                    crate::BrokerOpError::CleanupArtifactUseRetained { id, .. } if id == session.id
                ),
                "force={force}: {error:?}"
            );
            assert!(
                error.to_string().contains("producer is active"),
                "force={force}: {error}"
            );
            assert!(worktree.is_dir(), "force={force} removed the checkout");
        }

        // The producer died: its lock is gone and its marker stays. A
        // marker whose producer is not proved gone (here, none recorded)
        // refuses cleanup, forced or not.
        drop(producing);
        let marker_dir = {
            let leaked = crate::file_lock::artifact_use::write_running_marker_for_test(
                broker.main_root(),
                &worktree,
                "no-identity",
                None,
            )
            .unwrap();
            leaked.parent().unwrap().to_path_buf()
        };
        let unproven_recorder = crate::phase_telemetry::Recorder::default();
        for force in [false, true] {
            let _installed = crate::phase_telemetry::install(unproven_recorder.clone());
            let error = broker.cleanup(session.id, force).unwrap_err();
            assert!(
                matches!(
                    error,
                    crate::BrokerOpError::CleanupArtifactUseRetained { id, .. } if id == session.id
                ),
                "force={force}: {error:?}"
            );
            assert!(
                error.to_string().contains("not proved gone"),
                "force={force}: {error}"
            );
            assert!(worktree.is_dir(), "force={force} removed the checkout");
        }
        assert_eq!(
            unproven_recorder
                .totals()
                .1
                .get("cleanup_artifact_use_unproven")
                .copied(),
            Some(2)
        );
        // Every marker left is that of a producer proved gone.
        for entry in std::fs::read_dir(&marker_dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        {
            use std::os::unix::process::CommandExt;
            let mut child = std::process::Command::new("sleep")
                .arg("30")
                .process_group(0)
                .spawn()
                .unwrap();
            let pid = i32::try_from(child.id()).unwrap();
            let identity =
                crate::file_lock::artifact_use::ProcessStartIdentity::capture(pid, pid).unwrap();
            child.kill().unwrap();
            child.wait().unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !crate::gates::gate_process_group_absent(pid)
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            crate::file_lock::artifact_use::write_running_marker_for_test(
                broker.main_root(),
                &worktree,
                "exited-producer",
                Some(identity),
            )
            .unwrap();
        }
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.cleanup(session.id, true).unwrap();
        }
        assert!(!worktree.exists());
        assert_eq!(
            recorder
                .totals()
                .1
                .get("cleanup_artifact_markers_passed")
                .copied(),
            Some(1)
        );
    }

    /// The artifact-use layout of a checkout the cleanup just removed goes in
    /// the same step, once nothing is left in its marker directory.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn cleanup_removes_the_artifact_use_layout_of_the_checkout_it_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = repository_with_ignored_cleanup_fixture(tmp.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "layout removed with checkout");
        broker.close(session.id).unwrap();
        let runtime = broker
            .main_root()
            .join(".aethyme")
            .join("run")
            .join("artifact-use");
        // A producer that finished leaves its layout behind.
        drop(
            crate::file_lock::artifact_use::begin_artifact_use(
                broker.main_root(),
                &worktree,
                session.id,
                "test:finished-gate",
            )
            .unwrap(),
        );
        for entry in std::fs::read_dir(
            std::fs::read_dir(&runtime)
                .unwrap()
                .find_map(|entry| {
                    let path = entry.unwrap().path();
                    path.to_string_lossy().ends_with(".markers").then_some(path)
                })
                .unwrap(),
        )
        .unwrap()
        {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        assert!(std::fs::read_dir(&runtime).unwrap().count() > 0);

        broker.cleanup(session.id, true).unwrap();
        assert!(!worktree.exists());
        let left: Vec<_> = std::fs::read_dir(&runtime)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "layout left behind: {left:?}");
    }

    /// The adopted-checkout path of cleanup is its own return, with its own
    /// release of the layout: an adopted session's checkout goes through
    /// `git worktree remove`, not the spawned-checkout path above.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn adopted_cleanup_removes_the_artifact_use_layout_of_the_checkout_it_removed() {
        let owner = tempfile::tempdir().unwrap();
        let repository = initialized_repository(owner.path());
        let worktree = owner.path().join("adopted-layout-checkout");
        let worktree_text = worktree.to_string_lossy().into_owned();
        git(
            &repository,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "fixture-adopted-layout",
                &worktree_text,
                "HEAD",
            ],
        );
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let adopted = broker
            .adopt(&worktree, Some("layout removed with adopted checkout"))
            .unwrap();
        broker.close(adopted.id).unwrap();
        let runtime = broker
            .main_root()
            .join(".aethyme")
            .join("run")
            .join("artifact-use");
        drop(
            crate::file_lock::artifact_use::begin_artifact_use(
                broker.main_root(),
                &worktree,
                adopted.id,
                "test:finished-adopted-gate",
            )
            .unwrap(),
        );
        for entry in std::fs::read_dir(
            std::fs::read_dir(&runtime)
                .unwrap()
                .find_map(|entry| {
                    let path = entry.unwrap().path();
                    path.to_string_lossy().ends_with(".markers").then_some(path)
                })
                .unwrap(),
        )
        .unwrap()
        {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        assert!(std::fs::read_dir(&runtime).unwrap().count() > 0);

        broker.cleanup(adopted.id, true).unwrap();
        assert!(!worktree.exists());
        let left: Vec<_> = std::fs::read_dir(&runtime)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "layout left behind: {left:?}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unresolved_archive_intent_blocks_even_forced_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let root = repository_with_ignored_cleanup_fixture(tmp.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let (session, worktree) = start_landed_cleanup_session(
            &mut broker,
            "archive intent pending cleanup",
            aethyme_testkit::MergeStyle::Squash,
        );
        broker.close(session.id).unwrap();
        let intent_path = create_pending_archive_cleanup_intent(&broker, &session, &worktree);
        assert!(
            intent_path.starts_with(broker.main_root()),
            "intent must live under the authoritative broker repository root"
        );
        assert!(
            !intent_path.starts_with(&worktree),
            "intent must survive removal of the candidate worktree"
        );
        let archive_path = broker
            .main_root()
            .join("recovery-archives")
            .join(format!("{}-archive", session.id));
        assert!(
            !intent_path.starts_with(&archive_path),
            "intent must remain outside the immutable archive"
        );
        let branch_before = broker.repo.resolve_ref(&session.branch).unwrap();

        let error = broker.cleanup(session.id, true).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("durable archive cleanup intent is pending"),
            "forced cleanup must report the pending intent and retain the candidate: {error}"
        );
        assert!(
            worktree.is_dir(),
            "pending intent cleanup removed the worktree"
        );
        assert_eq!(
            broker.repo.resolve_ref(&session.branch),
            Some(branch_before),
            "pending intent cleanup removed the branch"
        );
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(
            intent_path.is_file(),
            "pending intent was consumed by ordinary cleanup"
        );

        let cleanup_plan = broker.cleanup_resolve_plan(session.id).unwrap();
        let archive_error = broker
            .cleanup_after_recovery_archive(session.id, &cleanup_plan, &archive_path)
            .unwrap_err();
        assert!(
            archive_error
                .to_string()
                .contains("durable archive cleanup intent is pending"),
            "archive-guarded cleanup must not bypass an unresolved intent: {archive_error}"
        );
        assert!(worktree.is_dir());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unreadable_archive_intents_retain_the_candidate() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let root = repository_with_ignored_cleanup_fixture(tmp.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "invalid archive intent cleanup");
        broker.close(session.id).unwrap();
        let path = create_pending_archive_cleanup_intent(&broker, &session, &worktree);
        let mut unsupported =
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
        unsupported["schema_version"] = serde_json::json!(999);

        for invalid in [
            b"not json".to_vec(),
            serde_json::to_vec(&unsupported).unwrap(),
            vec![b'x'; 32 * 1024 * 1024 + 1],
        ] {
            std::fs::write(&path, invalid).unwrap();
            crate::host_state::protect_host_state_path(&path, false).unwrap();
            let error = broker.cleanup(session.id, true).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("archive cleanup state could not be verified"),
                "invalid intent did not fail closed: {error}"
            );
            assert!(
                worktree.is_dir(),
                "invalid intent cleanup removed the worktree"
            );
        }

        std::fs::remove_file(&path).unwrap();
        let target = tmp.path().join("operator-choice.json");
        std::fs::write(&target, b"operator bytes").unwrap();
        symlink(&target, &path).unwrap();
        let error = broker.cleanup(session.id, true).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("archive cleanup state could not be verified"),
            "symlink intent did not fail closed: {error}"
        );
        assert!(
            worktree.is_dir(),
            "symlink intent cleanup removed the worktree"
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"operator bytes");
    }

    #[test]
    fn incomplete_status_refuses_interrupted_finish_recovery() {
        let tmp = tempfile::tempdir().unwrap();
        let root = repository_with_ignored_cleanup_fixture(tmp.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "bounded finish recovery status");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        let closed = broker.store().session(session.id).unwrap();
        let limits = CleanupStatusLimits::new(None, 1024 * 1024, 0);

        assert!(
            broker
                .interrupted_finish_cleanup_proof_with_status_limits(&closed, limits)
                .is_none(),
            "an incomplete --ignored=matching status inventory must not authorize recovery"
        );

        let _claim = broker.claim_worktree_lifecycle().unwrap();
        let error = broker
            .cleanup_under_lifecycle_claim_with_status_limits(
                &closed,
                false,
                None,
                CleanupStatusLimits::new(
                    Some(std::time::Instant::now() - std::time::Duration::from_millis(1)),
                    1024 * 1024,
                    crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
                ),
            )
            .unwrap_err();
        assert!(
            error.to_string().contains("cleanup inspection failed"),
            "bounded status failure must become an explicit cleanup refusal: {error}"
        );
        assert!(worktree.is_dir(), "incomplete proof removed the worktree");
        assert!(worktree.join("session-change.txt").is_file());
        assert!(!worktree.join("README.md").exists());
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(
            broker.repo.resolve_ref(&proof.branch_ref).is_some(),
            "incomplete status proof must retain the represented branch"
        );
    }

    #[test]
    fn lifecycle_claim_refuses_a_floor_raised_after_controller_open() {
        let tmp = tempfile::tempdir().unwrap();
        let root = initialized_repository(tmp.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let database = broker.store().db_path().to_path_buf();
        let reached_claim = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = std::sync::Arc::clone(&reached_claim);
        broker.worktree_lifecycle_test_observer = Some(std::sync::Arc::new(move |_| {
            observed.store(true, std::sync::atomic::Ordering::SeqCst);
        }));
        advance_schema_floor(&database);
        let error = broker.claim_worktree_lifecycle().unwrap_err();
        assert_new_schema_refusal(&error);
        assert!(!reached_claim.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!storage.worktree_root().exists());
    }

    /// Reported from Mockup: a start holds this claim for 20-25 s under load, and
    /// the next start gave up after 10 s with no session and no worktree.
    #[test]
    fn start_waits_for_a_lifecycle_claim_held_past_ten_seconds() {
        let tmp = tempfile::tempdir().unwrap();
        let root = initialized_repository(tmp.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let claim = crate::file_lock::acquire_repository_lifecycle_lock(&root).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(11));
            drop(claim);
        });
        let session = broker.start_worktree("wait for the holder", None).unwrap();
        release.join().unwrap();
        assert_eq!(broker.store().live_sessions().unwrap().len(), 1);
        assert!(std::path::Path::new(&session.worktree_path).exists());
    }

    #[test]
    fn start_rechecks_the_floor_after_waiting_for_the_lifecycle_claim() {
        let tmp = tempfile::tempdir().unwrap();
        let root = initialized_repository(tmp.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let database = broker.store().db_path().to_path_buf();
        let claim = crate::file_lock::acquire_repository_lifecycle_lock(&root).unwrap();
        let held = std::sync::Arc::new(std::sync::Mutex::new(Some(claim)));
        let held_at_boundary = std::sync::Arc::clone(&held);
        let reached = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reached_at_boundary = std::sync::Arc::clone(&reached);
        broker.worktree_lifecycle_test_observer = Some(std::sync::Arc::new(move |_| {
            reached_at_boundary.store(true, std::sync::atomic::Ordering::SeqCst);
            advance_schema_floor(&database);
            drop(held_at_boundary.lock().unwrap().take());
        }));
        let before = git_head(&root);
        let error = broker
            .start_worktree("must not allocate", None)
            .unwrap_err();
        assert_new_schema_refusal(&error);
        assert!(reached.load(std::sync::atomic::Ordering::SeqCst));
        assert!(
            !storage.worktree_root().exists(),
            "refusal must precede root preparation"
        );
        assert!(broker.store().live_sessions().unwrap().is_empty());
        assert_eq!(git_head(&root), before);
        // The failed post-acquisition check must release the claim.
        drop(crate::file_lock::acquire_repository_lifecycle_lock(&root).unwrap());
    }

    #[test]
    fn stale_controller_force_cleanup_preserves_registered_and_orphan_checkouts() {
        for orphan in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = initialized_repository(tmp.path());
            let storage = crate::test_storage::TestStorage::new();
            let mut broker = storage.open(&root).unwrap();
            let session = broker
                .start_worktree("preserve while incompatible", None)
                .unwrap();
            broker.close(session.id).unwrap();
            let path = Path::new(&session.worktree_path);
            let evidence = path.join("service-data.txt");
            std::fs::write(&evidence, b"must survive").unwrap();
            if orphan {
                remove_worktree_admin_directory(path);
            }
            let database = broker.store().db_path().to_path_buf();
            let before = broker.store().session(session.id).unwrap();
            advance_schema_floor(&database);
            let error = broker.cleanup(session.id, true).unwrap_err();
            assert_new_schema_refusal(&error);
            assert_eq!(std::fs::read(&evidence).unwrap(), b"must survive");
            assert_eq!(
                broker.store().session(session.id).unwrap().cleanup_state,
                before.cleanup_state
            );
            let branch = format!("refs/heads/{}", session.branch);
            assert!(broker.repo.resolve_ref(&branch).is_some());
        }
    }

    fn git_head(root: &Path) -> Vec<u8> {
        let mut command = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let output = command
            .current_dir(root)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        output.stdout
    }

    #[test]
    fn non_force_orphan_cleanup_without_finish_intent_preserves_user_data() {
        for remove_pointer in [false, true] {
            let owner = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let repository = initialized_repository(owner.path());
            let storage = crate::test_storage::TestStorage::new();
            let mut broker = storage.open(&repository).unwrap();
            let session = broker
                .start_worktree("manual orphan without finish intent", None)
                .unwrap();
            let worktree = Path::new(&session.worktree_path).to_path_buf();
            broker.close(session.id).unwrap();
            let evidence = worktree.join("unique-user-data.txt");
            std::fs::write(&evidence, b"keep this unreviewed data").unwrap();
            remove_worktree_admin_directory(&worktree);
            if remove_pointer {
                std::fs::remove_file(worktree.join(".git")).unwrap();
            }

            let result = broker.cleanup(session.id, false);

            assert!(
                result.is_err(),
                "a manual orphan without finish intent must remain inspection-only"
            );
            assert_eq!(
                std::fs::read(&evidence).unwrap(),
                b"keep this unreviewed data",
                "manual admin loss must not authorize discarding user data"
            );
            assert_eq!(
                broker.store().session(session.id).unwrap().cleanup_state,
                SessionCleanupState::Closed
            );
            assert!(
                crate::git::GitRepo::discover(&repository)
                    .unwrap()
                    .resolve_ref(&format!("refs/heads/{}", session.branch))
                    .is_some(),
                "a proofless orphan must retain its branch"
            );
        }
    }

    #[test]
    fn a_retired_checkout_tombstone_is_never_reported_as_an_orphaned_checkout() {
        let owner = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let repository = initialized_repository(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let session = broker
            .start_worktree("retired checkout leaves a tombstone", None)
            .unwrap();
        let worktree = Path::new(&session.worktree_path).to_path_buf();
        broker.close(session.id).unwrap();
        // What retirement leaves: Git's registration gone, and a directory
        // holding only the tombstone note at the checkout path.
        remove_worktree_admin_directory(&worktree);
        std::fs::remove_dir_all(&worktree).unwrap();
        std::fs::create_dir(&worktree).unwrap();
        let note = worktree.join("ARCHIVED-SESSION.txt");
        std::fs::write(&note, "aethyme: retired session checkout\narchive: none\n").unwrap();
        assert!(crate::broker::is_checkout_tombstone(&worktree));

        let plan = broker.cleanup_plan().unwrap();

        if let Some(item) = plan
            .worktrees
            .iter()
            .find(|item| item.session_id == session.id)
        {
            assert!(
                !item.worktree_present,
                "a tombstone is not a retained checkout: {item:?}"
            );
            assert_eq!(item.estimated_bytes, Some(0));
            assert!(
                !item.reason.contains("not a usable worktree")
                    && !item.reason.contains("orphaned checkout"),
                "a tombstone must not be reported as an orphan: {}",
                item.reason
            );
        }
        assert_eq!(plan.retained_worktree_count, 0);
        assert_eq!(
            std::fs::read_to_string(&note).unwrap(),
            "aethyme: retired session checkout\narchive: none\n",
            "planning must leave the tombstone untouched"
        );
    }

    #[test]
    fn explicit_force_can_remove_a_positively_identified_same_repository_orphan() {
        let owner = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let repository = initialized_repository(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let session = broker
            .start_worktree("explicitly forced same repository orphan", None)
            .unwrap();
        let worktree = Path::new(&session.worktree_path).to_path_buf();
        broker.close(session.id).unwrap();
        let evidence = worktree.join("discarded-by-explicit-force.txt");
        std::fs::write(&evidence, b"explicit force is a discard request").unwrap();
        remove_worktree_admin_directory(&worktree);

        broker.cleanup(session.id, true).unwrap();

        assert!(!worktree.exists());
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Cleaned
        );
        assert!(
            crate::git::GitRepo::discover(&repository)
                .unwrap()
                .resolve_ref(&format!("refs/heads/{}", session.branch))
                .is_none(),
            "explicit force should remove the owned session branch"
        );
    }

    #[test]
    fn registered_finish_recovery_obeys_strict_policy_flip_and_manual_residue_removal() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "registered recovery strict flip");

        let cache = worktree.join("target");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
        std::fs::write(cache.join("payload"), b"known ignored output").unwrap();
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        let closed = broker.store().session(session.id).unwrap();
        assert_eq!(
            broker.interrupted_finish_cleanup_proof(&closed),
            Some(proof.clone()),
            "the represented interrupted finish must be recoverable before policy changes"
        );
        assert!(broker.store().live_sessions().unwrap().is_empty());

        std::fs::write(
            repository.join(".aethyme/config.toml"),
            "[cleanup]\nstrict = true\n",
        )
        .unwrap();
        let error = broker.cleanup(session.id, false).unwrap_err();
        assert!(
            worktree.exists(),
            "strict policy unexpectedly removed the checkout with ignored residue: {error}"
        );
        assert!(cache.join("payload").is_file());
        assert!(worktree.join("session-change.txt").is_file());
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());

        // Strict mode permits finish recovery once the operator has removed
        // every ignored leftover by hand.
        std::fs::remove_dir_all(&cache).unwrap();
        let closed = broker.store().session(session.id).unwrap();
        assert_eq!(
            broker.interrupted_finish_cleanup_proof(&closed),
            Some(proof.clone())
        );
        broker.cleanup(session.id, false).unwrap();
        assert!(!worktree.exists());
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_none());
    }

    #[test]
    fn orphan_finish_recovery_requires_strict_policy_to_be_disabled() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan recovery strict flip");

        let residue = worktree.join("target/saved-session.json");
        std::fs::create_dir_all(residue.parent().unwrap()).unwrap();
        std::fs::write(&residue, b"saved session data").unwrap();
        std::fs::write(worktree.join("target/CACHEDIR.TAG"), b"cache").unwrap();
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        remove_worktree_admin_directory(&worktree);
        let closed = broker.store().session(session.id).unwrap();
        assert_eq!(
            broker.interrupted_finish_orphan_cleanup_proof(&closed),
            Some(proof.clone()),
            "the same-repository orphan must have a durable recovery proof before policy changes"
        );
        assert!(broker.store().live_sessions().unwrap().is_empty());

        std::fs::write(
            repository.join(".aethyme/config.toml"),
            "[cleanup]\nstrict = true\n",
        )
        .unwrap();
        assert_eq!(
            broker.interrupted_finish_orphan_cleanup_proof(&closed),
            Some(proof.clone()),
            "the policy flip must not alter the identity proof"
        );
        let error = broker.cleanup(session.id, false).unwrap_err();
        assert!(
            error.to_string().contains("strict cleanup"),
            "strict policy should retain orphan residue: {error}"
        );
        assert!(residue.is_file());
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());

        std::fs::write(
            repository.join(".aethyme/config.toml"),
            "[cleanup]\nstrict = false\n",
        )
        .unwrap();
        let closed = broker.store().session(session.id).unwrap();
        assert_eq!(
            broker.interrupted_finish_orphan_cleanup_proof(&closed),
            Some(proof.clone())
        );
        broker.cleanup(session.id, false).unwrap();
        assert!(!worktree.exists());
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_none());
    }

    #[test]
    fn orphan_finish_recovery_preserves_a_new_standalone_file() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan recovery late file");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        remove_worktree_admin_directory(&worktree);

        let late_file = worktree.join("late-after-git-removal.txt");
        std::fs::write(&late_file, b"preserve this file").unwrap();
        let closed = broker.store().session(session.id).unwrap();
        assert_eq!(
            broker.interrupted_finish_orphan_cleanup_proof(&closed),
            Some(proof.clone())
        );

        let error = broker.cleanup(session.id, false).unwrap_err();
        assert!(error.to_string().contains("unverified path"), "{error}");
        assert_eq!(std::fs::read(&late_file).unwrap(), b"preserve this file");
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());
    }

    #[test]
    fn orphan_finish_recovery_preserves_tracked_content_changed_after_verification() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan recovery changed tracked");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        remove_worktree_admin_directory(&worktree);

        let changed = worktree.join("README.md");
        std::fs::write(&changed, b"new content after authorization").unwrap();
        let error = broker.cleanup(session.id, false).unwrap_err();
        assert!(
            error.to_string().contains("changed after cleanup"),
            "{error}"
        );
        assert_eq!(
            std::fs::read(&changed).unwrap(),
            b"new content after authorization"
        );
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn orphan_finish_recovery_preserves_tracked_executable_mode_changes() {
        use std::os::unix::fs::PermissionsExt;

        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan recovery changed mode");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        remove_worktree_admin_directory(&worktree);

        let changed = worktree.join("README.md");
        std::fs::write(&changed, b"tracked fixture\n").unwrap();
        std::fs::set_permissions(&changed, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = broker.cleanup(session.id, false).unwrap_err();
        assert!(
            error.to_string().contains("changed executable mode"),
            "{error}"
        );
        assert_eq!(std::fs::read(&changed).unwrap(), b"tracked fixture\n");
        assert_eq!(
            std::fs::metadata(&changed).unwrap().permissions().mode() & 0o111,
            0o111
        );
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn orphan_finish_recovery_preserves_a_symlink_replacing_tracked_content() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan recovery symlink");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        remove_worktree_admin_directory(&worktree);

        let outside = owner.path().join("outside.txt");
        std::fs::write(&outside, b"outside content").unwrap();
        let tracked_path = worktree.join("README.md");
        std::os::unix::fs::symlink(&outside, &tracked_path).unwrap();
        let error = broker.cleanup(session.id, false).unwrap_err();
        assert!(error.to_string().contains("changed type"), "{error}");
        assert!(
            std::fs::symlink_metadata(&tracked_path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&outside).unwrap(), b"outside content");
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());
    }

    #[test]
    fn legacy_orphan_proof_cannot_authorize_an_ignored_directory() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "legacy orphan proof");
        let residue = worktree.join("local-dataset/saved-session.json");
        std::fs::create_dir_all(residue.parent().unwrap()).unwrap();
        std::fs::write(&residue, b"saved session data").unwrap();
        let proof = persist_finish_cleanup_intent_with_schema(&mut broker, &session, &worktree, 1);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        remove_worktree_admin_directory(&worktree);
        let closed = broker.store().session(session.id).unwrap();
        assert!(
            broker
                .interrupted_finish_orphan_cleanup_proof(&closed)
                .is_none()
        );

        let error = broker.cleanup(session.id, false).unwrap_err();
        assert!(error.to_string().contains("preserved"), "{error}");
        assert_eq!(std::fs::read(&residue).unwrap(), b"saved session data");
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn old_orphan_intent_cannot_discard_an_unknown_ignored_directory() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "old ignored prefix");
        let residue = worktree.join("local-dataset/saved-session.json");
        std::fs::create_dir_all(residue.parent().unwrap()).unwrap();
        std::fs::write(&residue, b"saved session data").unwrap();
        let mut proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        // Model a schema-3 intent captured by the old permissive classifier.
        proof
            .disposable_ignored_root_prefixes
            .push("local-dataset/".into());
        let payload = crate::events::session_finish_cleanup_started_payload_with_proof(
            true,
            true,
            Some(&proof),
        );
        broker
            .store()
            .begin_finish_cleanup(session.id, &payload)
            .unwrap();
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        remove_worktree_admin_directory(&worktree);
        let error = broker.cleanup(session.id, false).unwrap_err();
        assert!(error.to_string().contains("local-dataset"), "{error}");
        assert_eq!(std::fs::read(&residue).unwrap(), b"saved session data");
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());
    }

    #[test]
    fn legacy_v2_orphan_proof_without_root_generation_cannot_authorize_residue() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "legacy v2 orphan proof");
        let residue = worktree.join("local-dataset/saved-session.json");
        std::fs::create_dir_all(residue.parent().unwrap()).unwrap();
        std::fs::write(&residue, b"saved session data").unwrap();
        let proof = persist_finish_cleanup_intent_with_schema(&mut broker, &session, &worktree, 2);
        // Only a JJ workspace's generated metadata, never the dataset.
        assert!(
            proof
                .disposable_ignored_root_prefixes
                .iter()
                .all(|prefix| crate::vcs::is_workspace_metadata_path(prefix))
        );
        assert!(proof.root_generation_sha256.is_none());
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        remove_worktree_admin_directory(&worktree);
        let closed = broker.store().session(session.id).unwrap();
        assert!(
            broker
                .interrupted_finish_orphan_cleanup_proof(&closed)
                .is_none()
        );

        let error = broker.cleanup(session.id, false).unwrap_err();
        assert!(error.to_string().contains("preserved"), "{error}");
        assert_eq!(std::fs::read(&residue).unwrap(), b"saved session data");
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn orphan_residue_inventory_refuses_a_volume_identity_mismatch() {
        use std::os::unix::fs::MetadataExt;

        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan recovery volume check");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        let metadata = std::fs::symlink_metadata(&worktree).unwrap();
        let expected_device = metadata.dev().saturating_add(1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let mut budget = OrphanResidueBudget::new(deadline);
        let mut entries = std::collections::BTreeMap::new();
        let tracked = std::collections::BTreeMap::new();
        let mut root = PinnedOrphanRoot::open(&worktree, &proof).unwrap().unwrap();
        root.identity.0 = expected_device;

        let error = collect_orphan_residue(
            &root,
            &root.root,
            "",
            &proof,
            &tracked,
            &mut budget,
            &mut entries,
        )
        .unwrap_err();
        assert!(error.contains("crosses a volume or mount"), "{error}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn pinned_orphan_root_rechecks_its_generation_before_each_removal_pass() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan root generation recheck");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        let root = PinnedOrphanRoot::open(&worktree, &proof).unwrap().unwrap();
        let replacement = [0x5a_u8; 32];

        #[cfg(target_os = "linux")]
        let name = c"user.aethyme.root-generation";
        #[cfg(target_os = "macos")]
        let name = c"com.aethyme.root-generation";

        #[cfg(target_os = "linux")]
        // SAFETY: the descriptor is the pinned root directory and the xattr
        // name/value buffers remain live for the duration of the call.
        let result = unsafe {
            libc::fsetxattr(
                root.root.as_raw_fd(),
                name.as_ptr(),
                replacement.as_ptr().cast(),
                replacement.len(),
                libc::XATTR_REPLACE,
            )
        };
        #[cfg(target_os = "macos")]
        // SAFETY: the descriptor is the pinned root directory and the xattr
        // name/value buffers remain live for the duration of the call.
        let result = unsafe {
            libc::fsetxattr(
                root.root.as_raw_fd(),
                name.as_ptr(),
                replacement.as_ptr().cast(),
                replacement.len(),
                0,
                libc::XATTR_REPLACE,
            )
        };
        assert_eq!(result, 0);

        let error = root.ensure_binding().unwrap_err();
        assert!(error.contains("generation changed"), "{error}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn orphan_removal_does_not_follow_a_directory_replaced_by_a_symlink() {
        use std::os::unix::fs::symlink;

        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        std::fs::create_dir_all(repository.join("nested")).unwrap();
        std::fs::write(repository.join("nested/tracked.txt"), b"tracked data").unwrap();
        git(&repository, &["add", "nested/tracked.txt"]);
        git(&repository, &["commit", "-qm", "nested tracked fixture"]);

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan ancestor swap protection");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        let deadline = std::time::Instant::now() + ORPHAN_RESIDUE_SCAN_BUDGET;
        let root = PinnedOrphanRoot::open(&worktree, &proof).unwrap().unwrap();
        let tracked = crate::git::GitRepo::discover(&repository)
            .unwrap()
            .tracked_tree_files_at(&proof.head, deadline)
            .unwrap()
            .into_iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut entries = std::collections::BTreeMap::new();
        let mut budget = OrphanResidueBudget::new(deadline);
        collect_orphan_residue(
            &root,
            &root.root,
            "",
            &proof,
            &tracked,
            &mut budget,
            &mut entries,
        )
        .unwrap();

        let outside = owner.path().join("moved-nested");
        std::fs::rename(worktree.join("nested"), &outside).unwrap();
        symlink(&outside, worktree.join("nested")).unwrap();

        let error = remove_orphan_residue_pass(&root, &entries, &proof, &mut budget).unwrap_err();
        assert!(error.contains("changed after verification"), "{error}");
        assert_eq!(
            std::fs::read(outside.join("tracked.txt")).unwrap(),
            b"tracked data"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn orphan_removal_preserves_a_new_path_added_after_inventory() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan late path protection");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        let deadline = std::time::Instant::now() + ORPHAN_RESIDUE_SCAN_BUDGET;
        let root = PinnedOrphanRoot::open(&worktree, &proof).unwrap().unwrap();
        let tracked = crate::git::GitRepo::discover(&repository)
            .unwrap()
            .tracked_tree_files_at(&proof.head, deadline)
            .unwrap()
            .into_iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut entries = std::collections::BTreeMap::new();
        let mut budget = OrphanResidueBudget::new(deadline);
        collect_orphan_residue(
            &root,
            &root.root,
            "",
            &proof,
            &tracked,
            &mut budget,
            &mut entries,
        )
        .unwrap();

        let late_path = worktree.join("added-after-inventory.txt");
        std::fs::write(&late_path, b"preserve late path").unwrap();
        assert_eq!(
            remove_orphan_residue_pass(&root, &entries, &proof, &mut budget).unwrap(),
            OrphanRemovePass::Retry
        );
        assert_eq!(std::fs::read(&late_path).unwrap(), b"preserve late path");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn orphan_residue_inventory_enforces_a_seeded_enumeration_limit() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan recovery inventory cap");
        let nested = worktree.join("local-dataset/outer");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("one"), b"1").unwrap();
        std::fs::write(nested.join("two"), b"2").unwrap();
        std::fs::write(nested.join("three"), b"3").unwrap();
        let mut proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        proof
            .disposable_ignored_root_prefixes
            .push("local-dataset/".into());
        let root = PinnedOrphanRoot::open(&worktree, &proof).unwrap().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let mut budget = OrphanResidueBudget::with_limits(deadline, 2, 1024, 1024);
        let mut entries = std::collections::BTreeMap::new();
        let tracked = std::collections::BTreeMap::new();
        let nested_directory = open_directory_at(
            root.root.as_raw_fd(),
            &CString::new("local-dataset").unwrap(),
        )
        .unwrap();

        let error = collect_orphan_residue(
            &root,
            &nested_directory,
            "local-dataset",
            &proof,
            &tracked,
            &mut budget,
            &mut entries,
        )
        .unwrap_err();
        assert!(error.contains("total enumeration safety limit"), "{error}");
        assert!(nested.join("one").is_file());

        let mut name_budget = OrphanResidueBudget::with_limits(deadline, 10, 1, 1024);
        let mut name_entries = std::collections::BTreeMap::new();
        let error = collect_orphan_residue(
            &root,
            &nested_directory,
            "local-dataset",
            &proof,
            &tracked,
            &mut name_budget,
            &mut name_entries,
        )
        .unwrap_err();
        assert!(error.contains("total name-byte safety limit"), "{error}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn orphan_residue_inventory_enforces_a_seeded_retained_path_limit() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "orphan recovery path byte cap");
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        let root = PinnedOrphanRoot::open(&worktree, &proof).unwrap().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let mut budget = OrphanResidueBudget::with_limits(
            deadline,
            MAX_ORPHAN_RESIDUE_ENUMERATED_ENTRIES,
            MAX_ORPHAN_RESIDUE_ENUMERATED_NAME_BYTES,
            1,
        );
        let mut entries = std::collections::BTreeMap::new();
        let tracked = std::collections::BTreeMap::new();

        let error = collect_orphan_residue(
            &root,
            &root.root,
            "",
            &proof,
            &tracked,
            &mut budget,
            &mut entries,
        )
        .unwrap_err();
        assert!(error.contains("retained path safety limit"), "{error}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn tracked_tree_directory_lookup_matches_complete_path_components() {
        fn file(path: &str) -> crate::git::GitTreeFile {
            crate::git::GitTreeFile {
                path: path.to_owned(),
                mode: "100644".into(),
                object_id: "0".repeat(40),
            }
        }

        let files = [file("nested/tracked.txt"), file("nestedish/other.txt")]
            .into_iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect::<std::collections::BTreeMap<_, _>>();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        assert!(tracked_tree_contains_directory(&files, "nested", deadline).unwrap());
        assert!(!tracked_tree_contains_directory(&files, "nestedi", deadline).unwrap());
        assert!(!tracked_tree_contains_directory(&files, "nestedish/other.txt", deadline).unwrap());
    }

    #[test]
    fn interrupted_finish_recovery_still_refuses_an_unrepresented_session_head() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let session = broker
            .start_worktree("unrepresented recovery protection", None)
            .unwrap();
        let worktree = Path::new(&session.worktree_path).to_path_buf();
        std::fs::write(worktree.join("unpublished.txt"), "not submitted\n").unwrap();
        git(&worktree, &["add", "unpublished.txt"]);
        git(&worktree, &["commit", "-qm", "unrepresented session head"]);

        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        let targets = broker.cleanup_delivery_targets().unwrap();
        let (provenance, _) = broker
            .cleanup_provenance(&session, &proof.head, &targets)
            .unwrap();
        assert_ne!(
            provenance.representation,
            crate::CleanupRepresentation::Represented,
            "this fixture intentionally leaves its session commit unsubmitted"
        );
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        let closed = broker.store().session(session.id).unwrap();
        assert!(
            broker.interrupted_finish_cleanup_proof(&closed).is_none(),
            "a durable finish intent must not substitute for delivery representation"
        );

        assert!(broker.cleanup(session.id, false).is_err());
        assert!(worktree.join("unpublished.txt").is_file());
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
    }

    #[test]
    fn registered_finish_recovery_preserves_unknown_ignored_directory() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "opaque ignored recovery");

        let residue = worktree.join("local-dataset/saved-session.json");
        std::fs::create_dir_all(residue.parent().unwrap()).unwrap();
        std::fs::write(&residue, b"opaque ignored directory payload").unwrap();
        let proof = persist_finish_cleanup_intent(&mut broker, &session, &worktree);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        let closed = broker.store().session(session.id).unwrap();
        assert_eq!(
            broker.interrupted_finish_cleanup_proof(&closed),
            None,
            "unknown ignored directories cannot authorize recovery removal"
        );

        assert!(broker.cleanup(session.id, false).is_err());
        assert!(residue.is_file());
        assert!(broker.repo.resolve_ref(&proof.branch_ref).is_some());
    }

    #[cfg(not(unix))]
    #[test]
    fn explicit_cleanup_keeps_legacy_behavior_when_artifact_protocol_is_unavailable() {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) =
            start_represented_cleanup_session(&mut broker, "unsupported protocol cleanup");
        broker.close(session.id).unwrap();

        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(&repository, &worktree)
                .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable
            )
        ));

        broker.cleanup(session.id, false).unwrap();
        assert!(!worktree.exists());
    }

    #[test]
    fn registered_cleanup_preserves_checkout_after_git_removal_timeout() {
        let owner = tempfile::tempdir().unwrap();
        let repository = initialized_repository(owner.path());

        let worktree = owner.path().join("registered-worktree");
        let worktree_text = worktree.to_string_lossy().into_owned();
        git(
            &repository,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "fixture-adopted",
                &worktree_text,
                "HEAD",
            ],
        );
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let adopted = broker
            .adopt(&worktree, Some("closed checkout cleanup"))
            .unwrap();
        broker.close(adopted.id).unwrap();
        let evidence = worktree.join("keep-for-retry.txt");
        std::fs::write(&evidence, b"preserve this checkout").unwrap();

        let result = with_git_deadline(Duration::ZERO, || broker.cleanup(adopted.id, true));
        assert!(result.is_err(), "expired Git budget must refuse removal");
        assert_eq!(std::fs::read(&evidence).unwrap(), b"preserve this checkout");
        assert_eq!(
            broker.store().session(adopted.id).unwrap().cleanup_state,
            SessionCleanupState::Closed,
            "failed removal must leave the session available for retry"
        );
        assert!(
            crate::git::GitRepo::discover(&repository)
                .unwrap()
                .resolve_ref("refs/heads/fixture-adopted")
                .is_some(),
            "failed removal must retain its branch"
        );
    }

    #[test]
    fn adopted_cleanup_preserves_non_directory_replacement_and_branch() {
        let owner = tempfile::tempdir().unwrap();
        let repository = initialized_repository(owner.path());
        let parent = owner.path().join("adopted-parent");
        std::fs::create_dir(&parent).unwrap();
        let worktree = parent.join("checkout");
        let worktree_text = worktree.to_string_lossy().into_owned();
        git(
            &repository,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "fixture-adopted-replacement",
                &worktree_text,
                "HEAD",
            ],
        );
        let evidence = worktree.join("keep-for-retry.txt");
        std::fs::write(&evidence, b"preserve adopted checkout").unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let adopted = broker
            .adopt(&worktree, Some("replacement cleanup"))
            .unwrap();
        broker.close(adopted.id).unwrap();

        let preserved = parent.join("preserved-checkout");
        std::fs::rename(&worktree, &preserved).unwrap();
        std::fs::write(&worktree, b"replacement data").unwrap();

        let result = broker.cleanup(adopted.id, true);

        assert!(
            result.is_err(),
            "a non-directory replacement must be retained"
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("not a real directory")
        );
        assert_eq!(
            broker.store().session(adopted.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert_eq!(std::fs::read(&worktree).unwrap(), b"replacement data");
        assert_eq!(
            std::fs::read(preserved.join("keep-for-retry.txt")).unwrap(),
            b"preserve adopted checkout"
        );
        assert!(
            crate::git::GitRepo::discover(&repository)
                .unwrap()
                .resolve_ref("refs/heads/fixture-adopted-replacement")
                .is_some()
        );
    }

    #[cfg(unix)]
    #[test]
    fn adopted_cleanup_preserves_session_and_branch_when_path_metadata_fails() {
        let owner = tempfile::tempdir().unwrap();
        let repository = initialized_repository(owner.path());
        let parent = owner.path().join("adopted-parent");
        std::fs::create_dir(&parent).unwrap();
        let worktree = parent.join("checkout");
        let worktree_text = worktree.to_string_lossy().into_owned();
        git(
            &repository,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "fixture-adopted",
                &worktree_text,
                "HEAD",
            ],
        );
        let evidence = worktree.join("keep-for-retry.txt");
        std::fs::write(&evidence, b"preserve adopted checkout").unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let adopted = broker
            .adopt(&worktree, Some("metadata-error cleanup"))
            .unwrap();
        broker.close(adopted.id).unwrap();

        let preserved_parent = owner.path().join("preserved-parent");
        std::fs::rename(&parent, &preserved_parent).unwrap();
        std::fs::write(&parent, b"not a directory").unwrap();

        let result = broker.cleanup(adopted.id, true);

        assert!(
            result.is_err(),
            "metadata uncertainty must retain the session"
        );
        assert_eq!(
            broker.store().session(adopted.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert_eq!(
            std::fs::read(preserved_parent.join("checkout/keep-for-retry.txt")).unwrap(),
            b"preserve adopted checkout"
        );
        assert!(
            crate::git::GitRepo::discover(&repository)
                .unwrap()
                .resolve_ref("refs/heads/fixture-adopted")
                .is_some()
        );
    }

    #[cfg(unix)]
    #[test]
    fn spawned_cleanup_preserves_dangling_replacement_and_branch() {
        use std::os::unix::fs::symlink;

        let owner = tempfile::tempdir().unwrap();
        let repository = initialized_repository(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let session = broker
            .start_worktree("dangling cleanup replacement", None)
            .unwrap();
        let worktree = Path::new(&session.worktree_path).to_path_buf();
        broker.close(session.id).unwrap();
        let evidence = worktree.join("keep-for-retry.txt");
        std::fs::write(&evidence, b"preserve spawned checkout").unwrap();

        let preserved = owner.path().join("preserved-spawned-checkout");
        std::fs::rename(&worktree, &preserved).unwrap();
        let missing_target = owner.path().join("missing-target");
        symlink(&missing_target, &worktree).unwrap();

        let result = broker.cleanup(session.id, true);

        assert!(
            result.is_err(),
            "a dangling symlink is not an absent worktree"
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("not a real directory")
        );
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        assert!(
            std::fs::symlink_metadata(&worktree)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read(preserved.join("keep-for-retry.txt")).unwrap(),
            b"preserve spawned checkout"
        );
        assert!(
            crate::git::GitRepo::discover(&repository)
                .unwrap()
                .resolve_ref(&format!("refs/heads/{}", session.branch))
                .is_some()
        );
    }

    #[test]
    fn spawned_cleanup_refuses_orphan_paths_without_a_valid_same_repository_pointer() {
        for invalid_pointer in ["missing", "malformed", "wrong-repository", "metadata-error"] {
            let owner = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let repository = initialized_repository(owner.path());
            let foreign_repository = if invalid_pointer == "wrong-repository" {
                Some(initialized_repository(&owner.path().join("foreign")))
            } else {
                None
            };
            let storage = crate::test_storage::TestStorage::new();
            let mut broker = storage.open(&repository).unwrap();
            let session = broker
                .start_worktree("invalid orphan pointer", None)
                .unwrap();
            let worktree = Path::new(&session.worktree_path).to_path_buf();
            broker.close(session.id).unwrap();
            let evidence = worktree.join("keep-for-retry.txt");
            std::fs::write(&evidence, b"preserve this checkout").unwrap();
            remove_worktree_admin_directory(&worktree);

            match invalid_pointer {
                "missing" => std::fs::remove_file(worktree.join(".git")).unwrap(),
                "malformed" => {
                    std::fs::write(worktree.join(".git"), b"not a gitdir pointer\n").unwrap()
                }
                "wrong-repository" => {
                    let foreign = foreign_repository.as_ref().unwrap();
                    let gitdir = foreign.join(".git/worktrees/foreign-checkout");
                    std::fs::write(
                        worktree.join(".git"),
                        format!("gitdir: {}\n", gitdir.display()),
                    )
                    .unwrap();
                }
                "metadata-error" => {
                    let non_directory = repository.join(".git/not-a-directory");
                    std::fs::write(&non_directory, b"file where a directory is required").unwrap();
                    let gitdir = non_directory.join("worktrees/missing-admin");
                    std::fs::write(
                        worktree.join(".git"),
                        format!("gitdir: {}\n", gitdir.display()),
                    )
                    .unwrap();
                }
                _ => unreachable!(),
            }

            let result = broker.cleanup(session.id, true);

            assert!(
                result.is_err(),
                "{invalid_pointer} orphan evidence must not authorize removal"
            );
            assert_eq!(
                std::fs::read(&evidence).unwrap(),
                b"preserve this checkout",
                "{invalid_pointer} pointer must leave the checkout contents intact"
            );
            assert_eq!(
                broker.store().session(session.id).unwrap().cleanup_state,
                SessionCleanupState::Closed,
                "{invalid_pointer} pointer must leave the session retryable"
            );
            assert!(
                crate::git::GitRepo::discover(&repository)
                    .unwrap()
                    .resolve_ref(&format!("refs/heads/{}", session.branch))
                    .is_some(),
                "{invalid_pointer} pointer must retain the branch"
            );
        }
    }

    /// Persist a finish-cleanup intent whose proof `age` rewrote, the way a
    /// proof saved before a remount reads today.
    fn persist_aged_finish_cleanup_intent(
        broker: &mut crate::Broker,
        session: &crate::Session,
        worktree: &Path,
        age: impl FnOnce(&mut crate::events::FinishCleanupRecoveryProof),
    ) -> crate::events::FinishCleanupRecoveryProof {
        let branch_ref = format!("refs/heads/{}", session.branch);
        let checkout = crate::git::GitRepo::discover(worktree).unwrap();
        let mut proof = checkout
            .finish_cleanup_recovery_proof(&branch_ref)
            .expect("the represented linked checkout must yield a durable recovery proof");
        let policy = crate::AutoCleanupPolicy::load(broker.main_root()).unwrap();
        proof.disposable_ignored_root_prefixes =
            crate::auto_cleanup::disposable_ignored_directory_prefixes(worktree, &policy).unwrap();
        age(&mut proof);
        let payload = crate::events::session_finish_cleanup_started_payload_with_proof(
            true,
            true,
            Some(&proof),
        );
        broker
            .store()
            .begin_finish_cleanup(session.id, &payload)
            .unwrap();
        proof
    }

    /// A remount gives every one of the four objects a new device number.
    fn renumber_every_proof_object(proof: &mut crate::events::FinishCleanupRecoveryProof) {
        proof.worktree_device += 1000;
        proof.git_pointer_device += 1000;
        proof.git_admin_device += 1000;
        proof.git_common_device += 1000;
    }

    fn legacy_renumbered(proof: &mut crate::events::FinishCleanupRecoveryProof) {
        proof.volume_uuids = None;
        renumber_every_proof_object(proof);
    }

    fn renumbered_recovery_fixture(
        label: &str,
        age: impl FnOnce(&mut crate::events::FinishCleanupRecoveryProof),
    ) -> (
        tempfile::TempDir,
        crate::test_storage::TestStorage,
        crate::Broker,
        crate::Session,
        std::path::PathBuf,
        crate::events::FinishCleanupRecoveryProof,
    ) {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, worktree) = start_represented_cleanup_session(&mut broker, label);
        let proof = persist_aged_finish_cleanup_intent(&mut broker, &session, &worktree, age);
        std::fs::remove_file(worktree.join("README.md")).unwrap();
        (owner, storage, broker, session, worktree, proof)
    }

    #[cfg(unix)]
    #[test]
    fn finish_recovery_reproves_a_legacy_proof_after_every_device_renumbered() {
        let (_owner, _storage, mut broker, session, worktree, saved) =
            renumbered_recovery_fixture("renumbered legacy recovery", legacy_renumbered);
        let closed = broker.store().session(session.id).unwrap();
        let proof = broker
            .interrupted_finish_cleanup_proof(&closed)
            .expect("a proof saved without UUIDs is re-proven through Git after a renumber");
        assert_eq!(
            proof.ownership_reproof,
            Some(crate::auto_cleanup::OWNERSHIP_REPROOF_DEVICE_RENUMBER)
        );
        assert_eq!(
            proof.worktree_device, saved.worktree_device,
            "the stored proof is the authority; it is never rewritten"
        );
        broker.cleanup(session.id, false).unwrap();
        assert!(!worktree.exists());
        assert!(broker.repo.resolve_ref(&saved.branch_ref).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn finish_recovery_refuses_a_renumbered_proof_without_its_registration() {
        let (_owner, _storage, mut broker, session, _worktree, saved) =
            renumbered_recovery_fixture("renumbered recovery registration", legacy_renumbered);
        let gitdir = Path::new(&saved.git_admin_path).join("gitdir");
        let original = std::fs::read(&gitdir).unwrap();
        let closed = broker.store().session(session.id).unwrap();
        assert!(broker.interrupted_finish_cleanup_proof(&closed).is_some());
        std::fs::write(&gitdir, "/nonexistent/checkout/.git\n").unwrap();
        assert!(
            broker.interrupted_finish_cleanup_proof(&closed).is_none(),
            "a checkout this repository no longer registers is not re-proven"
        );
        std::fs::write(&gitdir, &original).unwrap();
        assert!(broker.interrupted_finish_cleanup_proof(&closed).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn finish_recovery_refuses_a_renumbered_proof_whose_inode_changed() {
        let (_owner, _storage, mut broker, session, worktree, _saved) =
            renumbered_recovery_fixture("renumbered recovery inode", |proof| {
                legacy_renumbered(proof);
                proof.worktree_inode ^= 1 << 40;
            });
        let closed = broker.store().session(session.id).unwrap();
        assert!(broker.interrupted_finish_cleanup_proof(&closed).is_none());
        assert!(broker.cleanup(session.id, false).is_err());
        assert!(worktree.exists());
    }

    #[cfg(unix)]
    #[test]
    fn finish_recovery_refuses_a_renumbered_proof_after_the_branch_moved() {
        let (_owner, _storage, mut broker, session, worktree, _saved) =
            renumbered_recovery_fixture("renumbered recovery branch", legacy_renumbered);
        let closed = broker.store().session(session.id).unwrap();
        assert!(broker.interrupted_finish_cleanup_proof(&closed).is_some());
        git(
            &worktree,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "moved after finish began",
            ],
        );
        assert!(broker.interrupted_finish_cleanup_proof(&closed).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finish_recovery_accepts_matching_volume_uuids_after_a_remount() {
        let (_owner, _storage, mut broker, session, worktree, saved) =
            renumbered_recovery_fixture("remounted uuid recovery", renumber_every_proof_object);
        assert!(
            saved.volume_uuids.is_some(),
            "macOS proofs record volume UUIDs"
        );
        let closed = broker.store().session(session.id).unwrap();
        let proof = broker
            .interrupted_finish_cleanup_proof(&closed)
            .expect("matching volume UUIDs re-prove a remounted checkout");
        assert_eq!(
            proof.ownership_reproof,
            Some(crate::auto_cleanup::OWNERSHIP_REPROOF_VOLUME_UUID)
        );
        broker.cleanup(session.id, false).unwrap();
        assert!(!worktree.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finish_recovery_refuses_another_volume_uuid() {
        let (_owner, _storage, mut broker, session, _worktree, _saved) =
            renumbered_recovery_fixture("other volume recovery", |proof| {
                renumber_every_proof_object(proof);
                proof.volume_uuids.as_mut().unwrap().worktree = [9; 16];
            });
        let closed = broker.store().session(session.id).unwrap();
        assert!(broker.interrupted_finish_cleanup_proof(&closed).is_none());
    }

    /// Where the platform reports no volume UUID, a proof that recorded one
    /// cannot be re-proven after a device change (only the re-proof refuses
    /// here: every other field matches), while identical device numbers keep
    /// the exact acceptance recovery always made.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn finish_recovery_refuses_a_recorded_uuid_where_the_platform_has_none() {
        let uuids = || crate::events::SpawnedWorktreeVolumeUuids {
            worktree: [9; 16],
            git_pointer: [9; 16],
            git_admin: [8; 16],
            git_common: [8; 16],
        };
        let (_owner, _storage, mut broker, session, _worktree, _saved) =
            renumbered_recovery_fixture("unknown platform recovery", |proof| {
                assert!(proof.volume_uuids.is_none());
                proof.volume_uuids = Some(uuids());
                renumber_every_proof_object(proof);
            });
        let closed = broker.store().session(session.id).unwrap();
        assert!(broker.interrupted_finish_cleanup_proof(&closed).is_none());
        let (_owner, _storage, mut broker, session, _worktree, _saved) =
            renumbered_recovery_fixture("unknown platform same device", |proof| {
                proof.volume_uuids = Some(uuids());
            });
        let closed = broker.store().session(session.id).unwrap();
        let proof = broker
            .interrupted_finish_cleanup_proof(&closed)
            .expect("identical devices keep the exact acceptance");
        assert_eq!(proof.ownership_reproof, None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn orphan_recovery_refuses_a_renumbered_proof_without_volume_uuids() {
        let (_owner, _storage, mut broker, session, worktree, _saved) =
            renumbered_recovery_fixture("renumbered legacy orphan", legacy_renumbered);
        remove_worktree_admin_directory(&worktree);
        let closed = broker.store().session(session.id).unwrap();
        assert!(
            broker
                .interrupted_finish_orphan_cleanup_proof(&closed)
                .is_none(),
            "without a registration a legacy proof cannot be re-proven"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn orphan_recovery_reproves_matching_volume_uuids_after_a_remount() {
        let (_owner, _storage, mut broker, session, worktree, saved) =
            renumbered_recovery_fixture("remounted uuid orphan", renumber_every_proof_object);
        remove_worktree_admin_directory(&worktree);
        let closed = broker.store().session(session.id).unwrap();
        let proof = broker
            .interrupted_finish_orphan_cleanup_proof(&closed)
            .expect("matching volume UUIDs re-prove the orphan");
        assert_eq!(
            proof.ownership_reproof,
            Some(crate::auto_cleanup::OWNERSHIP_REPROOF_VOLUME_UUID)
        );
        broker.cleanup(session.id, false).unwrap();
        assert!(!worktree.exists());
        assert!(broker.repo.resolve_ref(&saved.branch_ref).is_none());
    }

    /// `finish` records an interrupted-cleanup recovery proof only when the
    /// spawn witness still proves the checkout: after a renumber of every
    /// object through the shared re-proof, and never for another inode.
    #[cfg(unix)]
    fn finish_recovery_proof_after_aging_the_spawn_witness(
        label: &str,
        close_first: bool,
        age: impl FnOnce(&mut crate::events::SpawnedWorktreeInstanceWitness),
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        finish_after_aging_the_spawn_witness(label, close_first, age).0
    }

    /// [`finish_recovery_proof_after_aging_the_spawn_witness`], also
    /// returning the finish report.
    #[cfg(unix)]
    fn finish_after_aging_the_spawn_witness(
        label: &str,
        close_first: bool,
        age: impl FnOnce(&mut crate::events::SpawnedWorktreeInstanceWitness),
    ) -> (
        Option<crate::events::FinishCleanupRecoveryProof>,
        crate::FinishReport,
    ) {
        let owner = tempfile::tempdir().unwrap();
        let repository = repository_with_ignored_cleanup_fixture(owner.path());
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let (session, _worktree) = start_represented_cleanup_session(&mut broker, label);
        if close_first {
            broker
                .close_abandoning_unpushed(session.id, "renumbered finish fixture")
                .unwrap();
        }
        let mut saved = broker
            .store()
            .spawned_worktree_instance_witness(session.id)
            .unwrap()
            .expect("spawn captures a witness");
        saved.schema_version = 2;
        saved.volume_uuids = None;
        saved.worktree_device += 1000;
        saved.git_pointer_device += 1000;
        saved.git_admin_device += 1000;
        saved.git_common_device += 1000;
        age(&mut saved);
        rusqlite::Connection::open(broker.store().db_path())
            .unwrap()
            .execute(
                "UPDATE spawned_worktree_instances SET witness_json = ?2 WHERE session_id = ?1",
                rusqlite::params![session.id, serde_json::to_string(&saved).unwrap()],
            )
            .unwrap();
        let report = broker.finish(session.id).unwrap();
        let event = broker
            .store()
            .latest_session_finish_cleanup_started_event(session.id)
            .unwrap()
            .expect("finish began physical cleanup");
        let payload: serde_json::Value =
            serde_json::from_str(event.payload_json.as_deref().unwrap()).unwrap();
        (
            serde_json::from_value(payload["recovery_proof"].clone()).ok(),
            report,
        )
    }

    /// A clean `finish` after a remount needs no interrupted-cleanup resume,
    /// so only the re-proof `finish` made to record its recovery proof can
    /// tell the report that the spawn witness did not match exactly.
    #[cfg(unix)]
    #[test]
    fn a_clean_finish_after_a_renumber_reports_its_ownership_reproof() {
        let (proof, report) =
            finish_after_aging_the_spawn_witness("reported renumbered finish", false, |_| {});
        assert!(proof.is_some(), "the re-proof lets finish record its proof");
        assert_eq!(
            report.cleanup.ownership_reproof.as_deref(),
            Some(crate::auto_cleanup::OWNERSHIP_REPROOF_DEVICE_RENUMBER),
            "{report:?}"
        );
        assert_eq!(
            serde_json::to_value(&report).unwrap()["cleanup"]["ownership_reproof"],
            crate::auto_cleanup::OWNERSHIP_REPROOF_DEVICE_RENUMBER
        );
        let (_, exact) =
            finish_after_aging_the_spawn_witness("reported exact finish", false, |saved| {
                saved.worktree_device -= 1000;
                saved.git_pointer_device -= 1000;
                saved.git_admin_device -= 1000;
                saved.git_common_device -= 1000;
            });
        assert_eq!(exact.cleanup.ownership_reproof, None, "{exact:?}");
    }

    #[cfg(unix)]
    #[test]
    fn finish_records_a_recovery_proof_for_a_renumbered_spawn_witness() {
        assert!(
            finish_recovery_proof_after_aging_the_spawn_witness("renumbered finish", true, |_| {})
                .is_some(),
            "the shared re-proof lets finish record its recovery proof"
        );
    }

    /// The usual `finish` of an open session: the proof is recorded by the
    /// same transition that closes the session, so the re-proof judges the
    /// session as that transition leaves it.
    #[cfg(unix)]
    #[test]
    fn finishing_an_open_session_records_a_recovery_proof_after_a_renumber() {
        assert!(
            finish_recovery_proof_after_aging_the_spawn_witness(
                "open renumbered finish",
                false,
                |_| {}
            )
            .is_some(),
            "finishing an open session must record its recovery proof through the re-proof"
        );
    }

    /// Only the shared re-proof can refuse this on every platform: the paths,
    /// inodes, head and branch all match, and the uniform renumber of the
    /// same fixture is accepted, but the four objects no longer share devices
    /// the way the proof recorded.
    #[cfg(unix)]
    #[test]
    fn finish_recovery_refuses_a_renumber_that_regrouped_the_devices() {
        let (_owner, _storage, mut broker, session, _worktree, _saved) =
            renumbered_recovery_fixture("regrouped recovery", |proof| {
                proof.volume_uuids = None;
                let shared = proof.worktree_device == proof.git_common_device;
                proof.worktree_device += 1000;
                proof.git_pointer_device += 1000;
                if shared {
                    proof.git_admin_device += 2000;
                    proof.git_common_device += 2000;
                } else {
                    proof.git_admin_device = proof.worktree_device;
                    proof.git_common_device = proof.worktree_device;
                }
            });
        let closed = broker.store().session(session.id).unwrap();
        assert!(broker.interrupted_finish_cleanup_proof(&closed).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn orphan_rebind_requires_the_recorded_inodes_and_volume_uuids() {
        use std::os::unix::fs::MetadataExt;

        let (_owner, _storage, _broker, _session, worktree, saved) =
            renumbered_recovery_fixture("orphan rebind", renumber_every_proof_object);
        let mut rebound = saved.clone();
        super::rebind_orphan_proof_devices(&mut rebound, &worktree).unwrap();
        assert_eq!(
            rebound.worktree_device,
            std::fs::symlink_metadata(&worktree).unwrap().dev()
        );
        assert_eq!(
            rebound.git_pointer_device,
            std::fs::symlink_metadata(worktree.join(".git"))
                .unwrap()
                .dev()
        );
        type Mutation = fn(&mut crate::events::FinishCleanupRecoveryProof);
        let mutations: &[(&str, Mutation)] = &[
            ("root inode", |proof| proof.worktree_inode ^= 1 << 40),
            ("pointer inode", |proof| proof.git_pointer_inode ^= 1 << 40),
            ("root volume", |proof| {
                proof.volume_uuids.as_mut().unwrap().worktree = [9; 16]
            }),
            ("pointer volume", |proof| {
                proof.volume_uuids.as_mut().unwrap().git_pointer = [9; 16]
            }),
        ];
        // The rebind rechecks a decision the orphan proof already counted:
        // its refusals add no re-proof counter.
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            for (name, mutate) in mutations {
                let mut changed = saved.clone();
                mutate(&mut changed);
                assert!(
                    super::rebind_orphan_proof_devices(&mut changed, &worktree).is_err(),
                    "{name}"
                );
            }
        }
        let (_, counts) = recorder.totals();
        assert!(
            !counts.keys().any(|name| name.contains("ownership_reproof")),
            "{counts:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn finish_records_no_recovery_proof_for_a_renumbered_witness_of_another_inode() {
        assert!(
            finish_recovery_proof_after_aging_the_spawn_witness("replaced finish", true, |saved| {
                saved.worktree_inode ^= 1 << 40;
            })
            .is_none()
        );
    }
}

#[cfg(test)]
mod tracked_submodule_cleanup_tests {
    use super::CleanupDisposition;
    use crate::git::GitRepo;
    use crate::test_storage::TestStorage;
    use std::path::Path;
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) {
        let mut command = Command::new("git");
        let git_keys = std::env::vars_os()
            .map(|(key, _)| key)
            .chain(command.get_envs().map(|(key, _)| key.to_os_string()))
            .filter(|key| key.to_string_lossy().starts_with("GIT_"))
            .collect::<Vec<_>>();
        for key in git_keys {
            command.env_remove(key);
        }
        let status = command
            .args(args)
            .current_dir(root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "submodule cleanup test")
            .env("GIT_AUTHOR_EMAIL", "submodule-cleanup@example.invalid")
            .env("GIT_COMMITTER_NAME", "submodule cleanup test")
            .env("GIT_COMMITTER_EMAIL", "submodule-cleanup@example.invalid")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn cleanup_retains_dirty_submodule_files_under_ignore_all_configuration() {
        for child_state in ["modified", "untracked"] {
            let owner = tempfile::tempdir().unwrap();
            let repository = owner.path().join("repository");
            let source = owner.path().join("submodule-source");
            std::fs::create_dir(&repository).unwrap();
            std::fs::create_dir(&source).unwrap();
            git(&source, &["init", "-q", "-b", "main"]);
            git(&source, &["config", "user.name", "submodule cleanup test"]);
            git(
                &source,
                &["config", "user.email", "submodule-cleanup@example.invalid"],
            );
            std::fs::write(source.join("tracked.txt"), "initial child content\n").unwrap();
            git(&source, &["add", "tracked.txt"]);
            git(&source, &["commit", "-qm", "initial child commit"]);

            git(&repository, &["init", "-q", "-b", "main"]);
            git(
                &repository,
                &["config", "user.name", "submodule cleanup test"],
            );
            git(
                &repository,
                &["config", "user.email", "submodule-cleanup@example.invalid"],
            );
            std::fs::write(repository.join("README.md"), "base\n").unwrap();
            git(&repository, &["add", "README.md"]);
            git(&repository, &["commit", "-qm", "superproject base"]);
            let source_path = source.to_str().unwrap();
            git(
                &repository,
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "add",
                    "--quiet",
                    source_path,
                    "sub",
                ],
            );
            git(
                &repository,
                &["config", "-f", ".gitmodules", "submodule.sub.ignore", "all"],
            );
            git(&repository, &["add", "-A"]);
            git(&repository, &["commit", "-qm", "add child submodule"]);
            git(&repository, &["config", "diff.ignoreSubmodules", "all"]);
            git(&repository, &["config", "submodule.sub.ignore", "all"]);

            let storage = TestStorage::new();
            let mut broker = storage.open(&repository).unwrap();
            let session = broker
                .start_worktree("dirty child submodule", None)
                .unwrap();
            let worktree = Path::new(&session.worktree_path);
            assert_eq!(
                GitRepo::discover(worktree).unwrap().head_commit().unwrap(),
                GitRepo::discover(&repository)
                    .unwrap()
                    .head_commit()
                    .unwrap(),
                "the superproject commit is already the parent checkout HEAD"
            );
            git(
                worktree,
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "update",
                    "--init",
                    "--quiet",
                    "--",
                    "sub",
                ],
            );
            let child = worktree.join("sub");
            let dirty_path = match child_state {
                "modified" => {
                    let path = child.join("tracked.txt");
                    std::fs::write(&path, "changed child content\n").unwrap();
                    path
                }
                "untracked" => {
                    let path = child.join("new.txt");
                    std::fs::write(&path, "new child content\n").unwrap();
                    path
                }
                _ => unreachable!(),
            };
            broker.close(session.id).unwrap();

            let closed_session = broker.store().session(session.id).unwrap();
            let item = broker
                .cleanup_item(&closed_session)
                .unwrap()
                .expect("the closed broker worktree remains in cleanup planning");
            assert_eq!(item.disposition, CleanupDisposition::Dirty, "{child_state}");
            assert!(
                item.reason
                    .contains("worktree has uncommitted or untracked changes"),
                "{child_state}: {}",
                item.reason
            );
            let error = broker.cleanup(session.id, false).unwrap_err().to_string();
            assert!(
                error.contains("uncommitted or untracked changes"),
                "{error}"
            );
            assert!(
                worktree.is_dir(),
                "{child_state} submodule worktree was removed"
            );
            assert!(dirty_path.is_file(), "{child_state} child data was removed");
        }
    }
}

#[cfg(test)]
mod cleanup_target_snapshot_tests {
    use super::CleanupDisposition;
    use crate::BrokerOpError;
    use crate::test_storage::TestStorage;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    const ROOT_ENV: &str = "AETHYME_CLEANUP_TARGET_TRACE_ROOT";
    const CHILD_TEST: &str = "broker::cleanup::cleanup_target_snapshot_tests::cleanup_plan_reuses_one_delivery_target_snapshot";
    const TRANSIENT_ROOT_ENV: &str = "AETHYME_CLEANUP_TARGET_FAILURE_ROOT";
    const FAIL_HEAD_ROOT_ENV: &str = "AETHYME_CLEANUP_TARGET_FAIL_HEAD_ROOT";
    const FAIL_HEAD_MARKER_ENV: &str = "AETHYME_CLEANUP_TARGET_FAIL_HEAD_MARKER";
    const REAL_GIT_ENV: &str = "AETHYME_CLEANUP_TARGET_REAL_GIT";
    const TRANSIENT_CHILD_TEST: &str = "broker::cleanup::cleanup_target_snapshot_tests::cleanup_plan_fails_closed_after_transient_primary_head_failure";

    fn clear_git_environment(command: &mut Command) {
        let keys = std::env::vars_os()
            .map(|(key, _)| key)
            .chain(command.get_envs().map(|(key, _)| key.to_os_string()))
            .filter(|key| key.to_string_lossy().starts_with("GIT_"))
            .collect::<Vec<_>>();
        for key in keys {
            command.env_remove(key);
        }
    }

    fn git(root: &Path, args: &[&str]) -> Output {
        let mut command = Command::new("git");
        clear_git_environment(&mut command);
        let output = command.args(args).current_dir(root).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn git_text(root: &Path, args: &[&str]) -> String {
        String::from_utf8(git(root, args).stdout)
            .unwrap()
            .trim()
            .to_owned()
    }

    fn initialized_repository(parent: &Path) -> PathBuf {
        let repository = parent.join("repository");
        std::fs::create_dir_all(&repository).unwrap();
        git(&repository, &["init", "-q", "-b", "main"]);
        git(&repository, &["config", "user.name", "Cleanup target test"]);
        git(
            &repository,
            &["config", "user.email", "cleanup-target@example.invalid"],
        );
        std::fs::write(repository.join("README.md"), "base\n").unwrap();
        git(&repository, &["add", "README.md"]);
        git(&repository, &["commit", "-qm", "initial"]);
        repository
    }

    struct UpstreamLookupTrace {
        starts: Vec<String>,
    }

    impl UpstreamLookupTrace {
        fn count(&self) -> usize {
            self.starts.len()
        }

        fn diagnostic(&self) -> String {
            self.starts.join("\n")
        }
    }

    fn upstream_lookup_trace(trace: &Path) -> UpstreamLookupTrace {
        let contents = std::fs::read_to_string(trace)
            .unwrap_or_else(|error| panic!("read Git Trace2 file {}: {error}", trace.display()));
        let mut starts = Vec::new();
        for (index, line) in contents.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let event = serde_json::from_str::<serde_json::Value>(line).unwrap_or_else(|error| {
                panic!(
                    "invalid Git Trace2 JSON at {}:{}: {error}; record={line:?}",
                    trace.display(),
                    index + 1
                )
            });
            if event["event"] != "start" {
                continue;
            }
            let argv = event["argv"].as_array().unwrap_or_else(|| {
                panic!(
                    "Git Trace2 start event at {}:{} has no argv array: {line}",
                    trace.display(),
                    index + 1
                )
            });
            if argv.iter().any(|argument| argument == "@{upstream}") {
                // Trace2 may omit cwd when the event uses Git's default repo;
                // retain every valid upstream start record, including raw argv.
                starts.push(line.to_owned());
            }
        }
        UpstreamLookupTrace { starts }
    }

    #[test]
    fn cleanup_live_ownership_snapshot_honors_its_effective_deadline() {
        let parent = tempfile::tempdir().unwrap();
        let repository = initialized_repository(parent.path());
        let storage = TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let session = broker.start_worktree("live ownership", None).unwrap();
        let expired = broker.cleanup_live_checkout_snapshot(Some(std::time::Instant::now()));
        assert!(matches!(
            expired,
            Err(BrokerOpError::RepresentationUnavailable { .. })
        ));
        let observed = broker.cleanup_live_checkout_snapshot(None).unwrap();
        assert!(observed.iter().any(|(id, _)| *id == session.id));
        assert!(Path::new(&session.worktree_path).is_dir());
    }

    #[test]
    fn routine_inventory_reuses_only_missing_roots_and_preserves_every_entry() {
        let temp = tempfile::tempdir().unwrap();
        let repository = initialized_repository(temp.path());
        let storage = TestStorage::new();
        let mut broker = storage.open(&repository).unwrap();
        let session = broker.start_worktree("retained", None).unwrap();
        let parent = Path::new(&session.worktree_path).parent().unwrap();
        let records = crate::measurement::SizeRecords::default();
        let tips = broker.repo.local_branch_tips().unwrap();
        assert!(tips.contains_key(&format!("refs/heads/{}", session.branch)));
        let mut roots = std::collections::BTreeSet::new();
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let mut row = session.clone();
        let reason = "eligibility not inspected by routine status";
        row.worktree_path = parent.join("gone").to_string_lossy().into_owned();
        assert!(
            broker
                .routine_inventory_item(&row, &records, &Default::default(), &mut roots)
                .is_none()
        );
        assert!(roots.is_empty());

        for name in ["gone", "also-gone"] {
            row.worktree_path = parent.join(name).to_string_lossy().into_owned();
            let observed = broker
                .routine_inventory_item(&row, &records, &tips, &mut roots)
                .unwrap();
            let independent = broker
                .cleanup_item_not_inspected(&row, &records, Some(&tips), reason.into())
                .unwrap();
            assert_eq!(
                serde_json::to_value(&observed).unwrap(),
                serde_json::to_value(independent).unwrap()
            );
            assert!(!observed.worktree_present && !observed.eligible() && !observed.delete_branch);
        }
        assert_eq!(recorder.totals().1["cleanup_retention_missing_root"], 1);

        // A cache hit for a missing sibling must not admit an existing,
        // unrelated checkout or a branch from another root.
        let foreign = parent.join("foreign");
        std::fs::create_dir(&foreign).unwrap();
        git(&foreign, &["init", "-q"]);
        row.worktree_path = foreign.to_string_lossy().into_owned();
        assert!(
            broker
                .routine_inventory_item(&row, &records, &tips, &mut roots)
                .is_none()
        );
        row.worktree_path = temp.path().join("elsewhere").to_string_lossy().into_owned();
        assert!(
            broker
                .routine_inventory_item(&row, &records, &tips, &mut roots)
                .is_none()
        );
        let existing = broker
            .routine_inventory_item(&session, &records, &tips, &mut roots)
            .unwrap();
        assert!(existing.worktree_present && !existing.eligible());
    }

    #[test]
    fn cleanup_plan_reuses_one_delivery_target_snapshot() {
        // `cleanup_plan_scanned_within` captures targets once, then passes
        // that snapshot through `cleanup_item_scanned_with_tips`. Trace2
        // catches a regression that resolves `@{upstream}` per worktree.
        if let Some(parent) = std::env::var_os(ROOT_ENV) {
            let parent = PathBuf::from(parent);
            let repository = initialized_repository(&parent);
            let storage = TestStorage::new();
            let mut broker = storage.open(&repository).unwrap();
            let represented_one = broker.start_worktree("represented one", None).unwrap();
            let represented_one_worktree = PathBuf::from(&represented_one.worktree_path);
            std::fs::write(
                represented_one_worktree.join("represented-one.txt"),
                "delivered\n",
            )
            .unwrap();
            git(&represented_one_worktree, &["add", "represented-one.txt"]);
            git(
                &represented_one_worktree,
                &["commit", "-qm", "first delivered commit"],
            );
            git(
                &repository,
                &["merge", "--ff-only", represented_one.branch.as_str()],
            );
            let one_worktree_main_head = git_text(&repository, &["rev-parse", "HEAD"]);
            broker.close(represented_one.id).unwrap();

            let trace = std::env::var_os("GIT_TRACE2_EVENT")
                .map(PathBuf::from)
                .expect("parent supplies a private Git trace path");
            std::fs::write(&trace, "").unwrap();
            let one_worktree_plan = broker.cleanup_plan_recorded().unwrap();
            assert!(
                one_worktree_plan
                    .target_snapshot
                    .contains(&format!("HEAD={one_worktree_main_head}"))
            );
            assert_eq!(one_worktree_plan.worktrees.len(), 1);
            assert_eq!(
                one_worktree_plan.worktrees[0].disposition,
                CleanupDisposition::Eligible,
                "the worktree represented on the captured primary target remains eligible"
            );
            let one_worktree_trace = upstream_lookup_trace(&trace);
            assert!(
                one_worktree_trace.count() > 0,
                "the trace observes the target-capture lookup; Trace2 starts:\n{}",
                one_worktree_trace.diagnostic()
            );

            let represented_two = broker.start_worktree("represented two", None).unwrap();
            let pending = broker.start_worktree("pending", None).unwrap();
            let represented_two_worktree = PathBuf::from(&represented_two.worktree_path);
            let pending_worktree = PathBuf::from(&pending.worktree_path);
            std::fs::write(
                represented_two_worktree.join("represented-two.txt"),
                "delivered\n",
            )
            .unwrap();
            git(&represented_two_worktree, &["add", "represented-two.txt"]);
            git(
                &represented_two_worktree,
                &["commit", "-qm", "second delivered commit"],
            );
            git(
                &repository,
                &["merge", "--ff-only", represented_two.branch.as_str()],
            );
            let main_head = git_text(&repository, &["rev-parse", "HEAD"]);
            std::fs::write(pending_worktree.join("pending.txt"), "not delivered\n").unwrap();
            git(&pending_worktree, &["add", "pending.txt"]);
            git(&pending_worktree, &["commit", "-qm", "session-only commit"]);
            let pending_head = git_text(&pending_worktree, &["rev-parse", "HEAD"]);
            for session in [&represented_two, &pending] {
                broker.close(session.id).unwrap();
            }

            std::fs::write(&trace, "").unwrap();
            let plan = broker.cleanup_plan_recorded().unwrap();

            assert!(
                plan.target_snapshot.contains(&format!("HEAD={main_head}")),
                "the digest records the primary checkout target"
            );
            assert!(
                !plan
                    .target_snapshot
                    .contains(&format!("HEAD={pending_head}")),
                "a session checkout head must not become the plan target"
            );
            assert_eq!(plan.worktrees.len(), 3);
            assert_eq!(
                plan.worktrees
                    .iter()
                    .filter(|item| item.disposition == CleanupDisposition::Eligible)
                    .count(),
                2,
                "the two worktrees represented by a plan target remain eligible"
            );
            assert_eq!(
                plan.worktrees
                    .iter()
                    .find(|item| item.session_id == pending.id)
                    .map(|item| item.disposition),
                Some(CleanupDisposition::PendingCommits),
                "the unique session commit stays pending against the primary targets"
            );
            let three_worktree_trace = upstream_lookup_trace(&trace);
            assert_eq!(
                three_worktree_trace.count(),
                one_worktree_trace.count(),
                "a cleanup plan's upstream lookup count must not grow when worktrees grow from one to three; one-worktree Trace2 starts:\n{}\nthree-worktree Trace2 starts:\n{}",
                one_worktree_trace.diagnostic(),
                three_worktree_trace.diagnostic()
            );
            return;
        }

        let parent = tempfile::tempdir().unwrap();
        let parent_path = parent.path().canonicalize().unwrap();
        let trace = parent_path.join("git-trace.json");
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", CHILD_TEST, "--nocapture"]);
        clear_git_environment(&mut child);
        let output = child
            .env(ROOT_ENV, &parent_path)
            .env("GIT_TRACE2_EVENT", &trace)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "child test failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_plan_fails_closed_after_transient_primary_head_failure() {
        if let Some(parent) = std::env::var_os(TRANSIENT_ROOT_ENV) {
            let parent = PathBuf::from(parent);
            let repository = initialized_repository(&parent);
            let expected_primary = std::env::var_os(FAIL_HEAD_ROOT_ENV)
                .map(PathBuf::from)
                .expect("parent supplies the canonical primary checkout path");
            assert_eq!(repository.canonicalize().unwrap(), expected_primary);

            let storage = TestStorage::new();
            let mut broker = storage.open(&repository).unwrap();
            let session = broker.start_worktree("delivered", None).unwrap();
            let worktree = PathBuf::from(&session.worktree_path);
            std::fs::write(worktree.join("delivered.txt"), "represented on main\n").unwrap();
            git(&worktree, &["add", "delivered.txt"]);
            git(&worktree, &["commit", "-qm", "commit for main"]);
            let session_head = git_text(&worktree, &["rev-parse", "HEAD"]);
            git(
                &repository,
                &["merge", "--ff-only", session.branch.as_str()],
            );
            let main_head = git_text(&repository, &["rev-parse", "HEAD"]);
            assert_eq!(main_head, session_head);
            broker.close(session.id).unwrap();

            let marker = PathBuf::from(
                std::env::var_os(FAIL_HEAD_MARKER_ENV)
                    .expect("parent supplies one-shot failure marker"),
            );
            std::fs::write(&marker, "fail primary HEAD once").unwrap();
            let plan = broker.cleanup_plan_recorded().unwrap();
            assert!(
                !marker.exists(),
                "the Git shim must consume the one-shot primary HEAD failure"
            );
            assert!(
                !plan.target_snapshot.contains(&format!("HEAD={main_head}")),
                "a later successful lookup must not silently change the plan's target digest"
            );
            let item = plan
                .worktrees
                .iter()
                .find(|item| item.session_id == session.id)
                .expect("the closed session remains visible in the plan");
            assert_eq!(
                item.disposition,
                CleanupDisposition::InspectionFailed,
                "an unbound target must not make a session eligible"
            );
            assert!(item.reason.contains("could not resolve primary HEAD"));

            let (disposition, _, _) = broker
                .cleanup_eligibility(session.id, &worktree)
                .expect("the fresh direct inspection can now resolve primary HEAD");
            assert_eq!(
                disposition,
                CleanupDisposition::Eligible,
                "the same session is eligible once a fresh target set is resolved"
            );
            return;
        }

        let real_git = match crate::git::git_output_trust() {
            crate::git::GitOutputTrust::Undecorated { resolved, .. } => resolved
                .canonicalize()
                .expect("trusted Git executable should have a canonical path"),
            other => panic!("transient-failure fixture requires trusted Git: {other:?}"),
        };
        let parent = tempfile::tempdir().unwrap();
        let parent_path = parent.path().canonicalize().unwrap();
        let shim_dir = parent_path.join("bin");
        std::fs::create_dir(&shim_dir).unwrap();
        let marker = parent_path.join("fail-first-primary-head");
        let primary = parent_path.join("repository");
        let wrapper = shim_dir.join("git");
        std::fs::write(
            &wrapper,
            r#"#!/bin/sh
if [ "$1" = "rev-parse" ] &&
   [ "$2" = "HEAD" ] &&
   [ "$(pwd -P)" = "$AETHYME_CLEANUP_TARGET_FAIL_HEAD_ROOT" ] &&
   [ -f "$AETHYME_CLEANUP_TARGET_FAIL_HEAD_MARKER" ]; then
  rm -f "$AETHYME_CLEANUP_TARGET_FAIL_HEAD_MARKER"
  echo "one-shot injected primary HEAD failure" >&2
  exit 128
fi
exec "$AETHYME_CLEANUP_TARGET_REAL_GIT" "$@"
"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let original_path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(shim_dir).chain(std::env::split_paths(&original_path)),
        )
        .unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", TRANSIENT_CHILD_TEST, "--nocapture"]);
        clear_git_environment(&mut child);
        let output = child
            .env(TRANSIENT_ROOT_ENV, &parent_path)
            .env(FAIL_HEAD_ROOT_ENV, &primary)
            .env(FAIL_HEAD_MARKER_ENV, &marker)
            .env(REAL_GIT_ENV, &real_git)
            // The failure is injected into the `git` program; in-process
            // reads would answer before reaching it.
            .env(crate::git_read::IN_PROCESS_ENV, "0")
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "child test failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
