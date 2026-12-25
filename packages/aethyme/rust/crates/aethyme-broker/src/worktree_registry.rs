//! Durable, bounded discovery of exact worktree roots, independent of placement.
//!
//! This database shares the host-operation coordination domain. Explicit private
//! host-operation database overrides also get a private registry. Records are
//! hints, never deletion authority; legacy roots without saved volume UUIDs
//! remain blocked when their old mount-scoped identity no longer matches.

use crate::WorktreeRootSource;
use crate::broker::{WORKTREE_ROOT_MARKER, WORKTREE_ROOT_SCHEMA_VERSION, WorktreeRootMarker};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod admission;
mod admission_record;
mod capacity_removal;
mod claimed_removal;
mod directory_identity;
mod identity_advice;
mod identity_apply;
mod identity_compare;
mod identity_entry;
mod identity_observation;
mod identity_preparation;
mod inventory;
#[cfg(any(target_os = "macos", test))]
mod mac_volume_uuid;
mod markers;
mod presence;
mod recovery_artifacts;
mod recovery_creation;
mod recovery_entry;
mod recovery_guard;
mod recovery_observation;
mod recovery_sync;
mod recovery_target;
mod recovery_validation;
mod registry_locks;
mod registry_open;
mod registry_paths;
mod root_witness;
mod root_witness_build;
mod rows;
mod verification;

pub(crate) use admission::admit;
#[cfg(test)]
use admission::admit_with_limit;
#[cfg(test)]
use admission::admit_with_limit_and_wait;
use admission_record::retained_registration;
use admission_record::validate_retained_registration;
use capacity_removal::maintain_capacity;
pub(crate) use claimed_removal::claim_for_removal;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use directory_identity::directory_identity;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use directory_identity::directory_identity;
use directory_identity::invalid;
use directory_identity::real_directory;
use identity_advice::changed_identity_reason;
use identity_advice::identity_recovery_command;
use identity_apply::apply_root_identity_recovery_with_hooks;
use identity_compare::legacy_uuid_recovery_needed;
use identity_compare::same_optional_registered_object;
pub(crate) use identity_entry::apply_root_identity_recovery;
#[cfg(test)]
use identity_entry::apply_root_identity_recovery_with;
pub(crate) use identity_entry::plan_root_identity_recovery;
#[cfg(test)]
use identity_entry::plan_root_identity_recovery_with;
use identity_observation::observe_recovery_record;
use identity_observation::recovery_volume_uuid;
use identity_preparation::ensure_canonical_marker_payload;
use identity_preparation::prepare_root_identity_recovery;
use identity_preparation::require_absolute_recovery_paths;
pub(crate) use inventory::inventory;
#[cfg(test)]
use mac_volume_uuid::decode_volume_uuid_response;
#[cfg(target_os = "macos")]
use mac_volume_uuid::macos_volume_uuid;
#[cfg(target_os = "macos")]
pub(crate) use mac_volume_uuid::stable_volume_uuid_for_object;
use markers::decode_marker;
use markers::marker_matches;
pub(crate) use markers::read_marker;
use markers::read_marker_with_payload;
use presence::absent_on_original_filesystem;
pub(crate) use presence::origin_is_missing;
use presence::page;
use presence::root_still_present;
#[cfg(unix)]
use recovery_artifacts::effective_user_id;
#[cfg(unix)]
use recovery_artifacts::recovery_artifact_identity;
#[cfg(not(unix))]
use recovery_artifacts::recovery_artifact_identity;
use recovery_artifacts::same_recovery_artifact_object;
#[cfg(unix)]
use recovery_creation::create_recovery_registry_directory;
#[cfg(not(unix))]
use recovery_creation::create_recovery_registry_directory;
#[cfg(unix)]
use recovery_creation::initialize_fresh_recovery_registry;
#[cfg(not(unix))]
use recovery_creation::initialize_fresh_recovery_registry;
pub(crate) use recovery_entry::begin_fresh_root_registry_recovery;
pub(crate) use recovery_entry::plan_fresh_root_registry_recovery;
use recovery_observation::observe_fresh_root_registry_locked;
#[cfg(unix)]
use recovery_sync::sync_registry_database;
#[cfg(not(unix))]
use recovery_sync::sync_registry_database;
#[cfg(unix)]
use recovery_sync::sync_registry_namespace;
#[cfg(not(unix))]
use recovery_sync::sync_registry_namespace;
#[cfg(unix)]
use recovery_validation::validate_recovery_registry_directory;
#[cfg(not(unix))]
use recovery_validation::validate_recovery_registry_directory;
use recovery_validation::validate_recovery_registry_schema;
use recovery_validation::validate_recovery_regular_file;
use registry_locks::registration_lock;
use registry_locks::registry_lock;
use registry_locks::registry_outside_root;
use registry_open::open_existing_registry_for_write;
use registry_open::open_registry;
use registry_open::open_registry_with_mode;
use registry_paths::record_key;
use registry_paths::registry_directory;
pub(crate) use registry_paths::registry_path;
use registry_paths::regular_file;
pub(crate) use root_witness_build::artifact_use_primary_root_witness_guard;
use root_witness_build::build_artifact_use_primary_root_witness;
pub(crate) use root_witness_build::ownership_fingerprint;
use rows::decode;
use rows::marker_owner_matches;
pub(crate) use verification::registered_source;
pub(crate) use verification::verify_exact_registration;
pub(crate) use verification::verify_registration_saved_root_volume;

pub(crate) const MAX_RECORD_BYTES: usize = 8192;

pub(crate) const MAX_RECORDS: usize = 8192;

const PAGE_RECORDS: usize = 64;

const MAX_INVENTORY_BYTES: usize = 8 * 1024 * 1024;

const REGISTRATION_LOCK_WAIT: Duration = Duration::from_secs(5);

const REGISTRATION_LOCK_RETRY: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RootRecord {
    schema_version: u32,
    pub(crate) root: PathBuf,
    pub(crate) repository_key: String,
    pub(crate) repository_root: PathBuf,
    source: WorktreeRootSource,
    identity: Option<DirectoryIdentity>,
    origin_identity: Option<DirectoryIdentity>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DirectoryIdentity {
    device: u64,
    inode: u64,
    filesystem: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    volume_uuid: Option<[u8; 16]>,
}

// Apple's `struct attrlist` layout is documented in <sys/attr.h> and
// `man 2 getattrlist` (bitmap count/reserved, then five attribute groups).
#[cfg(target_os = "macos")]
#[repr(C)]
struct MacAttributeList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn getattrlist(
        path: *const libc::c_char,
        attr_list: *mut MacAttributeList,
        attr_buffer: *mut libc::c_void,
        attr_buffer_size: libc::size_t,
        options: libc::c_ulong,
    ) -> libc::c_int;
}

const MAX_RECOVERY_REGISTRY_BYTES: u64 = 8192 * 65_536;

const RECOVERY_LOCK_NAME: &str = "registry.lock";

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FreshRootRegistryState {
    MissingDatabase,
    ExistingNoTargetRow,
    ExactTargetRow,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct RecoveryArtifactIdentity {
    pub(crate) device: u64,
    pub(crate) inode: u64,
    pub(crate) owner: u32,
    pub(crate) mode: u32,
    pub(crate) links: u64,
    pub(crate) bytes: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct FreshRootRegistryObservation {
    pub(crate) host_operation_database: PathBuf,
    pub(crate) registry_directory: PathBuf,
    pub(crate) database_path: PathBuf,
    pub(crate) lock_path: PathBuf,
    pub(crate) directory_identity: Option<RecoveryArtifactIdentity>,
    pub(crate) database_identity: Option<RecoveryArtifactIdentity>,
    pub(crate) lock_identity: Option<RecoveryArtifactIdentity>,
    pub(crate) directory_entries: Vec<String>,
    pub(crate) state: FreshRootRegistryState,
    pub(crate) schema_version: Option<u32>,
    pub(crate) journal_mode: Option<String>,
    pub(crate) integrity_check: Option<String>,
    pub(crate) row_count: Option<usize>,
    pub(crate) target_payload: Option<String>,
    pub(crate) prune_cursor: Option<String>,
}

/// A recovery guard keeps an already-existing registry lock through the
/// root/marker/row sequence. When the reviewed state has no lock, the guard
/// deliberately stays lockless until the root exists, then creates exactly
/// the missing lock with create-new semantics.
pub(crate) struct FreshRootRegistryRecoveryGuard {
    host_operation_database: PathBuf,
    root: PathBuf,
    expected_marker: WorktreeRootMarker,
    expected_source: WorktreeRootSource,
    exclusion: Option<crate::file_lock::ExclusiveFileLock>,
    observation: FreshRootRegistryObservation,
}

/// How long a registry connection waits for another process's write. The
/// registry is host-wide and writes with `synchronous=FULL` under DELETE
/// journaling, so a reader is locked out across a whole fsync. A 25 ms wait
/// turned that into "cannot verify worktree-root registration: database is
/// locked", refusing broker commands and failing tests on main. This matches
/// `store.rs`; a caller with its own time budget passes less, as `inventory` does.
const REGISTRY_BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Exact, one-root proposal for upgrading a legacy filesystem identity.
/// Historical UUID identity is deliberately never claimed: the user reviews
/// the live inodes, owner marker, repository binding, both payload hashes, and
/// the exact marker-byte digest.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct RootIdentityRecoveryPlan {
    pub(crate) host_operation_database: PathBuf,
    pub(crate) root: PathBuf,
    pub(crate) repository_root: PathBuf,
    pub(crate) repository_key: String,
    pub(crate) old_payload_sha256: String,
    pub(crate) new_payload_sha256: String,
    pub(crate) owner_marker_sha256: String,
    pub(crate) root_inode: u64,
    pub(crate) root_volume_uuid_hex: String,
    pub(crate) origin_inode: u64,
    pub(crate) origin_volume_uuid_hex: String,
    pub(crate) historical_uuid_proven: bool,
    pub(crate) confirmation: String,
    pub(crate) applied: bool,
}

struct PreparedRootIdentityRecovery {
    plan: RootIdentityRecoveryPlan,
    key: String,
    previous_payload: String,
    replacement_payload: String,
    replacement_record: RootRecord,
    owner_marker_payload: Vec<u8>,
}

struct ObservedRecoveryRecord {
    record: RootRecord,
    owner_marker_payload: Vec<u8>,
}

struct RootIdentityRecoveryHooks<BeforeUpdate, AfterUpdate> {
    before_compare_and_swap: BeforeUpdate,
    after_update_before_reobservation: AfterUpdate,
}

/// Holds the host-domain exclusion from capacity admission until the exact
/// created root has been recorded. Git checkout/session allocation must wait
/// for `record` to succeed.
pub(crate) struct RegistrationAdmission {
    root: PathBuf,
    existing_payload: Option<String>,
    connection: Connection,
    _exclusion: crate::file_lock::ExclusiveFileLock,
}

// Legacy fixture helpers exercise the same pre-creation admission boundary.
#[cfg(test)]
pub(crate) fn register(
    host_database: &Path,
    root: &Path,
    marker: &WorktreeRootMarker,
    source: WorktreeRootSource,
) -> io::Result<()> {
    register_with_limit(host_database, root, marker, source, MAX_RECORDS)
}

#[cfg(test)]
fn register_with_limit(
    host_database: &Path,
    root: &Path,
    marker: &WorktreeRootMarker,
    source: WorktreeRootSource,
    limit: usize,
) -> io::Result<()> {
    admit_with_limit(host_database, root, limit)?.record(root, marker, source)
}

#[derive(Debug, Default)]
pub(crate) struct Inventory {
    pub(crate) roots: Vec<RootRecord>,
    pub(crate) issues: Vec<String>,
    pub(crate) complete: bool,
}

/// Opaque registry evidence retained while an artifact-use marker is
/// reconciled. The held registry lock prevents retained rows from changing
/// between plan revalidation and marker removal.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct ArtifactUsePrimaryRootWitness {
    primary_root: PathBuf,
    repository_key: String,
    current_identity: DirectoryIdentity,
    rows: Vec<ArtifactUseRootRowWitness>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct ArtifactUseRootRowWitness {
    root: PathBuf,
    payload_sha256: String,
    owner_marker_sha256: String,
    origin_identity: DirectoryIdentity,
}

pub(crate) struct ArtifactUsePrimaryRootWitnessGuard {
    host_database: PathBuf,
    _registry_lock: crate::file_lock::ExclusiveFileLock,
    witness: ArtifactUsePrimaryRootWitness,
}

#[cfg(test)]
fn revalidate(host_database: &Path, root: &Path, expected: &str) -> io::Result<()> {
    let connection = open_registry(host_database, false)?;
    let key = record_key(root);
    let payload: Option<String> = connection.query_row("SELECT CASE WHEN length(CAST(payload AS BLOB)) <= 8192 THEN payload ELSE NULL END FROM roots WHERE key=?1", [&key], |row| row.get(0)).optional().map_err(invalid)?.flatten();
    let record = decode(
        &key,
        &payload.ok_or_else(|| invalid("root no longer registered"))?,
    )?;
    if ownership_fingerprint(&record)? != expected {
        return Err(invalid("registered orphan evidence changed"));
    }
    Ok(())
}

pub(crate) struct RemovalClaim {
    _lock: crate::file_lock::ExclusiveFileLock,
    pub(crate) already_absent: bool,
    tree: Option<crate::gc::PinnedTreeRemoval>,
    record: RootRecord,
}

impl std::fmt::Debug for RemovalClaim {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemovalClaim")
            .field("already_absent", &self.already_absent)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub(crate) enum ClaimError {
    /// The old authorization has conclusively lost its ownership premise.
    Revoked(String),
    /// The root is retained; a fresh plan may not rediscover missing history.
    HistoryLost(String),
    /// Inspection or coordination could not finish. Keep durable work pending.
    Unavailable(io::Error),
}

impl From<io::Error> for ClaimError {
    fn from(error: io::Error) -> Self {
        Self::Unavailable(error)
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn artifact_use_witness_accepts_only_exact_validated_mount_history() {
        let current_identity = DirectoryIdentity {
            device: 16_777_233,
            inode: 20_093_191,
            filesystem: vec![1, 2, 3],
            volume_uuid: Some([7; 16]),
        };
        let saved_origin = DirectoryIdentity {
            device: 16_777_230,
            inode: 20_093_191,
            filesystem: vec![9, 8, 7],
            volume_uuid: Some([7; 16]),
        };
        let witness = ArtifactUsePrimaryRootWitness {
            primary_root: PathBuf::from("/fixture/primary"),
            repository_key: "fixture-repository".into(),
            current_identity: current_identity.clone(),
            rows: vec![ArtifactUseRootRowWitness {
                root: PathBuf::from("/fixture/worktree"),
                payload_sha256: "payload".into(),
                owner_marker_sha256: "owner".into(),
                origin_identity: saved_origin,
            }],
        };
        assert!(witness.matches_marker_identity(
            Path::new("/fixture/primary"),
            16_777_233,
            20_093_191,
        ));
        assert!(witness.matches_marker_identity(
            Path::new("/fixture/primary"),
            16_777_230,
            20_093_191,
        ));
        assert!(!witness.matches_marker_identity(
            Path::new("/fixture/primary"),
            16_777_234,
            20_093_191,
        ));
        assert!(!witness.matches_marker_identity(
            Path::new("/fixture/primary"),
            16_777_230,
            20_093_192,
        ));
        let mut changed_volume = witness;
        changed_volume.current_identity.volume_uuid = Some([8; 16]);
        assert!(!changed_volume.matches_marker_identity(
            Path::new("/fixture/primary"),
            16_777_230,
            20_093_191,
        ));
    }

    #[test]
    fn artifact_use_witness_requires_exact_linux_identity_without_uuid() {
        let current_identity = DirectoryIdentity {
            device: 31,
            inode: 47,
            filesystem: vec![1, 2, 3],
            volume_uuid: None,
        };
        let witness = ArtifactUsePrimaryRootWitness {
            primary_root: PathBuf::from("/fixture/primary"),
            repository_key: "fixture-repository".into(),
            current_identity: current_identity.clone(),
            rows: vec![ArtifactUseRootRowWitness {
                root: PathBuf::from("/fixture/worktree"),
                payload_sha256: "payload".into(),
                owner_marker_sha256: "owner".into(),
                origin_identity: current_identity,
            }],
        };
        assert!(witness.matches_marker_identity(Path::new("/fixture/primary"), 31, 47,));
        assert!(!witness.matches_marker_identity(Path::new("/fixture/primary"), 30, 47,));
        assert!(!witness.matches_marker_identity(Path::new("/fixture/primary"), 31, 48,));
    }

    #[test]
    fn artifact_use_registry_guard_revalidates_retained_owner_marker_bytes() {
        let fixture = Fixture::new();
        let (root, mut marker) = fixture.root("registered-root");
        marker.repository_root = fixture.origin.canonicalize().unwrap();
        fs::write(
            root.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
        fixture.register(&root, &marker);
        let guard = artifact_use_primary_root_witness_guard(
            &fixture.database,
            &marker.repository_root,
            &marker.repository_key,
        )
        .unwrap();
        let metadata = real_directory(&marker.repository_root).unwrap();
        let identity = directory_identity(&marker.repository_root, &metadata)
            .unwrap()
            .unwrap();
        assert!(guard.matches_marker_identity(
            &marker.repository_root,
            identity.device,
            identity.inode,
        ));

        marker.repository_key = "changed-owner".into();
        fs::write(
            root.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
        assert!(guard.revalidate().is_err());
    }

    thread_local! {
        static REGISTRATION_CONTENTION: std::cell::RefCell<Option<std::sync::mpsc::Sender<()>>> =
            const { std::cell::RefCell::new(None) };
    }

    pub(super) fn observe_registration_contention() {
        REGISTRATION_CONTENTION.with(|observer| {
            if let Some(sender) = observer.borrow_mut().take() {
                sender
                    .send(())
                    .expect("contention observer must remain alive");
            }
        });
    }

    #[test]
    fn a_brief_registry_write_does_not_fail_a_registration_check() {
        let fixture = Fixture::new();
        let planned = fixture._owned.path().join("held");
        let admission = admit_with_limit(&fixture.database, &planned, 1).unwrap();
        let (root, owner) = fixture.root("held");
        admission
            .record(&root, &owner, WorktreeRootSource::LibraryOverride)
            .unwrap();

        // Another process's FULL-synchronous write holds this lock across an
        // fsync, which on a CI disk outlasted the old 25 ms wait.
        let holder = open_existing_registry_for_write(&fixture.database).unwrap();
        holder.execute_batch("BEGIN EXCLUSIVE;").unwrap();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            holder.execute_batch("COMMIT;").unwrap();
        });
        let source = registered_source(&fixture.database, &root, &owner);
        writer.join().unwrap();
        assert!(
            matches!(source, Ok(WorktreeRootSource::LibraryOverride)),
            "{source:?}"
        );
    }

    #[test]
    fn a_budgeted_inventory_does_not_wait_past_its_deadline_for_the_lock() {
        let fixture = Fixture::new();
        let planned = fixture._owned.path().join("held");
        let admission = admit_with_limit(&fixture.database, &planned, 1).unwrap();
        let (root, owner) = fixture.root("held");
        admission
            .record(&root, &owner, WorktreeRootSource::LibraryOverride)
            .unwrap();

        let holder = open_existing_registry_for_write(&fixture.database).unwrap();
        holder.execute_batch("BEGIN EXCLUSIVE;").unwrap();
        let started = Instant::now();
        let result = inventory(&fixture.database, Some(started + Duration::from_millis(50)));
        let waited = started.elapsed();
        holder.execute_batch("COMMIT;").unwrap();
        assert!(!result.complete, "the held lock must leave it incomplete");
        assert!(waited < Duration::from_secs(2), "waited {waited:?}");
    }

    struct Fixture {
        _owned: tempfile::TempDir,
        database: PathBuf,
        origin: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let owned = tempfile::tempdir().unwrap();
            let database = owned.path().join("private-state/host-operations.db");
            let origin = owned.path().join("origin");
            fs::create_dir(&origin).unwrap();
            Self {
                _owned: owned,
                database,
                origin,
            }
        }

        fn root(&self, name: &str) -> (PathBuf, WorktreeRootMarker) {
            let root = self._owned.path().join(name);
            fs::create_dir_all(&root).unwrap();
            let marker = WorktreeRootMarker {
                schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
                repository_key: name.replace('/', "-"),
                repository_root: self.origin.clone(),
            };
            fs::write(
                root.join(WORKTREE_ROOT_MARKER),
                serde_json::to_vec(&marker).unwrap(),
            )
            .unwrap();
            (root.canonicalize().unwrap(), marker)
        }

        fn register(&self, root: &Path, marker: &WorktreeRootMarker) {
            register(
                &self.database,
                root,
                marker,
                WorktreeRootSource::LibraryOverride,
            )
            .unwrap();
        }
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct LegacyDirectoryIdentity {
        device: u64,
        inode: u64,
        filesystem: Vec<u8>,
    }

    fn current_recovery_identity(
        _path: &Path,
        metadata: &Metadata,
    ) -> io::Result<Option<DirectoryIdentity>> {
        use std::os::unix::fs::MetadataExt;
        Ok(Some(DirectoryIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
            filesystem: vec![0x5a; 8],
            volume_uuid: Some([0x5a; 16]),
        }))
    }

    fn retain_legacy_registration(fixture: &Fixture, root: &Path) -> String {
        let mut record = inventory(&fixture.database, None)
            .roots
            .into_iter()
            .find(|record| record.root == root)
            .expect("fixture root should have a registration");
        record.identity.as_mut().unwrap().volume_uuid = None;
        record.origin_identity.as_mut().unwrap().volume_uuid = None;
        let payload = serde_json::to_string(&record).unwrap();
        let changed = open_registry(&fixture.database, true)
            .unwrap()
            .execute(
                "UPDATE roots SET payload=?1 WHERE key=?2",
                params![payload, record_key(root)],
            )
            .unwrap();
        assert_eq!(changed, 1);
        payload
    }

    fn plan_recovery(
        fixture: &Fixture,
        root: &Path,
        owner: &WorktreeRootMarker,
    ) -> RootIdentityRecoveryPlan {
        plan_root_identity_recovery_with(
            &fixture.database,
            root,
            &owner.repository_root,
            &owner.repository_key,
            &current_recovery_identity,
        )
        .unwrap()
    }

    #[test]
    fn exact_historical_roots_survive_placement_changes_and_owner_disappearance() {
        let fixture = Fixture::new();
        let (first, a) = fixture.root("old-placement/exact-root");
        let (second, b) = fixture.root("new-placement/different-root");
        fixture.register(&first, &a);
        fixture.register(&second, &b);
        fs::remove_dir(&fixture.origin).unwrap();
        let found = inventory(&fixture.database, None);
        assert!(found.complete, "{:?}", found.issues);
        assert_eq!(found.roots.len(), 2);
        let record = found
            .roots
            .iter()
            .find(|record| record.root == first)
            .unwrap();
        let fingerprint = ownership_fingerprint(record).unwrap();
        revalidate(&fixture.database, &first, &fingerprint).unwrap();
        assert!(
            registry_path(&fixture.database)
                .unwrap()
                .starts_with(fixture._owned.path())
        );
        // A restored origin revokes the saved deletion proof.
        fs::create_dir(&fixture.origin).unwrap();
        assert!(revalidate(&fixture.database, &first, &fingerprint).is_err());
        assert!(first.is_dir());
        assert!(second.is_dir());
    }

    #[test]
    fn replacing_a_claimed_root_cannot_redirect_removal_to_the_new_directory() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fs::write(root.join("original.txt"), "keep original").unwrap();
        fixture.register(&root, &owner);
        fs::remove_dir(&fixture.origin).unwrap();
        let record = inventory(&fixture.database, None).roots.remove(0);
        let fingerprint = ownership_fingerprint(&record).unwrap();
        let mut claim = claim_for_removal(&fixture.database, &root, &fingerprint).unwrap();

        let retained = root.with_extension("retained");
        fs::rename(&root, &retained).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("replacement.txt"), "keep replacement").unwrap();
        fs::write(
            root.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&owner).unwrap(),
        )
        .unwrap();

        assert!(claim.remove(None).is_err());
        assert_eq!(
            fs::read_to_string(retained.join("original.txt")).unwrap(),
            "keep original"
        );
        assert_eq!(
            fs::read_to_string(root.join("replacement.txt")).unwrap(),
            "keep replacement"
        );
        assert!(retained.join(WORKTREE_ROOT_MARKER).is_file());
        assert!(root.join(WORKTREE_ROOT_MARKER).is_file());
        assert!(
            claim.remove(None).is_err(),
            "a consumed claim cannot be replayed"
        );
    }

    #[test]
    fn full_history_refuses_admission_before_creating_the_planned_root() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("existing");
        register_with_limit(
            &fixture.database,
            &root,
            &owner,
            WorktreeRootSource::LibraryOverride,
            1,
        )
        .unwrap();
        let planned = fixture._owned.path().join("must-not-create");
        let error = admit_with_limit(&fixture.database, &planned, 1)
            .err()
            .expect("full history must refuse");
        assert!(error.to_string().contains("registry is full"));
        assert!(!planned.exists());
        let existing = admit_with_limit(&fixture.database, &root, 1).unwrap();
        existing
            .record(&root, &owner, WorktreeRootSource::LibraryOverride)
            .unwrap();
        assert_eq!(inventory(&fixture.database, None).roots.len(), 1);
    }

    #[test]
    fn admission_holds_exclusion_until_the_exact_created_root_is_recorded() {
        let fixture = Fixture::new();
        let planned = fixture._owned.path().join("admitted");
        let admission = admit_with_limit(&fixture.database, &planned, 1).unwrap();
        assert!(
            !planned.exists(),
            "admission must not create its checkout root"
        );
        let contender = fixture._owned.path().join("contender");
        let error = admit_with_limit_and_wait(&fixture.database, &contender, 1, Duration::ZERO)
            .err()
            .expect("exclusion must stay held");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        let (root, owner) = fixture.root("admitted");
        admission
            .record(&root, &owner, WorktreeRootSource::LibraryOverride)
            .unwrap();
        let error = admit_with_limit(&fixture.database, &contender, 1)
            .err()
            .expect("the recorded root consumes capacity");
        assert!(error.to_string().contains("registry is full"));
        assert!(!contender.exists());
    }

    #[test]
    fn foreground_admission_waits_for_transient_history_contention() {
        use std::sync::mpsc;

        let fixture = Fixture::new();
        let planned = fixture._owned.path().join("waiting-admission");
        let held = registry_lock(&fixture.database, true).unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        std::thread::scope(|scope| {
            let database = &fixture.database;
            let planned = &planned;
            scope.spawn(move || {
                REGISTRATION_CONTENTION.with(|observer| {
                    assert!(observer.borrow_mut().replace(started_tx).is_none());
                });
                let result = admit(database, planned)
                    .map(drop)
                    .map_err(|error| error.to_string());
                result_tx.send(result).unwrap();
            });
            // This signal comes only after the public admission path actually
            // observed WouldBlock, so scheduler delay cannot mimic waiting.
            let blocked = started_rx.recv_timeout(Duration::from_secs(2));
            // Release before asserting so a failed assertion cannot keep a
            // foreground waiter blocked while the scoped thread is joined.
            drop(held);
            assert!(
                blocked.is_ok(),
                "foreground admission did not observe contention and wait: {blocked:?}"
            );
            result_rx
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .expect("foreground admission must retry transient contention");
        });
        assert!(
            !planned.exists(),
            "admission alone must not create the root"
        );
    }

    #[test]
    fn foreground_contention_timeout_preserves_lock_and_storage() {
        let fixture = Fixture::new();
        let planned = fixture._owned.path().join("still-blocked");
        let held = registry_lock(&fixture.database, true).unwrap();
        let started = Instant::now();
        let wait = Duration::from_millis(20);
        let error = admit_with_limit_and_wait(&fixture.database, &planned, MAX_RECORDS, wait)
            .err()
            .expect("held history lock must time out");
        let elapsed = started.elapsed();
        assert!(
            elapsed >= wait,
            "registration refused before its wait expired"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "registration wait was not bounded"
        );
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(error.to_string().contains("bounded registration wait"));
        assert!(registry_lock(&fixture.database, true).is_err());
        assert!(!planned.exists());
        drop(held);
        assert!(admit(&fixture.database, &planned).is_ok());
    }

    #[test]
    fn stable_volume_uuid_and_inode_survive_mount_identity_changes() {
        let uuid = [7; 16];
        let saved = DirectoryIdentity {
            device: 11,
            inode: 23,
            filesystem: vec![1, 2, 3],
            volume_uuid: Some(uuid),
        };
        let remounted = DirectoryIdentity {
            device: 12,
            inode: 23,
            filesystem: vec![4, 5, 6],
            volume_uuid: Some(uuid),
        };
        assert!(saved.same_registered_object(&remounted));
        assert!(saved.same_registered_filesystem(&remounted));

        let replacement_volume = DirectoryIdentity {
            volume_uuid: Some([8; 16]),
            ..remounted.clone()
        };
        assert!(!saved.same_registered_object(&replacement_volume));
        assert!(!saved.same_registered_filesystem(&replacement_volume));

        let replacement_inode = DirectoryIdentity {
            inode: 24,
            ..remounted
        };
        assert!(!saved.same_registered_object(&replacement_inode));
    }

    #[test]
    fn legacy_identity_upgrades_only_when_saved_mount_identity_matches_live() {
        let legacy = DirectoryIdentity {
            device: 11,
            inode: 23,
            filesystem: vec![1, 2, 3],
            volume_uuid: None,
        };
        let current_with_uuid = DirectoryIdentity {
            volume_uuid: Some([7; 16]),
            ..legacy.clone()
        };
        assert!(legacy.same_registered_object(&current_with_uuid));
        assert!(legacy.same_registered_filesystem(&current_with_uuid));
        assert!(!legacy_uuid_recovery_needed(
            Some(&legacy),
            Some(&current_with_uuid)
        ));
        assert!(!current_with_uuid.same_registered_object(&legacy));

        let remounted_with_uuid = DirectoryIdentity {
            device: 12,
            filesystem: vec![4, 5, 6],
            ..current_with_uuid.clone()
        };
        assert!(!legacy.same_registered_object(&remounted_with_uuid));
        assert!(!legacy.same_registered_filesystem(&remounted_with_uuid));
        assert!(legacy_uuid_recovery_needed(
            Some(&legacy),
            Some(&remounted_with_uuid)
        ));

        let unchanged_legacy = DirectoryIdentity {
            volume_uuid: None,
            ..current_with_uuid
        };
        assert!(legacy.same_registered_object(&unchanged_legacy));
    }

    #[test]
    fn volume_uuid_response_rejects_wrong_length_and_nil_uuid() {
        let uuid = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let mut valid = Vec::from(20_u32.to_ne_bytes());
        valid.extend_from_slice(&uuid);
        assert_eq!(decode_volume_uuid_response(&valid).unwrap(), uuid);

        let mut nil = Vec::from(20_u32.to_ne_bytes());
        nil.extend_from_slice(&[0; 16]);
        assert!(decode_volume_uuid_response(&nil).is_err());

        let mut wrong_length = valid.clone();
        wrong_length[..4].copy_from_slice(&19_u32.to_ne_bytes());
        assert!(decode_volume_uuid_response(&wrong_length).is_err());
        assert!(decode_volume_uuid_response(&valid[..19]).is_err());
    }

    #[test]
    fn pre_uuid_decoder_rejects_new_payload_and_admission_preserves_it() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let mut record = inventory(&fixture.database, None).roots.remove(0);
        record.identity.as_mut().unwrap().volume_uuid = Some([0x31; 16]);
        record.origin_identity.as_mut().unwrap().volume_uuid = Some([0x32; 16]);
        let stable_payload = serde_json::to_string(&record).unwrap();

        // This is the strict pre-UUID decoder: the actual current payload is
        // refused because the old schema rejects unknown identity fields.
        let legacy_decoder_error = serde_json::from_str::<LegacyDirectoryIdentity>(
            &serde_json::to_string(record.identity.as_ref().unwrap()).unwrap(),
        )
        .expect_err("pre-UUID decoder must reject a new identity payload");
        assert!(legacy_decoder_error.to_string().contains("unknown field"));

        let changed = open_registry(&fixture.database, true)
            .unwrap()
            .execute(
                "UPDATE roots SET payload=?1 WHERE key=?2",
                params![stable_payload, record_key(&root)],
            )
            .unwrap();
        assert_eq!(changed, 1);
        assert!(admit(&fixture.database, &root).is_err());
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(stable_payload),
            "an old-shaped admission cannot downgrade or replace a UUID row"
        );
    }

    #[test]
    fn reviewed_identity_recovery_applies_once_and_refuses_confirmation_replay() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);

        // Production lifecycle and storage attribution writers use pretty
        // JSON followed by exactly one newline.
        let mut production_marker = serde_json::to_vec_pretty(&owner).unwrap();
        production_marker.push(b'\n');
        fs::write(root.join(WORKTREE_ROOT_MARKER), &production_marker).unwrap();

        let plan = plan_recovery(&fixture, &root, &owner);
        assert!(!plan.historical_uuid_proven);
        assert!(!plan.applied);
        assert_eq!(plan.root_volume_uuid_hex, "5a".repeat(16));
        assert_eq!(plan.origin_volume_uuid_hex, "5a".repeat(16));
        assert_eq!(plan.old_payload_sha256.len(), 64);
        assert_eq!(plan.new_payload_sha256.len(), 64);
        assert_eq!(plan.owner_marker_sha256.len(), 64);
        assert_eq!(
            plan.owner_marker_sha256,
            format!("{:x}", Sha256::digest(&production_marker))
        );
        assert_eq!(
            plan.confirmation,
            format!(
                "{}:{}:{}",
                plan.old_payload_sha256, plan.new_payload_sha256, plan.owner_marker_sha256
            )
        );

        let applied = apply_root_identity_recovery_with(
            &fixture.database,
            &root,
            &owner.repository_root,
            &owner.repository_key,
            &plan.confirmation,
            &current_recovery_identity,
            || Ok(()),
        )
        .unwrap();
        assert!(applied.applied);
        assert_eq!(applied.confirmation, plan.confirmation);
        let upgraded_payload =
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap()
                .unwrap();
        assert_ne!(upgraded_payload, legacy_payload);
        let upgraded = decode(&record_key(&root), &upgraded_payload).unwrap();
        assert_eq!(upgraded.identity.unwrap().volume_uuid, Some([0x5a; 16]));
        assert_eq!(
            upgraded.origin_identity.unwrap().volume_uuid,
            Some([0x5a; 16])
        );

        assert!(
            apply_root_identity_recovery_with(
                &fixture.database,
                &root,
                &owner.repository_root,
                &owner.repository_key,
                &plan.confirmation,
                &current_recovery_identity,
                || Ok(()),
            )
            .is_err()
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(upgraded_payload),
            "replayed confirmation must leave the already-upgraded row intact"
        );
    }

    #[test]
    fn recovery_confirmation_refuses_owner_marker_reencoding_between_plan_and_apply() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);

        let plan = plan_recovery(&fixture, &root, &owner);
        let mut production_marker = serde_json::to_vec_pretty(&owner).unwrap();
        production_marker.push(b'\n');
        fs::write(root.join(WORKTREE_ROOT_MARKER), production_marker).unwrap();

        let error = apply_root_identity_recovery_with(
            &fixture.database,
            &root,
            &owner.repository_root,
            &owner.repository_key,
            &plan.confirmation,
            &current_recovery_identity,
            || Ok(()),
        )
        .expect_err("confirmation must pin exact owner marker bytes across plan/apply");

        assert!(
            error
                .to_string()
                .contains("old:new:owner-marker confirmation")
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(legacy_payload),
            "a marker re-encoding must leave retained history unchanged"
        );
    }

    #[test]
    fn recovery_rolls_back_when_owner_marker_bytes_change_after_cas() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);
        let plan = plan_recovery(&fixture, &root, &owner);

        let error = apply_root_identity_recovery_with_hooks(
            &fixture.database,
            &root,
            &owner.repository_root,
            &owner.repository_key,
            &plan.confirmation,
            &current_recovery_identity,
            RootIdentityRecoveryHooks {
                before_compare_and_swap: || Ok(()),
                after_update_before_reobservation: || {
                    let mut production_marker =
                        serde_json::to_vec_pretty(&owner).map_err(invalid)?;
                    production_marker.push(b'\n');
                    fs::write(root.join(WORKTREE_ROOT_MARKER), production_marker)?;
                    Ok(())
                },
            },
        )
        .expect_err("post-CAS reobservation must reject changed owner marker bytes");

        assert!(
            error
                .to_string()
                .contains("owner marker bytes changed during recovery"),
            "{error}"
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(legacy_payload),
            "a failed post-CAS marker check must roll back the upgraded row"
        );
    }

    #[test]
    fn reviewed_identity_recovery_requires_two_nonzero_live_uuids() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);
        for nil_path in [root.as_path(), owner.repository_root.as_path()] {
            let nil_identity = |path: &Path, metadata: &Metadata| {
                let mut identity = current_recovery_identity(path, metadata)?.unwrap();
                if path == nil_path {
                    identity.volume_uuid = Some([0; 16]);
                }
                Ok(Some(identity))
            };
            let error = plan_root_identity_recovery_with(
                &fixture.database,
                &root,
                &owner.repository_root,
                &owner.repository_key,
                &nil_identity,
            )
            .unwrap_err();
            assert!(error.to_string().contains("nil volume UUID"));
        }
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(legacy_payload)
        );
    }

    #[test]
    fn recovery_cannot_update_history_while_removal_holds_the_registry_lock() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);
        let plan = plan_recovery(&fixture, &root, &owner);
        let removal_claim = registry_lock(&fixture.database, false).unwrap();

        let error = apply_root_identity_recovery_with(
            &fixture.database,
            &root,
            &owner.repository_root,
            &owner.repository_key,
            &plan.confirmation,
            &current_recovery_identity,
            || Ok(()),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        drop(removal_claim);
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(legacy_payload)
        );
    }

    #[test]
    fn reviewed_recovery_rolls_back_when_root_changes_after_initial_observation() {
        use std::os::unix::fs::MetadataExt;

        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);
        let plan = plan_recovery(&fixture, &root, &owner);
        let retained = root.with_extension("retained");

        let error = apply_root_identity_recovery_with(
            &fixture.database,
            &root,
            &owner.repository_root,
            &owner.repository_key,
            &plan.confirmation,
            &current_recovery_identity,
            || {
                fs::rename(&root, &retained)?;
                fs::create_dir(&root)?;
                fs::write(
                    root.join(WORKTREE_ROOT_MARKER),
                    serde_json::to_vec(&owner).unwrap(),
                )?;
                Ok(())
            },
        )
        .expect_err("post-update reobservation must refuse a replaced root");

        assert!(
            error.to_string().contains("registered root inode changed"),
            "{error}"
        );
        assert_ne!(
            fs::metadata(&root).unwrap().ino(),
            plan.root_inode,
            "the injected replacement must have a different live inode"
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(legacy_payload),
            "a failed post-update reobservation must roll back the upgraded row"
        );
        assert!(retained.join(WORKTREE_ROOT_MARKER).is_file());
        assert!(root.join(WORKTREE_ROOT_MARKER).is_file());
    }

    #[test]
    fn reviewed_recovery_refuses_changed_root_inode_and_preserves_history() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);
        let plan = plan_recovery(&fixture, &root, &owner);

        let retained = root.with_extension("retained");
        fs::rename(&root, &retained).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&owner).unwrap(),
        )
        .unwrap();

        assert!(
            apply_root_identity_recovery_with(
                &fixture.database,
                &root,
                &owner.repository_root,
                &owner.repository_key,
                &plan.confirmation,
                &current_recovery_identity,
                || Ok(()),
            )
            .is_err()
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(legacy_payload)
        );
        assert!(retained.join(WORKTREE_ROOT_MARKER).is_file());
        assert!(root.join(WORKTREE_ROOT_MARKER).is_file());
    }

    #[test]
    fn reviewed_recovery_refuses_changed_origin_inode_and_preserves_history() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);
        let plan = plan_recovery(&fixture, &root, &owner);

        let retained = fixture.origin.with_extension("retained");
        fs::rename(&fixture.origin, &retained).unwrap();
        fs::create_dir(&fixture.origin).unwrap();

        assert!(
            apply_root_identity_recovery_with(
                &fixture.database,
                &root,
                &owner.repository_root,
                &owner.repository_key,
                &plan.confirmation,
                &current_recovery_identity,
                || Ok(()),
            )
            .is_err()
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(legacy_payload)
        );
        assert!(retained.is_dir());
        assert!(fixture.origin.is_dir());
    }

    #[test]
    fn reviewed_recovery_refuses_changed_owner_marker_payload_and_preserves_history() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);
        let plan = plan_recovery(&fixture, &root, &owner);
        let mut changed_marker_payload = serde_json::to_vec(&owner).unwrap();
        changed_marker_payload.push(b' ');
        fs::write(root.join(WORKTREE_ROOT_MARKER), changed_marker_payload).unwrap();

        assert!(
            apply_root_identity_recovery_with(
                &fixture.database,
                &root,
                &owner.repository_root,
                &owner.repository_key,
                &plan.confirmation,
                &current_recovery_identity,
                || Ok(()),
            )
            .is_err()
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(legacy_payload)
        );
    }

    #[test]
    fn concurrent_writer_cannot_be_overwritten_by_identity_recovery_cas() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let legacy_payload = retain_legacy_registration(&fixture, &root);
        let plan = plan_recovery(&fixture, &root, &owner);
        let competing_payload = format!("{legacy_payload} ");

        assert!(
            apply_root_identity_recovery_with(
                &fixture.database,
                &root,
                &owner.repository_root,
                &owner.repository_key,
                &plan.confirmation,
                &current_recovery_identity,
                || {
                    let connection = open_existing_registry_for_write(&fixture.database)?;
                    let changed = connection
                        .execute(
                            "UPDATE roots SET payload=?1 WHERE key=?2",
                            params![competing_payload, record_key(&root)],
                        )
                        .map_err(invalid)?;
                    assert_eq!(changed, 1);
                    Ok(())
                },
            )
            .is_err()
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(competing_payload),
            "the exact CAS must preserve the competing row"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn directory_identity_reads_the_filesystem_uuid() {
        let fixture = Fixture::new();
        let identity =
            directory_identity(&fixture.origin, &real_directory(&fixture.origin).unwrap())
                .unwrap()
                .expect("macOS filesystem identity is supported");
        assert!(identity.volume_uuid.is_some());
    }

    fn mutate_filesystem_identity(identity: &mut DirectoryIdentity) {
        if let Some(uuid) = identity.volume_uuid.as_mut() {
            uuid[0] ^= 1;
        } else {
            identity.filesystem[0] ^= 1;
        }
    }

    #[test]
    fn orphan_removal_yields_while_foreground_admission_owns_history() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("orphan");
        fixture.register(&root, &owner);
        fs::remove_dir(&fixture.origin).unwrap();
        let record = inventory(&fixture.database, None).roots.remove(0);
        let fingerprint = ownership_fingerprint(&record).unwrap();
        let planned = fixture._owned.path().join("foreground");
        let held = admit(&fixture.database, &planned).unwrap();
        assert!(matches!(
            claim_for_removal(&fixture.database, &root, &fingerprint),
            Err(ClaimError::Unavailable(error)) if error.kind() == io::ErrorKind::WouldBlock
        ));
        assert!(root.join(WORKTREE_ROOT_MARKER).is_file());
        assert!(!planned.exists());
        drop(held);
        assert!(claim_for_removal(&fixture.database, &root, &fingerprint).is_ok());
    }

    #[test]
    fn admission_cannot_record_a_different_root() {
        let fixture = Fixture::new();
        let planned = fixture._owned.path().join("planned");
        let admission = admit_with_limit(&fixture.database, &planned, 1).unwrap();
        let (other, owner) = fixture.root("other");
        fs::write(other.join("preserve.txt"), "unrelated data").unwrap();
        assert!(
            admission
                .record(&other, &owner, WorktreeRootSource::LibraryOverride)
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(other.join("preserve.txt")).unwrap(),
            "unrelated data"
        );
        assert!(!planned.exists());
        assert!(inventory(&fixture.database, None).roots.is_empty());
    }

    #[test]
    fn same_path_root_replacement_preserves_the_previous_filesystem_history() {
        for replace_after_admission in [false, true] {
            let fixture = Fixture::new();
            let (root, owner) = fixture.root("root");
            fs::write(root.join("original.txt"), "preserve original").unwrap();
            fixture.register(&root, &owner);
            let previous =
                retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                    .unwrap();
            let admission =
                replace_after_admission.then(|| admit(&fixture.database, &root).unwrap());
            let held = root.with_extension("held");
            fs::rename(&root, &held).unwrap();
            fs::create_dir(&root).unwrap();
            fs::write(
                root.join(WORKTREE_ROOT_MARKER),
                serde_json::to_vec(&owner).unwrap(),
            )
            .unwrap();
            fs::write(root.join("replacement.txt"), "preserve replacement").unwrap();
            if let Some(admission) = admission {
                assert!(
                    admission
                        .record(&root, &owner, WorktreeRootSource::LibraryOverride)
                        .is_err()
                );
            } else {
                assert!(admit(&fixture.database, &root).is_err());
            }
            assert_eq!(
                retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                    .unwrap(),
                previous
            );
            assert_eq!(
                fs::read_to_string(held.join("original.txt")).unwrap(),
                "preserve original"
            );
            assert_eq!(
                fs::read_to_string(root.join("replacement.txt")).unwrap(),
                "preserve replacement"
            );
        }
    }

    #[test]
    fn same_path_origin_replacement_cannot_refresh_old_root_history() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let previous =
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap();
        fs::rename(&fixture.origin, fixture.origin.with_extension("held")).unwrap();
        fs::create_dir(&fixture.origin).unwrap();
        assert!(admit(&fixture.database, &root).is_err());
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            previous
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn retained_uuid_identity_admits_same_object_after_mount_fields_change() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let current_root = directory_identity(&root, &real_directory(&root).unwrap()).unwrap();
        let current_origin =
            directory_identity(&fixture.origin, &real_directory(&fixture.origin).unwrap()).unwrap();
        let mut retained = inventory(&fixture.database, None).roots.remove(0);
        let saved_root = retained.identity.as_mut().unwrap();
        assert!(saved_root.volume_uuid.is_some());
        saved_root.device ^= 1;
        saved_root.filesystem[0] ^= 1;
        let saved_origin = retained.origin_identity.as_mut().unwrap();
        saved_origin.device ^= 1;
        saved_origin.filesystem[0] ^= 1;
        let payload = serde_json::to_string(&retained).unwrap();
        open_registry(&fixture.database, true)
            .unwrap()
            .execute(
                "UPDATE roots SET payload=?1 WHERE key=?2",
                params![payload, record_key(&root)],
            )
            .unwrap();

        admit(&fixture.database, &root)
            .expect("stable UUID and inode should survive remount-scoped fields")
            .record(&root, &owner, WorktreeRootSource::LibraryOverride)
            .unwrap();

        let refreshed = inventory(&fixture.database, None).roots.remove(0);
        assert_eq!(refreshed.identity, current_root);
        assert_eq!(refreshed.origin_identity, current_origin);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn legacy_registration_with_exact_raw_identity_upgrades_during_admission() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let mut retained = inventory(&fixture.database, None).roots.remove(0);
        retained.identity.as_mut().unwrap().volume_uuid = None;
        retained.origin_identity.as_mut().unwrap().volume_uuid = None;
        let previous = serde_json::to_string(&retained).unwrap();
        open_registry(&fixture.database, true)
            .unwrap()
            .execute(
                "UPDATE roots SET payload=?1 WHERE key=?2",
                params![previous, record_key(&root)],
            )
            .unwrap();

        admit(&fixture.database, &root)
            .unwrap()
            .record(&root, &owner, WorktreeRootSource::LibraryOverride)
            .expect("exact prior raw identity and owner proof should allow UUID capture");

        let refreshed = inventory(&fixture.database, None).roots.remove(0);
        assert!(refreshed.identity.unwrap().volume_uuid.is_some());
        assert!(refreshed.origin_identity.unwrap().volume_uuid.is_some());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn remounted_legacy_registration_stays_fenced_for_reviewed_recovery() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let mut retained = inventory(&fixture.database, None).roots.remove(0);
        retained.identity.as_mut().unwrap().volume_uuid = None;
        retained.origin_identity.as_mut().unwrap().volume_uuid = None;
        retained.identity.as_mut().unwrap().device ^= 1;
        retained.identity.as_mut().unwrap().filesystem[0] ^= 1;
        retained.origin_identity.as_mut().unwrap().device ^= 1;
        retained.origin_identity.as_mut().unwrap().filesystem[0] ^= 1;
        let previous = serde_json::to_string(&retained).unwrap();
        open_registry(&fixture.database, true)
            .unwrap()
            .execute(
                "UPDATE roots SET payload=?1 WHERE key=?2",
                params![previous, record_key(&root)],
            )
            .unwrap();

        let error = admit(&fixture.database, &root)
            .err()
            .expect("changed legacy mount identity must require reviewed recovery");
        assert!(
            error
                .to_string()
                .contains("legacy identity without a saved volume UUID")
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(previous)
        );

        // Inventory names the exact reviewed-recovery command, run from the
        // owning repository, so the operator never has to reconstruct it.
        let quote = |path: &Path| crate::broker::shell_quote(&path.to_string_lossy());
        let expected = format!(
            "next: cd {} && aethyme broker gc storage identity plan {} {}",
            quote(&owner.repository_root),
            quote(&fixture.database),
            quote(&root),
        );
        let report = inventory(&fixture.database, None);
        assert!(!report.complete);
        assert!(
            report.issues.iter().any(|issue| issue.ends_with(&expected)),
            "{:?}",
            report.issues
        );
    }

    #[test]
    fn recovery_from_another_repository_names_the_owning_repository() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        retain_legacy_registration(&fixture, &root);

        let other = fixture.origin.with_file_name("other-repository");
        let error = plan_root_identity_recovery_with(
            &fixture.database,
            &root,
            &other,
            "other-0000000000000000",
            &current_recovery_identity,
        )
        .expect_err("another repository cannot review this root");
        assert_eq!(
            error.to_string(),
            format!(
                "current repository binding differs from the retained root owner; run this from {} ({})",
                owner.repository_root.display(),
                owner.repository_key,
            )
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn absent_legacy_origin_uses_only_exact_raw_filesystem_proof() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let mut retained = inventory(&fixture.database, None).roots.remove(0);
        retained.origin_identity.as_mut().unwrap().volume_uuid = None;
        let previous = serde_json::to_string(&retained).unwrap();
        open_registry(&fixture.database, true)
            .unwrap()
            .execute(
                "UPDATE roots SET payload=?1 WHERE key=?2",
                params![previous, record_key(&root)],
            )
            .unwrap();

        fs::remove_dir(&fixture.origin).unwrap();
        assert!(origin_is_missing(&retained).expect("matching raw filesystem proves absence"));
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(previous),
            "absence inspection must not capture a UUID into retained history"
        );

        let mismatch_fixture = Fixture::new();
        let (mismatch_root, mismatch_owner) = mismatch_fixture.root("root");
        mismatch_fixture.register(&mismatch_root, &mismatch_owner);
        let mut mismatched = inventory(&mismatch_fixture.database, None).roots.remove(0);
        let saved_origin = mismatched.origin_identity.as_mut().unwrap();
        saved_origin.volume_uuid = None;
        saved_origin.device ^= 1;
        saved_origin.filesystem[0] ^= 1;
        let mismatch_payload = serde_json::to_string(&mismatched).unwrap();
        open_registry(&mismatch_fixture.database, true)
            .unwrap()
            .execute(
                "UPDATE roots SET payload=?1 WHERE key=?2",
                params![mismatch_payload, record_key(&mismatch_root)],
            )
            .unwrap();
        fs::remove_dir(&mismatch_fixture.origin).unwrap();
        assert!(origin_is_missing(&mismatched).is_err());
        assert_eq!(
            retained_registration(
                &open_registry(&mismatch_fixture.database, false).unwrap(),
                &mismatch_root
            )
            .unwrap(),
            Some(mismatch_payload),
            "mismatched absence must stay unknown without rewriting history"
        );
    }

    #[test]
    fn origin_replacement_after_admission_cannot_rewrite_saved_history() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fs::write(fixture.origin.join("original.txt"), b"original origin").unwrap();
        fixture.register(&root, &owner);
        let previous =
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap();
        let admission = admit(&fixture.database, &root).unwrap();
        let held = fixture.origin.with_extension("held");
        fs::rename(&fixture.origin, &held).unwrap();
        fs::create_dir(&fixture.origin).unwrap();
        fs::write(
            fixture.origin.join("replacement.txt"),
            b"replacement origin",
        )
        .unwrap();

        assert!(
            admission
                .record(&root, &owner, WorktreeRootSource::LibraryOverride)
                .is_err()
        );
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            previous
        );
        assert_eq!(
            fs::read(held.join("original.txt")).unwrap(),
            b"original origin"
        );
        assert_eq!(
            fs::read(fixture.origin.join("replacement.txt")).unwrap(),
            b"replacement origin"
        );
    }

    #[test]
    fn unknown_saved_filesystem_identity_is_preserved_without_a_fresh_proof() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let connection = open_registry(&fixture.database, true).unwrap();
        let mut retained = inventory(&fixture.database, None).roots.remove(0);
        retained.identity = None;
        let unknown = serde_json::to_string(&retained).unwrap();
        connection
            .execute("UPDATE roots SET payload=?1", [&unknown])
            .unwrap();
        drop(connection);
        assert!(admit(&fixture.database, &root).is_err());
        assert_eq!(
            retained_registration(&open_registry(&fixture.database, false).unwrap(), &root)
                .unwrap(),
            Some(unknown)
        );
    }

    #[test]
    fn marker_edits_after_claim_are_validated_from_the_pinned_witness_before_deletion() {
        use std::os::unix::fs::MetadataExt;

        let fixture = Fixture::new();
        let (root, mut owner) = fixture.root("root");
        let payload = root.join("retained.txt");
        fs::write(&payload, "must survive changed authority").unwrap();
        fixture.register(&root, &owner);
        fs::remove_dir(&fixture.origin).unwrap();
        let record = inventory(&fixture.database, None).roots.remove(0);
        let fingerprint = ownership_fingerprint(&record).unwrap();
        let mut claim = claim_for_removal(&fixture.database, &root, &fingerprint).unwrap();
        let marker_path = root.join(WORKTREE_ROOT_MARKER);
        let before = fs::metadata(&marker_path).unwrap();
        owner.repository_key = "changed-owner-after-claim".into();
        let changed = serde_json::to_vec(&owner).unwrap();
        fs::write(&marker_path, &changed).unwrap();
        let after = fs::metadata(&marker_path).unwrap();
        assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));

        assert!(claim.remove(None).is_err());
        assert_eq!(
            fs::read_to_string(&payload).unwrap(),
            "must survive changed authority"
        );
        assert_eq!(fs::read(&marker_path).unwrap(), changed);
    }

    #[test]
    fn a_restored_origin_after_claim_revokes_deletion_before_the_first_unlink() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fs::write(
            root.join("retained.txt"),
            "restored repository keeps its worktrees",
        )
        .unwrap();
        fixture.register(&root, &owner);
        fs::remove_dir(&fixture.origin).unwrap();
        let record = inventory(&fixture.database, None).roots.remove(0);
        let fingerprint = ownership_fingerprint(&record).unwrap();
        let mut claim = claim_for_removal(&fixture.database, &root, &fingerprint).unwrap();

        fs::create_dir(&fixture.origin).unwrap();
        assert!(claim.remove(None).is_err());
        assert_eq!(
            fs::read_to_string(root.join("retained.txt")).unwrap(),
            "restored repository keeps its worktrees"
        );
        assert!(root.join(WORKTREE_ROOT_MARKER).is_file());
    }

    #[test]
    fn readonly_missing_history_does_not_create_state_and_expiry_is_incomplete() {
        let fixture = Fixture::new();
        assert!(!inventory(&fixture.database, None).complete);
        assert!(!fixture.database.parent().unwrap().exists());
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let found = inventory(&fixture.database, Some(Instant::now()));
        assert!(!found.complete);
        assert!(found.roots.is_empty());
    }

    #[test]
    fn changed_root_marker_and_registry_cannot_reuse_a_reviewed_proof() {
        let fixture = Fixture::new();
        let (root, mut owner) = fixture.root("root");
        fixture.register(&root, &owner);
        fs::remove_dir(&fixture.origin).unwrap();
        let record = inventory(&fixture.database, None).roots.remove(0);
        let fingerprint = ownership_fingerprint(&record).unwrap();
        owner.repository_key = "forged-other-owner".into();
        fs::write(
            root.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&owner).unwrap(),
        )
        .unwrap();
        assert!(revalidate(&fixture.database, &root, &fingerprint).is_err());
        assert!(!inventory(&fixture.database, None).complete);
        fs::write(root.join(WORKTREE_ROOT_MARKER), b"{}").unwrap();
        assert!(revalidate(&fixture.database, &root, &fingerprint).is_err());
        // Replacing the entire directory cannot retain the old object proof.
        fs::rename(&root, root.with_extension("retained")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&owner).unwrap(),
        )
        .unwrap();
        assert!(!inventory(&fixture.database, None).complete);
        assert!(root.with_extension("retained").is_dir());
    }

    #[test]
    fn unavailable_or_replaced_origin_filesystem_is_not_an_orphan() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        fs::remove_dir(&fixture.origin).unwrap();
        let mut record = inventory(&fixture.database, None).roots.remove(0);
        assert!(origin_is_missing(&record).unwrap());
        mutate_filesystem_identity(record.origin_identity.as_mut().unwrap());
        assert!(origin_is_missing(&record).is_err());
        assert!(ownership_fingerprint(&record).is_err());
        record.origin_identity = None;
        assert!(origin_is_missing(&record).is_err());
    }

    #[test]
    fn unverified_marker_symlink_and_oversized_record_are_refused() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fs::rename(root.join(WORKTREE_ROOT_MARKER), root.join("held-marker")).unwrap();
        symlink(root.join("held-marker"), root.join(WORKTREE_ROOT_MARKER)).unwrap();
        assert!(
            register(
                &fixture.database,
                &root,
                &owner,
                WorktreeRootSource::HostState
            )
            .is_err()
        );
        // Admission initializes its private coordination database before root
        // creation. An unverified marker must never acquire a history row.
        assert!(inventory(&fixture.database, None).roots.is_empty());
        assert_eq!(
            fs::read(root.join("held-marker")).unwrap(),
            serde_json::to_vec(&owner).unwrap()
        );
        fs::remove_file(root.join(WORKTREE_ROOT_MARKER)).unwrap();
        fs::write(
            root.join(WORKTREE_ROOT_MARKER),
            vec![b'x'; MAX_RECORD_BYTES + 1],
        )
        .unwrap();
        assert!(read_marker(&root).is_err());
        fs::write(
            root.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&owner).unwrap(),
        )
        .unwrap();
        fixture.register(&root, &owner);
        let connection = open_registry(&fixture.database, true).unwrap();
        connection
            .execute_batch("PRAGMA ignore_check_constraints=ON")
            .unwrap();
        connection
            .execute(
                "UPDATE roots SET payload=?1",
                ["x".repeat(MAX_RECORD_BYTES + 1)],
            )
            .unwrap();
        drop(connection);
        assert!(!inventory(&fixture.database, None).complete);
    }

    #[test]
    fn missing_roots_are_pruned_with_a_rotating_bounded_cursor() {
        let fixture = Fixture::new();
        let mut roots = Vec::new();
        for index in 0..PAGE_RECORDS + 5 {
            let (root, owner) = fixture.root(&format!("root-{index}"));
            fixture.register(&root, &owner);
            roots.push(root);
        }
        for root in &roots {
            fs::remove_dir_all(root).unwrap();
        }
        let (live, owner) = fixture.root("live");
        for _ in 0..4 {
            fixture.register(&live, &owner);
        }
        let connection = open_registry(&fixture.database, false).unwrap();
        let count: usize = connection
            .query_row("SELECT count(*) FROM roots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1, "missing metadata must not accumulate forever");
        drop(connection);
        let found = inventory(&fixture.database, None);
        assert!(found.complete, "{:?}", found.issues);
        assert_eq!(found.roots.len(), 1);
    }

    #[test]
    fn symlinked_registry_and_unsupported_schema_are_retained_unknown() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let path = registry_path(&fixture.database).unwrap();
        let kept = path.with_extension("kept");
        fs::rename(&path, &kept).unwrap();
        symlink(&kept, &path).unwrap();
        assert!(!inventory(&fixture.database, None).complete);
        assert!(
            register(
                &fixture.database,
                &root,
                &owner,
                WorktreeRootSource::HostState
            )
            .is_err()
        );
        fs::remove_file(&path).unwrap();
        fs::rename(&kept, &path).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection.pragma_update(None, "user_version", 99).unwrap();
        drop(connection);
        assert!(!inventory(&fixture.database, None).complete);
    }
    #[test]
    fn full_registry_advances_maintenance_even_when_admission_is_refused() {
        let fixture = Fixture::new();
        let mut roots = Vec::new();
        for index in 0..PAGE_RECORDS + 1 {
            let (root, owner) = fixture.root(&format!("kept-{index}"));
            register_with_limit(
                &fixture.database,
                &root,
                &owner,
                WorktreeRootSource::HostState,
                PAGE_RECORDS + 1,
            )
            .unwrap();
            roots.push(root);
        }
        roots.sort_by_key(|root| record_key(root));
        fs::remove_dir_all(roots.last().unwrap()).unwrap();
        let connection = open_registry(&fixture.database, true).unwrap();
        connection
            .execute(
                "UPDATE registry_meta SET value='' WHERE key='prune_cursor'",
                [],
            )
            .unwrap();
        drop(connection);
        let (new_root, owner) = fixture.root("new-admission");
        assert!(
            register_with_limit(
                &fixture.database,
                &new_root,
                &owner,
                WorktreeRootSource::HostState,
                PAGE_RECORDS + 1
            )
            .is_err()
        );
        let connection = open_registry(&fixture.database, false).unwrap();
        let present: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM roots WHERE key=?1)",
                [record_key(&new_root)],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            !present,
            "denied admission must not be registered prematurely"
        );
        drop(connection);
        register_with_limit(
            &fixture.database,
            &new_root,
            &owner,
            WorktreeRootSource::HostState,
            PAGE_RECORDS + 1,
        )
        .unwrap();
        assert!(
            inventory(&fixture.database, None)
                .roots
                .iter()
                .any(|record| record.root == new_root)
        );
    }

    #[test]
    #[ignore = "owned subprocess entrypoint for cross-process registry exclusion"]
    fn registry_admission_child() {
        let Some(database) = std::env::var_os("AETHYME_REGISTRY_TEST_DATABASE") else {
            return;
        };
        let root = PathBuf::from(std::env::var_os("AETHYME_REGISTRY_TEST_ROOT").unwrap());
        let marker = read_marker(&root).unwrap();
        let expected_blocked = std::env::var_os("AETHYME_REGISTRY_TEST_BLOCKED").is_some();
        let result = if expected_blocked {
            admit_with_limit_and_wait(Path::new(&database), &root, MAX_RECORDS, Duration::ZERO)
                .and_then(|admission| {
                    admission.record(&root, &marker, WorktreeRootSource::HostState)
                })
        } else {
            register(
                Path::new(&database),
                &root,
                &marker,
                WorktreeRootSource::HostState,
            )
        };
        if expected_blocked {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        } else {
            result.unwrap();
        }
    }

    #[test]
    fn removal_claim_excludes_new_admission_in_another_process_until_it_drops() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let held_origin = fixture.origin.with_extension("held");
        fs::rename(&fixture.origin, &held_origin).unwrap();
        let record = inventory(&fixture.database, None).roots.remove(0);
        let fingerprint = ownership_fingerprint(&record).unwrap();
        let claim = claim_for_removal(&fixture.database, &root, &fingerprint).unwrap();
        // Restore the same directory: a replacement origin is independently
        // refused even after exclusion ends. This case isolates the lock.
        fs::rename(&held_origin, &fixture.origin).unwrap();
        let child = |blocked| {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "worktree_registry::tests::registry_admission_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env("AETHYME_REGISTRY_TEST_DATABASE", &fixture.database)
                .env("AETHYME_REGISTRY_TEST_ROOT", &root)
                .env_remove("AETHYME_REGISTRY_TEST_BLOCKED");
            if blocked {
                command.env("AETHYME_REGISTRY_TEST_BLOCKED", "1");
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "child must actually execute its assertion"
            );
        };
        child(true);
        assert!(root.join(WORKTREE_ROOT_MARKER).is_file());
        drop(claim);
        child(false);
        assert!(root.is_dir());
    }

    #[test]
    fn registry_never_changes_arbitrary_host_database_parent_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let parent = fixture.database.parent().unwrap();
        fs::create_dir(parent).unwrap();
        fs::set_permissions(parent, fs::Permissions::from_mode(0o755)).unwrap();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        assert_eq!(
            fs::metadata(parent).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            fs::metadata(registry_directory(&fixture.database).unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    #[test]
    fn symlinked_and_hardlinked_registry_locks_cannot_split_exclusion() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        let path = registry_path(&fixture.database)
            .unwrap()
            .with_extension("lock");
        let kept = path.with_extension("kept-lock");
        fs::rename(&path, &kept).unwrap();
        symlink(&kept, &path).unwrap();
        assert!(registry_lock(&fixture.database, true).is_err());
        fs::remove_file(&path).unwrap();
        fs::hard_link(&kept, &path).unwrap();
        assert!(registry_lock(&fixture.database, true).is_err());
        assert_eq!(fs::metadata(&kept).unwrap().len(), 0);
    }
    #[test]
    fn absent_root_requires_original_mounted_filesystem_before_retiring_work() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        fixture.register(&root, &owner);
        fs::remove_dir(&fixture.origin).unwrap();
        let record = inventory(&fixture.database, None).roots.remove(0);
        let fingerprint = ownership_fingerprint(&record).unwrap();
        fs::remove_dir_all(&root).unwrap();
        let claim = claim_for_removal(&fixture.database, &root, &fingerprint).unwrap();
        assert!(claim.already_absent);
        drop(claim);
        let mut changed_volume = record;
        mutate_filesystem_identity(changed_volume.identity.as_mut().unwrap());
        let payload = serde_json::to_string(&changed_volume).unwrap();
        let fingerprint = format!("{:x}", Sha256::digest(payload.as_bytes()));
        let connection = open_registry(&fixture.database, true).unwrap();
        connection
            .execute(
                "UPDATE roots SET payload=?1 WHERE key=?2",
                params![payload, record_key(&root)],
            )
            .unwrap();
        drop(connection);
        assert!(matches!(
            claim_for_removal(&fixture.database, &root, &fingerprint),
            Err(ClaimError::Unavailable(_))
        ));
    }
    #[test]
    fn registry_cannot_be_placed_inside_a_root_it_may_remove() {
        let fixture = Fixture::new();
        let (root, owner) = fixture.root("root");
        let database = root.join("host-operations.db");
        assert!(
            register(
                &database,
                &root,
                &owner,
                WorktreeRootSource::LibraryOverride
            )
            .is_err()
        );
        assert!(!registry_directory(&database).unwrap().exists());
        assert!(root.join(WORKTREE_ROOT_MARKER).is_file());
    }
}

#[cfg(all(test, target_os = "macos"))]
mod stable_object_volume_tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};

    #[test]
    fn volume_capture_refuses_symlinks_and_changed_object_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("pointer");
        fs::write(&path, "gitdir: fixture").unwrap();
        let metadata = fs::symlink_metadata(&path).unwrap();
        let uuid = stable_volume_uuid_for_object(&path, metadata.dev(), metadata.ino()).unwrap();
        assert!(uuid.iter().any(|byte| *byte != 0));
        assert!(stable_volume_uuid_for_object(&path, metadata.dev() + 1, metadata.ino()).is_err());
        assert!(stable_volume_uuid_for_object(&path, metadata.dev(), metadata.ino() + 1).is_err());
        let alias = directory.path().join("alias");
        symlink(&path, &alias).unwrap();
        assert!(stable_volume_uuid_for_object(&alias, metadata.dev(), metadata.ino()).is_err());
    }
}
