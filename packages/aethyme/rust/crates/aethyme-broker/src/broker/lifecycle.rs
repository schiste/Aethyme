use super::*;
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::time::Duration;

mod abandon_guard;
mod accessors;
mod adopt_entry;
mod adopt_session;
mod advisory_actions;
mod advisory_reads;
mod advisory_records;
mod agent_entry;
mod agent_log_identity;
mod agent_spawn;
mod agent_start;
mod bound_directory;
mod bound_directory_sync;
mod bound_root;
mod broker_settings;
mod cache_bindings;
mod cache_initialize;
mod cache_root_capture;
mod checkout_limits;
mod checkout_storage;
mod close_entry;
mod close_session;
mod close_unpushed;
mod collaboration;
mod context_binding;
mod context_cache_root;
mod context_capture;
mod context_paths;
mod context_validity;
mod context_values;
mod fresh_root_finish;
mod fresh_root_preflight;
mod fresh_root_reserve;
mod gated_agent_control;
mod gated_agent_signal;
mod handles;
mod legacy_binding;
mod note_reads;
mod note_send;
mod open_core;
mod open_recovery;
mod open_snapshot;
mod open_standard;
mod recovery_apply;
mod recovery_apply_entry;
mod recovery_cargo_inventory;
mod recovery_cargo_publish;
mod recovery_identity;
mod recovery_inventory;
mod recovery_marker_bytes;
mod recovery_marker_write;
mod recovery_plan;
mod repository_paths;
mod reservation;
mod reuse_freshness;
mod reuse_revalidate;
mod reuse_sync;
mod reuse_target;
mod root_candidates;
mod root_guards;
mod root_marker;
mod root_plan;
mod root_preflight;
mod root_prepare;
mod session_worktree;
mod start_base;
mod start_events;
mod start_rollback;
mod start_worktree;
mod storage_context_v2;
mod storage_context_v4;
mod volume_cache_root;
mod worktree_naming;

use agent_log_identity::same_path;
pub(super) use agent_spawn::{create_agent_log, remove_created_agent_log, spawn_blocked_agent};
use bound_directory::{bound_directory_identity, require_bound_directory_identity};
use bound_directory_sync::{sync_bound_directory, verify_private_worktree_root_permissions};
use cache_root_capture::preparation_cache_journal_has_rows;
use cache_root_capture::{
    capture_preparation_cache_root, validate_captured_preparation_cache_root,
};
use checkout_storage::storage_pressure_refusal;
use context_values::{
    canonical_coordinator_db_path, environment_path, hex_digest, set_command_path,
};
#[cfg(test)]
use legacy_binding::legacy_worktree_root_binding_digest;
use recovery_cargo_inventory::fresh_root_recovery_cargo_inventory;
#[cfg(unix)]
use recovery_cargo_inventory::{
    recovery_directory_artifact_identity, same_recovery_directory_object,
};
use recovery_cargo_publish::normalize_fresh_root_recovery_cargo;
use recovery_identity::{
    canonical_json_value_bytes, fresh_root_identity, fresh_root_recovery_identity,
    fresh_root_reservation_digest,
};
use recovery_inventory::fresh_root_recovery_inventory;
#[cfg(unix)]
use recovery_inventory::{
    fresh_root_recovery_cargo_temporary_name, fresh_root_recovery_cargo_writer_temporary_name,
};
use recovery_marker_bytes::fresh_root_recovery_marker_bytes;
use recovery_marker_bytes::recovery_path_file_bytes;
#[cfg(unix)]
use recovery_marker_bytes::recovery_path_file_bytes_with_links;
use recovery_marker_write::{
    create_fresh_root_recovery_marker, sync_fresh_root_recovery_marker_file,
};
use reuse_target::{is_full_commit_oid, reuse_freshness_refusal};
pub(crate) use root_candidates::{canonical_prefix, worktree_root_candidates_for};
use root_candidates::{configured_root_unavailable_for, root_path_is_inside_repository};
pub(crate) use root_guards::validate_preparation_cache_root_guard;
use root_guards::{capture_worktree_placement_root_guard, validate_worktree_placement_root_guard};
use root_plan::resolves_to;
pub(crate) use root_plan::{plan_worktree_root_for, plan_worktree_root_with_context};
use root_preflight::preflight_worktree_root;
#[cfg(test)]
use root_preflight::prepare_worktree_root_directory;
#[cfg(test)]
use root_preflight::worktree_storage_minimum;
use start_events::{
    capture_spawned_worktree_instance_witness, record_agent_execution_event,
    record_workspace_create_event, timed_start_phase,
};
pub(super) use start_rollback::rollback_unregistered_start;
use start_rollback::{path_is_explicitly_absent, refuse_nested_pool_destination};
use storage_context_v2::CapturedBrokerStorageContextV2;
use storage_context_v4::{CapturedBrokerStorageContextV4, deserialize_required_option};
pub(crate) use volume_cache_root::capture_worktree_volume_preparation_cache_root;
use volume_cache_root::{
    matches_capture_state, preparation_cache_namespace_path, preparation_root_request_id,
};

const BROKER_OPEN_HOST_OPERATION_DB_ENV: &str = "AETHYME_BROKER_OPEN_HOST_OPERATION_DB";

const BROKER_OPEN_HOST_STATE_EXPLICIT_ENV: &str = "AETHYME_BROKER_OPEN_HOST_STATE_EXPLICIT";

const BROKER_OPEN_WORKTREE_ROOT_ENV: &str = "AETHYME_BROKER_OPEN_WORKTREE_ROOT";

const BROKER_OPEN_COLLABORATION_ROOT_ENV: &str = "AETHYME_BROKER_OPEN_COLLABORATION_ROOT";

// Keep the private transport key stable; the payload version rejects old children explicitly.
const BROKER_OPEN_STORAGE_CONTEXT_ENV: &str = "AETHYME_BROKER_STORAGE_CONTEXT_V1";

const PREPARATION_CACHE_ROOT_ENV: &str = "AETHYME_PREPARATION_CACHE_ROOT";

pub(crate) const WORKTREE_VOLUME_PREPARATION_CACHE_ROOT: &str = ".aethyme-preparation-cache";

const BROKER_OPEN_STORAGE_CONTEXT_LEGACY_VERSION: u32 = 2;

const BROKER_OPEN_STORAGE_CONTEXT_V4_VERSION: u32 = 4;

const BROKER_OPEN_STORAGE_CONTEXT_MAX_BYTES: usize = 32 * 1024;

const ARTIFACT_SWEEP_NAMESPACE_V2_DOMAIN: &[u8] = b"aethyme-artifact-sweep-context-v2\0";

const ARTIFACT_SWEEP_NAMESPACE_V4_DOMAIN: &[u8] = b"aethyme-artifact-sweep-context-v4\0";

/// How long `broker start` at the checkout limit waits for a maintenance
/// pass that holds the GC lock before its own removal pass: one background
/// removal pass. While `start` waits, the worker does not take the lock
/// again.
const CHECKOUT_CAPACITY_LOCK_WAIT: std::time::Duration = crate::gc::GC_LOCK_FOREGROUND_WAIT;

/// The removal budget `broker start` spends at the checkout limit before it
/// refuses.
const CHECKOUT_CAPACITY_CLEANUP_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// The least space one in-flight start is assumed to still need, when
/// nothing better is measured: the storage admission of a concurrent start
/// subtracts it per live reservation.
const IN_FLIGHT_CHECKOUT_FLOOR_BYTES: u64 = 256 * 1024 * 1024;

/// How long `broker start` below the storage reserve spends stripping closed
/// checkouts and deleting what that moved into the trash before refusing.
const STORAGE_PRESSURE_STRIP_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

struct CreatedSessionWorktree {
    phase_timings_ms: std::collections::BTreeMap<String, u64>,
    slug: String,
    branch: String,
    start_base: SessionStartBase,
    worktree: GitRepo,
    worktree_placement: WorktreePlacement,
    selected_promote_branch: String,
    /// The narrow claim on this checkout's path and branch. The repository
    /// lifecycle lock is already released; the caller releases this once the
    /// session row is committed or its rollback is done.
    reservation: crate::start_reservation::StartReservation,
}

struct AgentExecutionTelemetry<'a> {
    session_id: i64,
    base_target_sha: &'a str,
    pid: u32,
    outcome: crate::audit::BrokerOutcome,
    duration_ms: u64,
}

#[derive(Clone)]
struct ReusePrefetchedDefaultBranch {
    session_id: i64,
    drift: Option<crate::DefaultBranchDrift>,
    note: Option<String>,
    refresh: Option<crate::session_push::DefaultBranchRefreshEvidence>,
}

struct ReuseFreshnessDecision {
    report: crate::AdoptBaseFreshness,
    observation: crate::broker::SessionBaseObservation,
    refresh_diff_base: Option<String>,
    checkout_moved_to: Option<String>,
    integration_sync: Option<AdoptIntegrationSync>,
}

struct ReuseTarget {
    reference: String,
    commit: String,
    evidence: Option<crate::SessionStartBaseEvidence>,
    default_ref: Option<String>,
    promote_branch: String,
    verify_ref: bool,
}

#[derive(Clone, Copy)]
enum StartupGcMaintenance {
    Full,
    ConfirmedJournalOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BoundDirectoryIdentity {
    canonical_path: PathBuf,
    device: u64,
    inode: u64,
    uid: u32,
}

struct FreshWorktreeRootCandidate {
    root: PathBuf,
    parent_identity_json: String,
    layout: crate::store::repository_binding::RepositoryWorktreeRootLayout,
    source: WorktreeRootSource,
}

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum FreshRootRecoveryPathState {
    Missing,
    Empty,
    ExactMarker,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum FreshRootRecoveryCargoState {
    EmptyDirectory,
    ExactConfig,
    ExactWriterTemporary { name: String },
    ExactWriterConfigAndTemporary { name: String },
    ExactAtomicTemporary { name: String },
    ExactAtomicConfigAndTemporary { name: String },
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
struct FreshRootRecoveryCargoInventory {
    directory_identity: crate::worktree_registry::RecoveryArtifactIdentity,
    state: FreshRootRecoveryCargoState,
    file_identity: Option<crate::worktree_registry::RecoveryArtifactIdentity>,
    bytes_sha256: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
struct FreshRootRecoveryInventory {
    state: FreshRootRecoveryPathState,
    root_identity: Option<BoundDirectoryIdentity>,
    root_mode: Option<u32>,
    entries: Vec<String>,
    marker_bytes_sha256: Option<String>,
    marker_identity: Option<crate::worktree_registry::RecoveryArtifactIdentity>,
    cargo: Option<FreshRootRecoveryCargoInventory>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FreshRootRecoveryApplyCheckpoint {
    BeforeRegistryInitialization,
    AfterRegistryInitializationBeforeMarker,
    MarkerDurablyPublishedBeforeRegistryRecord,
    RegistryRowDurablyRecordedBeforeBinding,
    /// Test-only points between a step and the identity check that follows
    /// it. Their result is ignored: they only let a test change the disk.
    #[cfg(test)]
    PlanConfirmed,
    #[cfg(test)]
    RootCreated,
    #[cfg(test)]
    RegistryInitialized,
    #[cfg(test)]
    MarkerWritten,
    #[cfg(test)]
    RegistryRecorded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FreshRootPublicationCheckpoint {
    MarkerDurablyPublishedBeforeRegistryRecord,
    RegistryRowDurablyRecorded,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct FreshRootRecoveryPlan {
    pub(crate) schema_version: u32,
    pub(crate) binding: crate::store::repository_binding::RepositoryWorktreeBinding,
    pub(crate) repository_root: PathBuf,
    pub(crate) repository_key: String,
    pub(crate) broker_database: PathBuf,
    pub(crate) host_operation_database: PathBuf,
    pub(crate) worktree_root: PathBuf,
    pub(crate) layout: crate::store::repository_binding::RepositoryWorktreeRootLayout,
    pub(crate) source: WorktreeRootSource,
    pub(crate) parent_identity: BoundDirectoryIdentity,
    root_inventory: FreshRootRecoveryInventory,
    pub(crate) registry: crate::worktree_registry::FreshRootRegistryObservation,
    pub(crate) expected_marker_bytes_sha256: String,
    pub(crate) binding_record_sha256: String,
    pub(crate) can_apply: bool,
    pub(crate) refusal: Option<String>,
    pub(crate) digest: String,
}

#[derive(serde::Serialize)]
struct FreshRootRecoveryDigestInput<'a> {
    schema_version: u32,
    binding: &'a crate::store::repository_binding::RepositoryWorktreeBinding,
    repository_root: &'a Path,
    repository_key: &'a str,
    broker_database: &'a Path,
    host_operation_database: &'a Path,
    worktree_root: &'a Path,
    layout: crate::store::repository_binding::RepositoryWorktreeRootLayout,
    source: WorktreeRootSource,
    parent_identity: &'a BoundDirectoryIdentity,
    root_inventory: &'a FreshRootRecoveryInventory,
    registry: &'a crate::worktree_registry::FreshRootRegistryObservation,
    expected_marker_bytes_sha256: &'a str,
    binding_record_sha256: &'a str,
    can_apply: bool,
    refusal: &'a Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct LegacyWorktreeRootBindingPlan {
    pub(crate) schema_version: u32,
    pub(crate) repository_root: PathBuf,
    pub(crate) git_common_dir: PathBuf,
    pub(crate) repository_key: String,
    pub(crate) broker_db_path: PathBuf,
    pub(crate) worktree_root: PathBuf,
    pub(crate) layout: String,
    pub(crate) source: WorktreeRootSource,
    pub(crate) parent_identity: BoundDirectoryIdentity,
    pub(crate) worktree_identity: BoundDirectoryIdentity,
    pub(crate) digest: String,
}

struct LegacyWorktreeRootBindingDigestInput<'a> {
    repository_root: &'a Path,
    git_common_dir: &'a Path,
    repository_key: &'a str,
    broker_db_path: &'a Path,
    worktree_root: &'a Path,
    layout: &'a str,
    source: WorktreeRootSource,
    parent_identity: &'a str,
    worktree_identity: &'a str,
}

#[derive(Debug)]
pub(super) struct GatedAgent {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    released: bool,
}

impl Drop for GatedAgent {
    fn drop(&mut self) {
        if !self.released {
            crate::warn_unrecorded(
                "stop and reap an unreleased gated agent during drop",
                self.abort(),
            );
        }
        #[cfg(unix)]
        if self.released {
            // The Child handle is dropped immediately afterward and never
            // waited elsewhere. Until this sole waiter reaps it, the PID cannot
            // be recycled. No signals are issued by this best-effort reaper.
            let pid = self.child.id() as libc::pid_t;
            crate::warn_unrecorded(
                "start released agent reaper",
                std::thread::Builder::new()
                    .name("aethyme-agent-reaper".into())
                    .spawn(move || {
                        loop {
                            let mut status = 0;
                            // SAFETY: this thread is the sole waiter for this unreaped
                            // owned child; status points to initialized writable storage.
                            let result = unsafe { libc::waitpid(pid, &mut status, 0) };
                            if result == pid {
                                break;
                            }
                            let error = std::io::Error::last_os_error();
                            if result < 0 && error.kind() == std::io::ErrorKind::Interrupted {
                                continue;
                            }
                            if result < 0 && error.raw_os_error() != Some(libc::ECHILD) {
                                crate::warn_unrecorded("reap released agent", Err::<(), _>(error));
                            }
                            break;
                        }
                    })
                    .map(|_| ()),
            );
        }
    }
}

pub(super) struct CreatedAgentLog {
    pub(super) path: PathBuf,
    identity: AgentLogIdentity,
}

#[derive(Clone, Copy)]
struct AgentLogIdentity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

/// Most bytes in an automation note's fingerprint.
pub const AUTOMATION_NOTE_FINGERPRINT_MAX_BYTES: usize = 128;

/// Prefix every automation note sender carries.
pub const AUTOMATION_SENDER_PREFIX: &str = "automation:";

#[cfg(all(test, unix))]
mod fresh_root_recovery_inventory_tests {
    mod apply_refusal_tests;

    use super::*;
    use crate::store::repository_binding::{
        FreshRepositoryRootReservation, RepositoryRootIdentity, RepositoryWorktreeBindingState,
        RepositoryWorktreeRootLayout,
    };
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::process::Command;

    struct FreshRootFixture {
        _owner: tempfile::TempDir,
        _storage: crate::test_storage::TestStorage,
        broker: Broker,
        root: PathBuf,
        host_operation_database: PathBuf,
        expected_parent: BoundDirectoryIdentity,
        reservation: FreshRepositoryRootReservation,
    }

    fn marker(repository_root: &Path) -> WorktreeRootMarker {
        WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: "test-repository".into(),
            repository_root: repository_root.to_path_buf(),
        }
    }

    fn create_private_directory(path: &Path) {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(path).unwrap();
    }

    fn canonical_temp_root(directory: &tempfile::TempDir) -> PathBuf {
        directory.path().canonicalize().unwrap()
    }

    fn git(repository: &Path, arguments: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(arguments)
            .output()
            .expect("run fixture git command");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            arguments,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn fresh_root_fixture(root_exists: bool) -> FreshRootFixture {
        let owner = tempfile::tempdir().unwrap();
        let owner_root = owner.path().canonicalize().unwrap();
        let repository = owner_root.join("repository");
        create_private_directory(&repository);
        git(&repository, &["init", "-q", "-b", "main"]);
        git(
            &repository,
            &[
                "-c",
                "user.name=Aethyme Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-qm",
                "fixture",
            ],
        );

        let storage = crate::test_storage::TestStorage::new();
        let host_operation_database = storage.host_state_dir().join("host-operations.db");
        let parent = owner_root.join("managed-roots");
        create_private_directory(&parent);
        let root = parent.join("worktrees");
        if root_exists {
            create_private_directory(&root);
        }
        let options = storage.options().with_worktree_root(root.clone());
        let mut broker = Broker::open_with_options(&repository, options).unwrap();
        let binding = broker.store().repository_worktree_binding().unwrap();
        assert_eq!(binding.state, RepositoryWorktreeBindingState::FreshUnbound);
        let identity = RepositoryRootIdentity {
            repository_root: binding.repository_root.unwrap(),
            git_common_dir: binding.git_common_dir.unwrap(),
            repository_key: binding.repository_key.unwrap(),
            broker_db_path: binding.broker_db_path.unwrap(),
            bootstrap_nonce: binding.bootstrap_nonce.unwrap(),
        };
        let expected_parent = bound_directory_identity(&parent).unwrap();
        let parent_identity_json = serde_json::to_string(&expected_parent).unwrap();
        let layout = RepositoryWorktreeRootLayout::DirectRoot;
        let source = WorktreeRootSource::LibraryOverride;
        let reservation_digest =
            fresh_root_reservation_digest(&identity, &root, layout, source, &parent_identity_json)
                .unwrap();
        let reservation = FreshRepositoryRootReservation {
            identity,
            worktree_root: root.clone(),
            layout,
            source,
            reservation_digest,
            parent_identity_json,
        };
        broker
            .store()
            .reserve_fresh_repository_worktree_root(&reservation)
            .unwrap();
        FreshRootFixture {
            _owner: owner,
            _storage: storage,
            broker,
            root,
            host_operation_database,
            expected_parent,
            reservation,
        }
    }

    fn bound_root_fixture() -> FreshRootFixture {
        let mut fixture = fresh_root_fixture(false);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        fixture
            .broker
            .apply_fresh_worktree_root_recovery(&plan.digest)
            .unwrap();
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::Bound
        );
        fixture
    }

    /// Rewrite the identities saved when the root was bound, as an older mount
    /// or a replaced directory would have left them.
    fn rewrite_bound_identities(
        fixture: &FreshRootFixture,
        rewrite_parent: impl Fn(&mut BoundDirectoryIdentity),
        rewrite_root: impl Fn(&mut BoundDirectoryIdentity),
    ) {
        let binding = fixture
            .broker
            .store_ref()
            .repository_worktree_binding()
            .unwrap();
        let mut parent: BoundDirectoryIdentity =
            serde_json::from_str(binding.parent_identity_json.as_deref().unwrap()).unwrap();
        let mut root: BoundDirectoryIdentity =
            serde_json::from_str(binding.worktree_identity_json.as_deref().unwrap()).unwrap();
        rewrite_parent(&mut parent);
        rewrite_root(&mut root);
        rusqlite::Connection::open(fixture.broker.store_ref().db_path())
            .unwrap()
            .execute(
                "UPDATE repository_worktree_binding
                 SET parent_identity_json = ?1, worktree_identity_json = ?2",
                rusqlite::params![
                    serde_json::to_string(&parent).unwrap(),
                    serde_json::to_string(&root).unwrap()
                ],
            )
            .unwrap();
    }

    fn assert_bound_root_refused(fixture: &FreshRootFixture, expected: &str) {
        let error = fixture
            .broker
            .validate_bound_repository_worktree_root()
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bound_root_survives_a_renumbered_mount_when_the_registry_saved_its_volume() {
        let fixture = bound_root_fixture();
        rewrite_bound_identities(&fixture, |v| v.device += 4, |v| v.device += 4);
        assert_eq!(
            fixture
                .broker
                .validate_bound_repository_worktree_root()
                .unwrap(),
            Some(fixture.root.clone())
        );
    }

    #[test]
    fn bound_root_with_a_new_device_needs_a_saved_volume_uuid() {
        let fixture = bound_root_fixture();
        rewrite_bound_identities(&fixture, |v| v.device += 4, |v| v.device += 4);
        let registry =
            crate::worktree_registry::registry_path(&fixture.host_operation_database).unwrap();
        let connection = rusqlite::Connection::open(registry).unwrap();
        let (key, payload): (String, String) = connection
            .query_row(
                "SELECT key, payload FROM roots WHERE instr(payload, ?1) > 0",
                [fixture.root.to_str().unwrap()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let mut record: serde_json::Value = serde_json::from_str(&payload).unwrap();
        record["identity"]
            .as_object_mut()
            .unwrap()
            .remove("volume_uuid");
        record["origin_identity"]
            .as_object_mut()
            .unwrap()
            .remove("volume_uuid");
        connection
            .execute(
                "UPDATE roots SET payload = ?2 WHERE key = ?1",
                rusqlite::params![key, record.to_string()],
            )
            .unwrap();
        assert_bound_root_refused(&fixture, "cannot be proven to be the same volume");
    }

    #[test]
    fn bound_root_still_refuses_a_replaced_directory_or_a_split_volume() {
        type Rewrite = fn(&mut BoundDirectoryIdentity);
        let cases: [(&str, Rewrite, Rewrite); 6] = [
            ("root inode", |_| {}, |v| v.inode += 1),
            ("parent inode", |v| v.inode += 1, |_| {}),
            ("root owner", |_| {}, |v| v.uid += 1),
            ("parent owner", |v| v.uid += 1, |_| {}),
            ("root path", |_| {}, |v| v.canonical_path.push("moved")),
            ("only the parent moved volume", |v| v.device += 4, |_| {}),
        ];
        for (name, rewrite_parent, rewrite_root) in cases {
            let fixture = bound_root_fixture();
            rewrite_bound_identities(&fixture, rewrite_parent, rewrite_root);
            let error = fixture
                .broker
                .validate_bound_repository_worktree_root()
                .unwrap_err()
                .to_string();
            assert!(error.contains("identity changed"), "{name}: {error}");
        }
    }

    fn create_repository_uuid_temporary(common_dir: &Path) -> (PathBuf, String) {
        let uuid = "f47ac10b-58cc-4372-a567-0e02b2c3d479".to_owned();
        let temporary =
            common_dir.join(".aethyme-repository-uuid.0123456789abcdef0123456789abcdef.tmp");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .unwrap();
        file.write_all(format!("AETHYME-REPO-UUID-V1\n{uuid}\n").as_bytes())
            .unwrap();
        file.sync_all().unwrap();
        (temporary, uuid)
    }

    fn replace_root_with_empty_directory(root: &Path) -> PathBuf {
        let moved = root.with_file_name("worktrees-replaced");
        std::fs::rename(root, &moved).unwrap();
        create_private_directory(root);
        moved
    }

    fn assert_reserved_and_unregistered(fixture: &mut FreshRootFixture) {
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
        let plan = fixture
            .broker
            .fresh_worktree_root_recovery_plan()
            .expect("read-only recovery plan after interrupted apply");
        assert_ne!(
            plan.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExactTargetRow
        );
    }

    fn exact_marker_without_target_row(fixture: &mut FreshRootFixture) -> FreshRootRecoveryPlan {
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint(&plan.digest, |checkpoint, _| {
                if checkpoint
                    == FreshRootRecoveryApplyCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord
                {
                    Err("injected interruption after marker durability".into())
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert!(error.to_string().contains("before registry record"));
        let partial = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            partial.root_inventory.state,
            FreshRootRecoveryPathState::ExactMarker
        );
        assert_eq!(
            partial.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        partial
    }

    #[test]
    fn root_inventory_accepts_only_missing_empty_and_exact_marker_prefixes() {
        let temporary = tempfile::tempdir().unwrap();
        let temporary_root = canonical_temp_root(&temporary);
        let repository = temporary_root.join("repository");
        create_private_directory(&repository);
        let root = temporary_root.join("reserved-root");
        let expected_marker = marker(&repository);

        assert_eq!(
            fresh_root_recovery_inventory(&root, &expected_marker)
                .unwrap()
                .state,
            FreshRootRecoveryPathState::Missing
        );
        create_private_directory(&root);
        assert_eq!(
            fresh_root_recovery_inventory(&root, &expected_marker)
                .unwrap()
                .state,
            FreshRootRecoveryPathState::Empty
        );
        std::fs::write(
            root.join(crate::broker::WORKTREE_ROOT_MARKER),
            fresh_root_recovery_marker_bytes(&expected_marker).unwrap(),
        )
        .unwrap();
        assert_eq!(
            fresh_root_recovery_inventory(&root, &expected_marker)
                .unwrap()
                .state,
            FreshRootRecoveryPathState::ExactMarker
        );
        std::fs::write(
            root.join(crate::broker::WORKTREE_ROOT_MARKER),
            b"same owner fields, different bytes",
        )
        .unwrap();
        assert!(fresh_root_recovery_inventory(&root, &expected_marker).is_err());
    }

    #[test]
    fn cargo_inventory_accepts_only_empty_or_exact_writer_bytes() {
        let temporary = tempfile::tempdir().unwrap();
        let temporary_root = canonical_temp_root(&temporary);
        let repository = temporary_root.join("repository");
        create_private_directory(&repository);
        let root = temporary_root.join("reserved-root");
        create_private_directory(&root);
        let expected_marker = marker(&repository);
        std::fs::write(
            root.join(crate::broker::WORKTREE_ROOT_MARKER),
            fresh_root_recovery_marker_bytes(&expected_marker).unwrap(),
        )
        .unwrap();
        let cargo = root.join(".cargo");
        create_private_directory(&cargo);

        assert_eq!(
            fresh_root_recovery_inventory(&root, &expected_marker)
                .unwrap()
                .cargo
                .unwrap()
                .state,
            FreshRootRecoveryCargoState::EmptyDirectory
        );
        let config = cargo.join("config.toml");
        std::fs::write(&config, crate::broker::WORKTREE_CARGO_CONFIG.as_bytes()).unwrap();
        assert_eq!(
            fresh_root_recovery_inventory(&root, &expected_marker)
                .unwrap()
                .cargo
                .unwrap()
                .state,
            FreshRootRecoveryCargoState::ExactConfig
        );
        let temporary_config = cargo.join(".config.123.456.tmp");
        std::fs::rename(&config, &temporary_config).unwrap();
        assert_eq!(
            fresh_root_recovery_inventory(&root, &expected_marker)
                .unwrap()
                .cargo
                .unwrap()
                .state,
            FreshRootRecoveryCargoState::ExactWriterTemporary {
                name: ".config.123.456.tmp".into()
            }
        );
        let noncanonical_temporary = cargo.join(".config.0123.456.tmp");
        std::fs::rename(&temporary_config, &noncanonical_temporary).unwrap();
        assert!(fresh_root_recovery_inventory(&root, &expected_marker).is_err());
        std::fs::rename(&noncanonical_temporary, &temporary_config).unwrap();
        std::fs::write(&config, crate::broker::WORKTREE_CARGO_CONFIG.as_bytes()).unwrap();
        assert!(fresh_root_recovery_inventory(&root, &expected_marker).is_err());
        std::fs::remove_file(&config).unwrap();
        std::fs::write(&temporary_config, b"arbitrary cargo configuration").unwrap();
        assert!(fresh_root_recovery_inventory(&root, &expected_marker).is_err());
    }

    fn write_atomic_cargo_temporary(directory: &Path, bytes: &[u8], mode: u32) -> PathBuf {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;

        let mut temporary = tempfile::Builder::new()
            .prefix(".config.toml-")
            .tempfile_in(directory)
            .unwrap();
        temporary.write_all(bytes).unwrap();
        temporary.as_file().sync_all().unwrap();
        std::fs::set_permissions(temporary.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        let (_, path) = temporary.keep().unwrap();
        path
    }

    #[test]
    fn recovery_directory_object_identity_survives_only_membership_changes() {
        use crate::worktree_registry::RecoveryArtifactIdentity;

        let before = RecoveryArtifactIdentity {
            device: 1,
            inode: 2,
            owner: 3,
            mode: 0o700,
            links: 3,
            bytes: 96,
        };
        let after = RecoveryArtifactIdentity {
            links: 4,
            bytes: 128,
            ..before.clone()
        };
        assert!(same_recovery_directory_object(&before, &after));
        for replaced in [
            RecoveryArtifactIdentity {
                device: 4,
                ..after.clone()
            },
            RecoveryArtifactIdentity {
                inode: 4,
                ..after.clone()
            },
            RecoveryArtifactIdentity {
                owner: 4,
                ..after.clone()
            },
            RecoveryArtifactIdentity {
                mode: 0o777,
                ..after.clone()
            },
        ] {
            assert!(!same_recovery_directory_object(&before, &replaced));
        }
    }

    #[test]
    fn cargo_inventory_recovers_only_exact_atomic_publication_prefixes() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let expected_bytes = crate::broker::WORKTREE_CARGO_CONFIG.as_bytes();
        let owner = tempfile::tempdir().unwrap();
        let owner_root = canonical_temp_root(&owner);
        let root = owner_root.join("root");
        create_private_directory(&root);
        let cargo = root.join(".cargo");
        create_private_directory(&cargo);
        let root_identity = bound_directory_identity(&root).unwrap();

        let temporary = write_atomic_cargo_temporary(&cargo, expected_bytes, 0o600);
        let temporary_name = temporary.file_name().unwrap().to_str().unwrap().to_owned();
        let before_link = fresh_root_recovery_cargo_inventory(&cargo).unwrap();
        assert_eq!(
            before_link.state,
            FreshRootRecoveryCargoState::ExactAtomicTemporary {
                name: temporary_name.clone()
            }
        );
        assert_eq!(before_link.file_identity.as_ref().unwrap().links, 1);
        assert_eq!(before_link.file_identity.as_ref().unwrap().mode, 0o600);
        normalize_fresh_root_recovery_cargo(&root, &root_identity, &before_link).unwrap();
        let after_link_recovery = fresh_root_recovery_cargo_inventory(&cargo).unwrap();
        assert_eq!(
            after_link_recovery.state,
            FreshRootRecoveryCargoState::ExactConfig
        );
        assert_eq!(after_link_recovery.file_identity.as_ref().unwrap().links, 1);
        assert_eq!(
            std::fs::read(cargo.join("config.toml")).unwrap(),
            expected_bytes
        );
        assert_eq!(std::fs::read_dir(&cargo).unwrap().count(), 1);

        // Config-only is an idempotent recovery prefix and still syncs the
        // directory before binding is finalized.
        normalize_fresh_root_recovery_cargo(&root, &root_identity, &after_link_recovery).unwrap();

        let paired_root = owner_root.join("paired-root");
        create_private_directory(&paired_root);
        let paired_cargo = paired_root.join(".cargo");
        create_private_directory(&paired_cargo);
        let paired_root_identity = bound_directory_identity(&paired_root).unwrap();
        let paired_temporary = write_atomic_cargo_temporary(&paired_cargo, expected_bytes, 0o600);
        let paired_name = paired_temporary
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        std::fs::hard_link(&paired_temporary, paired_cargo.join("config.toml")).unwrap();
        let after_link = fresh_root_recovery_cargo_inventory(&paired_cargo).unwrap();
        assert_eq!(
            after_link.state,
            FreshRootRecoveryCargoState::ExactAtomicConfigAndTemporary { name: paired_name }
        );
        assert_eq!(after_link.file_identity.as_ref().unwrap().links, 2);
        assert_eq!(
            std::fs::symlink_metadata(paired_cargo.join("config.toml"))
                .unwrap()
                .ino(),
            std::fs::symlink_metadata(&paired_temporary).unwrap().ino()
        );
        normalize_fresh_root_recovery_cargo(&paired_root, &paired_root_identity, &after_link)
            .unwrap();
        let normalized_pair = fresh_root_recovery_cargo_inventory(&paired_cargo).unwrap();
        assert_eq!(
            normalized_pair.state,
            FreshRootRecoveryCargoState::ExactConfig
        );
        assert_eq!(normalized_pair.file_identity.as_ref().unwrap().links, 1);
        assert_eq!(std::fs::read_dir(&paired_cargo).unwrap().count(), 1);

        let legacy_root = owner_root.join("legacy-root");
        create_private_directory(&legacy_root);
        let legacy_cargo = legacy_root.join(".cargo");
        create_private_directory(&legacy_cargo);
        let legacy_root_identity = bound_directory_identity(&legacy_root).unwrap();
        let legacy_temporary = legacy_cargo.join(".config.123.456.tmp");
        std::fs::write(&legacy_temporary, expected_bytes).unwrap();
        std::fs::set_permissions(&legacy_temporary, std::fs::Permissions::from_mode(0o644))
            .unwrap();
        let legacy_prefix = fresh_root_recovery_cargo_inventory(&legacy_cargo).unwrap();
        assert_eq!(
            legacy_prefix.state,
            FreshRootRecoveryCargoState::ExactWriterTemporary {
                name: ".config.123.456.tmp".into()
            }
        );
        normalize_fresh_root_recovery_cargo(&legacy_root, &legacy_root_identity, &legacy_prefix)
            .unwrap();
        assert_eq!(
            fresh_root_recovery_cargo_inventory(&legacy_cargo)
                .unwrap()
                .state,
            FreshRootRecoveryCargoState::ExactConfig
        );
        assert!(!legacy_temporary.exists());

        let legacy_pair_root = owner_root.join("legacy-pair-root");
        create_private_directory(&legacy_pair_root);
        let legacy_pair_cargo = legacy_pair_root.join(".cargo");
        create_private_directory(&legacy_pair_cargo);
        let legacy_pair_root_identity = bound_directory_identity(&legacy_pair_root).unwrap();
        let legacy_pair_temporary = legacy_pair_cargo.join(".config.123.456.tmp");
        std::fs::write(&legacy_pair_temporary, expected_bytes).unwrap();
        std::fs::set_permissions(
            &legacy_pair_temporary,
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        std::fs::hard_link(
            &legacy_pair_temporary,
            legacy_pair_cargo.join("config.toml"),
        )
        .unwrap();
        let legacy_pair_prefix = fresh_root_recovery_cargo_inventory(&legacy_pair_cargo).unwrap();
        assert_eq!(
            legacy_pair_prefix.state,
            FreshRootRecoveryCargoState::ExactWriterConfigAndTemporary {
                name: ".config.123.456.tmp".into()
            }
        );
        normalize_fresh_root_recovery_cargo(
            &legacy_pair_root,
            &legacy_pair_root_identity,
            &legacy_pair_prefix,
        )
        .unwrap();
        assert_eq!(
            fresh_root_recovery_cargo_inventory(&legacy_pair_cargo)
                .unwrap()
                .state,
            FreshRootRecoveryCargoState::ExactConfig
        );

        let drift_root = owner_root.join("drift-root");
        create_private_directory(&drift_root);
        let drift_cargo = drift_root.join(".cargo");
        create_private_directory(&drift_cargo);
        let drift_root_identity = bound_directory_identity(&drift_root).unwrap();
        let drift_temporary = write_atomic_cargo_temporary(&drift_cargo, expected_bytes, 0o600);
        let reviewed = fresh_root_recovery_cargo_inventory(&drift_cargo).unwrap();
        std::fs::write(&drift_temporary, b"partial config").unwrap();
        assert!(
            normalize_fresh_root_recovery_cargo(&drift_root, &drift_root_identity, &reviewed)
                .is_err()
        );
        assert!(!drift_cargo.join("config.toml").exists());

        let invalid_root = owner_root.join("invalid-root");
        create_private_directory(&invalid_root);
        let invalid_cargo = invalid_root.join(".cargo");
        create_private_directory(&invalid_cargo);
        let wrong_mode = write_atomic_cargo_temporary(&invalid_cargo, expected_bytes, 0o640);
        assert!(fresh_root_recovery_cargo_inventory(&invalid_cargo).is_err());
        std::fs::remove_file(wrong_mode).unwrap();
        let wrong_suffix = invalid_cargo.join(".config.toml-not-random");
        std::fs::write(&wrong_suffix, expected_bytes).unwrap();
        std::fs::set_permissions(&wrong_suffix, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(fresh_root_recovery_cargo_inventory(&invalid_cargo).is_err());
        std::fs::remove_file(wrong_suffix).unwrap();

        let mismatch_temporary =
            write_atomic_cargo_temporary(&invalid_cargo, expected_bytes, 0o600);
        let mismatch_config = invalid_cargo.join("config.toml");
        std::fs::write(&mismatch_config, expected_bytes).unwrap();
        std::fs::set_permissions(&mismatch_config, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(fresh_root_recovery_cargo_inventory(&invalid_cargo).is_err());
        std::fs::remove_file(mismatch_config).unwrap();
        std::fs::remove_file(mismatch_temporary).unwrap();

        let partial_temporary =
            write_atomic_cargo_temporary(&invalid_cargo, b"partial config", 0o600);
        assert!(fresh_root_recovery_cargo_inventory(&invalid_cargo).is_err());
        std::fs::remove_file(partial_temporary).unwrap();

        let multiple_first = write_atomic_cargo_temporary(&invalid_cargo, expected_bytes, 0o600);
        let multiple_second = write_atomic_cargo_temporary(&invalid_cargo, expected_bytes, 0o600);
        assert!(fresh_root_recovery_cargo_inventory(&invalid_cargo).is_err());
        std::fs::remove_file(multiple_first).unwrap();
        std::fs::remove_file(multiple_second).unwrap();

        let linked_temporary = write_atomic_cargo_temporary(&invalid_cargo, expected_bytes, 0o600);
        let linked_config = invalid_cargo.join("config.toml");
        std::fs::hard_link(&linked_temporary, &linked_config).unwrap();
        let out_of_directory_link = owner_root.join("cargo-config-extra-link");
        std::fs::hard_link(&linked_temporary, &out_of_directory_link).unwrap();
        assert!(fresh_root_recovery_cargo_inventory(&invalid_cargo).is_err());
        std::fs::remove_file(out_of_directory_link).unwrap();
        std::fs::remove_file(linked_config).unwrap();
        std::fs::remove_file(linked_temporary).unwrap();
    }

    #[test]
    fn recovery_apply_rejects_wrong_digest_without_creating_the_reserved_root() {
        let mut fixture = fresh_root_fixture(false);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert!(plan.can_apply);
        assert!(
            fixture
                .broker
                .apply_fresh_worktree_root_recovery(&"0".repeat(64))
                .is_err()
        );
        assert!(!fixture.root.exists());
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }

    #[test]
    fn explicit_recovery_open_is_the_only_open_that_accepts_marker_prefixes() {
        let fixture = fresh_root_fixture(false);
        let original_plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let repository_root = fixture.reservation.identity.repository_root.clone();
        let common_dir = fixture.reservation.identity.git_common_dir.clone();
        let options = fixture
            ._storage
            .options()
            .with_worktree_root(fixture.root.clone());
        drop(fixture.broker);

        let (temporary, uuid) = create_repository_uuid_temporary(&common_dir);
        let marker = common_dir.join("aethyme-repository-uuid");
        let expected_marker = format!("AETHYME-REPO-UUID-V1\n{uuid}\n");
        let graph_fence =
            common_dir.join(aethyme_graph_storage::write_guard::BROKER_MANAGED_GRAPH_MARKER);
        std::fs::remove_file(&graph_fence).unwrap();

        assert!(Broker::open_with_options(&repository_root, options.clone()).is_err());
        assert!(!graph_fence.exists());
        assert!(BrokerStore::open_snapshot_in_repo(&repository_root).is_err());
        assert!(!marker.exists());
        assert_eq!(
            std::fs::read(&temporary).unwrap(),
            expected_marker.as_bytes()
        );

        let mut broker = Broker::open_for_explicit_worktree_root_recovery_with_options(
            &repository_root,
            options,
        )
        .unwrap();
        let recovery_plan = broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(recovery_plan.digest, original_plan.digest);
        assert!(
            broker
                .apply_fresh_worktree_root_recovery(&"0".repeat(64))
                .is_err()
        );
        assert!(!marker.exists());
        assert_eq!(
            std::fs::read(&temporary).unwrap(),
            expected_marker.as_bytes()
        );
        assert!(!fixture.root.exists());

        broker
            .apply_fresh_worktree_root_recovery(&recovery_plan.digest)
            .unwrap();
        assert_eq!(std::fs::read(&marker).unwrap(), expected_marker.as_bytes());
        assert!(!temporary.exists());
        assert!(fixture.root.is_dir());
        assert_eq!(
            broker.store().repository_worktree_binding().unwrap().state,
            RepositoryWorktreeBindingState::Bound
        );
    }

    /// Every root state whose plan is not applicable is refused with the
    /// plan's own reason, before the root or the registry is written.
    #[test]
    fn a_full_registry_refuses_each_reserved_root_state_with_the_plans_reason() {
        for (root_exists, marked) in [(false, false), (true, false), (false, true)] {
            let mut fixture = fresh_root_fixture(root_exists);
            if marked {
                exact_marker_without_target_row(&mut fixture);
            } else {
                drop(
                    crate::worktree_registry::admit(
                        &fixture.host_operation_database,
                        &fixture.root,
                    )
                    .unwrap(),
                );
            }
            let registry_path =
                crate::worktree_registry::registry_path(&fixture.host_operation_database).unwrap();
            let mut connection = rusqlite::Connection::open(&registry_path).unwrap();
            let transaction = connection.transaction().unwrap();
            for index in 0..crate::worktree_registry::MAX_RECORDS {
                transaction
                    .execute(
                        "INSERT INTO roots(key, payload) VALUES(?1, ?2)",
                        rusqlite::params![format!("fixture-{index}"), "{}"],
                    )
                    .unwrap();
            }
            transaction.commit().unwrap();
            let on_disk = |root: &Path| {
                std::fs::read_dir(root).ok().map(|entries| {
                    let mut names: Vec<_> =
                        entries.map(|entry| entry.unwrap().file_name()).collect();
                    names.sort();
                    names
                })
            };
            let before = on_disk(&fixture.root);
            assert_eq!(before.is_some(), root_exists || marked);

            let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
            assert!(!plan.can_apply);
            assert_eq!(
                plan.registry.row_count,
                Some(crate::worktree_registry::MAX_RECORDS)
            );
            let refusal = plan.refusal.clone().unwrap();
            assert!(
                refusal.starts_with("worktree registry is full"),
                "{refusal}"
            );
            let error = fixture
                .broker
                .apply_fresh_worktree_root_recovery(&plan.digest)
                .unwrap_err();
            let BrokerOpError::WorktreeRootUnavailable { reason, .. } = error else {
                panic!("expected the plan's refusal, got {error:?}");
            };
            assert_eq!(reason, refusal, "root_exists={root_exists} marked={marked}");

            assert_eq!(on_disk(&fixture.root), before);
            let count: usize = rusqlite::Connection::open(&registry_path)
                .unwrap()
                .query_row("SELECT count(*) FROM roots", [], |row| row.get(0))
                .unwrap();
            assert_eq!(count, crate::worktree_registry::MAX_RECORDS);
            assert_eq!(
                fixture
                    .broker
                    .store()
                    .repository_worktree_binding()
                    .unwrap()
                    .state,
                RepositoryWorktreeBindingState::FreshReserved
            );
        }
    }

    #[test]
    fn recovery_marker_is_synced_before_registry_row_and_retry_completes_binding() {
        let mut fixture = fresh_root_fixture(false);
        let first_plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let events = std::cell::RefCell::new(Vec::new());
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint_and_sync_and_marker_file(
                &first_plan.digest,
                |checkpoint, _| {
                    if checkpoint
                        == FreshRootRecoveryApplyCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord
                    {
                        events.borrow_mut().push("before-registry-record");
                        Err("injected interruption after marker directory sync".into())
                    } else {
                        Ok(())
                    }
                },
                |path, expected| {
                    if path == fixture.root.as_path() {
                        events.borrow_mut().push("marker-root-sync");
                    }
                    sync_bound_directory(path, expected)
                },
                |root, marker, expected_root, expected_file| {
                    events.borrow_mut().push("marker-file-sync");
                    sync_fresh_root_recovery_marker_file(
                        root,
                        marker,
                        expected_root,
                        expected_file,
                    )
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("before registry record"));
        assert_eq!(
            *events.borrow(),
            vec![
                "marker-file-sync",
                "marker-root-sync",
                "before-registry-record"
            ]
        );
        let partial_plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            partial_plan.root_inventory.state,
            FreshRootRecoveryPathState::ExactMarker
        );
        assert_eq!(
            partial_plan.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        assert_reserved_and_unregistered(&mut fixture);

        fixture
            .broker
            .apply_fresh_worktree_root_recovery(&partial_plan.digest)
            .unwrap();
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::Bound
        );
    }

    #[test]
    fn recovery_syncs_existing_empty_root_parent_before_registry_initialization() {
        let mut fixture = fresh_root_fixture(true);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(plan.root_inventory.state, FreshRootRecoveryPathState::Empty);
        let events = std::cell::RefCell::new(Vec::new());
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint_and_sync(
                &plan.digest,
                |checkpoint, _| {
                    if checkpoint == FreshRootRecoveryApplyCheckpoint::BeforeRegistryInitialization
                    {
                        events.borrow_mut().push("before-registry-initialization");
                    }
                    if checkpoint
                        == FreshRootRecoveryApplyCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord
                    {
                        events.borrow_mut().push("before-registry-record");
                        Err("injected interruption after marker directory sync".into())
                    } else {
                        Ok(())
                    }
                },
                |path, expected| {
                    if path == fixture.root.parent().unwrap() {
                        events.borrow_mut().push("parent-sync");
                    } else if path == fixture.root.as_path() {
                        events.borrow_mut().push("marker-root-sync");
                    }
                    sync_bound_directory(path, expected)
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("before registry record"));
        assert_eq!(
            *events.borrow(),
            vec![
                "parent-sync",
                "before-registry-initialization",
                "marker-root-sync",
                "before-registry-record"
            ]
        );
        let partial_plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            partial_plan.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        assert_reserved_and_unregistered(&mut fixture);
    }

    #[test]
    fn recovery_parent_sync_failure_on_existing_empty_root_leaves_no_target_row() {
        let mut fixture = fresh_root_fixture(true);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint_and_sync(
                &plan.digest,
                |_, _| Ok(()),
                |path, expected| {
                    if path == fixture.root.parent().unwrap() {
                        Err("injected parent directory sync failure".into())
                    } else {
                        sync_bound_directory(path, expected)
                    }
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("reviewed recovery root parent"));
        let after = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            after.root_inventory.state,
            FreshRootRecoveryPathState::Empty
        );
        assert_eq!(
            after.registry.state,
            crate::worktree_registry::FreshRootRegistryState::MissingDatabase
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }

    #[test]
    fn recovery_marker_directory_sync_failure_leaves_no_target_row() {
        let mut fixture = fresh_root_fixture(false);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint_and_sync(
                &plan.digest,
                |_, _| Ok(()),
                |path, expected| {
                    if path == fixture.root.as_path() {
                        Err("injected marker directory sync failure".into())
                    } else {
                        sync_bound_directory(path, expected)
                    }
                },
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("durably sync recovery marker namespace")
        );
        let partial_plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            partial_plan.root_inventory.state,
            FreshRootRecoveryPathState::ExactMarker
        );
        assert_eq!(
            partial_plan.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        assert_reserved_and_unregistered(&mut fixture);
    }

    #[test]
    fn exact_marker_retry_syncs_marker_file_before_root_directory_and_registry_row() {
        let mut fixture = fresh_root_fixture(false);
        let plan = exact_marker_without_target_row(&mut fixture);
        let events = std::cell::RefCell::new(Vec::new());
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint_and_sync_and_marker_file(
                &plan.digest,
                |checkpoint, _| {
                    if checkpoint
                        == FreshRootRecoveryApplyCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord
                    {
                        events.borrow_mut().push("before-registry-record");
                        Err("injected interruption after marker directory sync".into())
                    } else {
                        Ok(())
                    }
                },
                |path, expected| {
                    if path == fixture.root.as_path() {
                        events.borrow_mut().push("root-directory-sync");
                    }
                    sync_bound_directory(path, expected)
                },
                |root, marker, expected_root, expected_file| {
                    events.borrow_mut().push("marker-file-sync");
                    sync_fresh_root_recovery_marker_file(
                        root,
                        marker,
                        expected_root,
                        expected_file,
                    )
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("before registry record"));
        assert_eq!(
            *events.borrow(),
            vec![
                "marker-file-sync",
                "root-directory-sync",
                "before-registry-record"
            ]
        );
        let retry_plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            retry_plan.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        fixture
            .broker
            .apply_fresh_worktree_root_recovery(&retry_plan.digest)
            .unwrap();
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::Bound
        );
    }

    #[test]
    fn exact_marker_file_sync_failure_leaves_no_target_row() {
        let mut fixture = fresh_root_fixture(false);
        let plan = exact_marker_without_target_row(&mut fixture);
        let events = std::cell::RefCell::new(Vec::new());
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint_and_sync_and_marker_file(
                &plan.digest,
                |checkpoint, _| {
                    if checkpoint
                        == FreshRootRecoveryApplyCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord
                    {
                        events.borrow_mut().push("before-registry-record");
                        Err("checkpoint ran despite marker file sync failure".into())
                    } else {
                        Ok(())
                    }
                },
                |path, expected| {
                    if path == fixture.root.as_path() {
                        events.borrow_mut().push("root-directory-sync");
                    }
                    sync_bound_directory(path, expected)
                },
                |_, _, _, _| {
                    events.borrow_mut().push("marker-file-sync");
                    Err("injected marker file sync failure".into())
                },
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("durably sync recovery marker file")
        );
        assert_eq!(*events.borrow(), vec!["marker-file-sync"]);
        let after = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            after.root_inventory.state,
            FreshRootRecoveryPathState::ExactMarker
        );
        assert_eq!(
            after.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }

    #[test]
    fn exact_marker_replacement_after_plan_is_refused_even_with_same_bytes() {
        let mut fixture = fresh_root_fixture(false);
        let plan = exact_marker_without_target_row(&mut fixture);
        let marker_path = fixture.root.join(WORKTREE_ROOT_MARKER);
        let previous_marker = fixture.root.with_file_name("previous-marker");
        let marker_bytes = std::fs::read(&marker_path).unwrap();
        std::fs::rename(&marker_path, &previous_marker).unwrap();
        std::fs::write(&marker_path, marker_bytes).unwrap();

        let after_replacement = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            after_replacement.root_inventory.state,
            FreshRootRecoveryPathState::ExactMarker
        );
        assert_ne!(
            after_replacement.root_inventory.marker_identity,
            plan.root_inventory.marker_identity
        );
        assert!(
            fixture
                .broker
                .apply_fresh_worktree_root_recovery(&plan.digest)
                .is_err()
        );
        assert_eq!(
            after_replacement.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }

    #[test]
    fn durable_registry_row_before_binding_is_an_exact_retryable_prefix() {
        let mut fixture = fresh_root_fixture(false);
        let first_plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint(
                &first_plan.digest,
                |checkpoint, _| {
                    if checkpoint
                        == FreshRootRecoveryApplyCheckpoint::RegistryRowDurablyRecordedBeforeBinding
                    {
                        Err("injected interruption after registry durability".into())
                    } else {
                        Ok(())
                    }
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("before binding"));
        let partial_plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            partial_plan.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExactTargetRow
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
        fixture
            .broker
            .apply_fresh_worktree_root_recovery(&partial_plan.digest)
            .unwrap();
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::Bound
        );
    }

    #[test]
    fn recovery_apply_refuses_replacement_of_reviewed_empty_root_after_registry_initialization() {
        let mut fixture = fresh_root_fixture(true);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint(&plan.digest, |checkpoint, path| {
                if checkpoint
                    == FreshRootRecoveryApplyCheckpoint::AfterRegistryInitializationBeforeMarker
                {
                    replace_root_with_empty_directory(path);
                }
                Ok(())
            })
            .unwrap_err();
        assert!(error.to_string().contains("identity"));
        assert!(!fixture.root.join(WORKTREE_ROOT_MARKER).exists());
        let after = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            after.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        assert_eq!(
            after.root_inventory.state,
            FreshRootRecoveryPathState::Empty
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }

    #[test]
    fn recovery_apply_refuses_replacement_of_created_missing_root_before_admission() {
        let mut fixture = fresh_root_fixture(false);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint(&plan.digest, |checkpoint, path| {
                if checkpoint == FreshRootRecoveryApplyCheckpoint::BeforeRegistryInitialization {
                    replace_root_with_empty_directory(path);
                }
                Ok(())
            })
            .unwrap_err();
        assert!(error.to_string().contains("identity"));
        assert!(!fixture.root.join(WORKTREE_ROOT_MARKER).exists());
        let after = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            after.registry.state,
            crate::worktree_registry::FreshRootRegistryState::MissingDatabase
        );
        assert_eq!(
            after.root_inventory.state,
            FreshRootRecoveryPathState::Empty
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }

    #[test]
    fn recovery_apply_refuses_replacement_after_marker_sync_before_registry_row() {
        let mut fixture = fresh_root_fixture(true);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let mut moved_root = None;
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint(&plan.digest, |checkpoint, path| {
                if checkpoint
                    == FreshRootRecoveryApplyCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord
                {
                    moved_root = Some(replace_root_with_empty_directory(path));
                }
                Ok(())
            })
            .unwrap_err();
        assert!(error.to_string().contains("identity"));
        let moved_root = moved_root.unwrap();
        assert!(moved_root.join(WORKTREE_ROOT_MARKER).is_file());
        assert!(!fixture.root.join(WORKTREE_ROOT_MARKER).exists());
        assert_reserved_and_unregistered(&mut fixture);
    }

    #[test]
    fn recovery_apply_preserves_durable_exact_row_when_root_changes_before_binding() {
        let mut fixture = fresh_root_fixture(false);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let mut moved_root = None;
        let mut recorded_payload = None;
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint(&plan.digest, |checkpoint, path| {
                if checkpoint
                    == FreshRootRecoveryApplyCheckpoint::RegistryRowDurablyRecordedBeforeBinding
                {
                    let registry_path =
                        crate::worktree_registry::registry_path(&fixture.host_operation_database)
                            .unwrap();
                    recorded_payload = Some(
                        rusqlite::Connection::open(registry_path)
                            .unwrap()
                            .query_row("SELECT payload FROM roots", [], |row| {
                                row.get::<_, String>(0)
                            })
                            .unwrap(),
                    );
                    moved_root = Some(replace_root_with_empty_directory(path));
                }
                Ok(())
            })
            .unwrap_err();
        assert!(error.to_string().contains("identity"));
        assert!(moved_root.unwrap().join(WORKTREE_ROOT_MARKER).is_file());
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
        let registry_path =
            crate::worktree_registry::registry_path(&fixture.host_operation_database).unwrap();
        let persisted_payload: String = rusqlite::Connection::open(registry_path)
            .unwrap()
            .query_row("SELECT payload FROM roots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(Some(persisted_payload), recorded_payload);
    }

    #[test]
    fn recovery_apply_refuses_parent_replacement_before_binding_and_preserves_row() {
        let mut fixture = fresh_root_fixture(true);
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        let mut recorded_payload = None;
        let mut root_identity_before_replacement = None;
        let error = fixture
            .broker
            .apply_fresh_worktree_root_recovery_with_checkpoint(&plan.digest, |checkpoint, path| {
                if checkpoint
                    == FreshRootRecoveryApplyCheckpoint::RegistryRowDurablyRecordedBeforeBinding
                {
                    root_identity_before_replacement =
                        Some(bound_directory_identity(path).unwrap());
                    let registry_path =
                        crate::worktree_registry::registry_path(&fixture.host_operation_database)
                            .unwrap();
                    recorded_payload = Some(
                        rusqlite::Connection::open(registry_path)
                            .unwrap()
                            .query_row("SELECT payload FROM roots", [], |row| {
                                row.get::<_, String>(0)
                            })
                            .unwrap(),
                    );

                    let parent = path.parent().unwrap().to_path_buf();
                    let previous_parent = parent.with_file_name("managed-roots-replaced");
                    std::fs::rename(&parent, &previous_parent).unwrap();
                    create_private_directory(&parent);
                    std::fs::rename(previous_parent.join("worktrees"), path).unwrap();
                    assert_eq!(
                        bound_directory_identity(path).unwrap(),
                        root_identity_before_replacement.clone().unwrap()
                    );
                }
                Ok(())
            })
            .unwrap_err();
        assert!(error.to_string().contains("parent changed before binding"));
        assert_eq!(
            Some(bound_directory_identity(&fixture.root).unwrap()),
            root_identity_before_replacement
        );
        assert!(fixture.root.join(WORKTREE_ROOT_MARKER).is_file());
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
        let registry_path =
            crate::worktree_registry::registry_path(&fixture.host_operation_database).unwrap();
        let persisted_payload: String = rusqlite::Connection::open(registry_path)
            .unwrap()
            .query_row("SELECT payload FROM roots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(Some(persisted_payload), recorded_payload);
    }

    #[test]
    fn normal_fresh_writer_syncs_marker_before_record_and_pins_created_inode() {
        let mut fixture = fresh_root_fixture(false);
        let events = std::cell::RefCell::new(Vec::new());
        let error = fixture
            .broker
            .finish_fresh_worktree_root_with_checkpoint_and_sync(
                &fixture.reservation.clone(),
                &fixture.expected_parent,
                |checkpoint, _| {
                    if checkpoint
                        == FreshRootPublicationCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord
                    {
                        events.borrow_mut().push("before-registry-record");
                        Err("injected interruption after marker directory sync".into())
                    } else {
                        Ok(())
                    }
                },
                |path, expected| {
                    if path == fixture.root.as_path() {
                        events.borrow_mut().push("marker-root-sync");
                    }
                    sync_bound_directory(path, expected)
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("before registry record"));
        assert_eq!(
            *events.borrow(),
            vec!["marker-root-sync", "before-registry-record"]
        );
        assert!(fixture.root.join(WORKTREE_ROOT_MARKER).is_file());
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            plan.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }

    #[test]
    fn normal_fresh_writer_marker_directory_sync_failure_leaves_no_target_row() {
        let mut fixture = fresh_root_fixture(false);
        let error = fixture
            .broker
            .finish_fresh_worktree_root_with_checkpoint_and_sync(
                &fixture.reservation.clone(),
                &fixture.expected_parent,
                |_, _| Ok(()),
                |path, expected| {
                    if path == fixture.root.as_path() {
                        Err("injected marker directory sync failure".into())
                    } else {
                        sync_bound_directory(path, expected)
                    }
                },
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("durably sync worktree-root marker namespace")
        );
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            plan.root_inventory.state,
            FreshRootRecoveryPathState::ExactMarker
        );
        assert_eq!(
            plan.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }

    #[test]
    fn normal_fresh_writer_refuses_replacement_after_marker_sync_before_record() {
        let mut fixture = fresh_root_fixture(false);
        let mut moved_root = None;
        let error = fixture
            .broker
            .finish_fresh_worktree_root_with_checkpoint(
                &fixture.reservation.clone(),
                &fixture.expected_parent,
                |checkpoint, path| {
                    if checkpoint
                        == FreshRootPublicationCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord
                    {
                        moved_root = Some(replace_root_with_empty_directory(path));
                    }
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("identity"));
        assert!(moved_root.unwrap().join(WORKTREE_ROOT_MARKER).is_file());
        assert!(!fixture.root.join(WORKTREE_ROOT_MARKER).exists());
        let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
        assert_eq!(
            plan.registry.state,
            crate::worktree_registry::FreshRootRegistryState::ExistingNoTargetRow
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }

    #[test]
    fn normal_fresh_writer_refuses_replacement_after_row_before_build_defaults() {
        let mut fixture = fresh_root_fixture(false);
        let mut moved_root = None;
        let mut recorded_payload = None;
        let error = fixture
            .broker
            .finish_fresh_worktree_root_with_checkpoint(
                &fixture.reservation.clone(),
                &fixture.expected_parent,
                |checkpoint, path| {
                    if checkpoint == FreshRootPublicationCheckpoint::RegistryRowDurablyRecorded {
                        let registry_path = crate::worktree_registry::registry_path(
                            &fixture.host_operation_database,
                        )
                        .unwrap();
                        recorded_payload = Some(
                            rusqlite::Connection::open(registry_path)
                                .unwrap()
                                .query_row("SELECT payload FROM roots", [], |row| {
                                    row.get::<_, String>(0)
                                })
                                .unwrap(),
                        );
                        moved_root = Some(replace_root_with_empty_directory(path));
                    }
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("identity"));
        let moved_root = moved_root.unwrap();
        assert!(moved_root.join(WORKTREE_ROOT_MARKER).is_file());
        assert_eq!(std::fs::read_dir(&fixture.root).unwrap().count(), 0);
        let registry_path =
            crate::worktree_registry::registry_path(&fixture.host_operation_database).unwrap();
        let persisted_payload: String = rusqlite::Connection::open(registry_path)
            .unwrap()
            .query_row("SELECT payload FROM roots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(Some(persisted_payload), recorded_payload);
        assert_eq!(
            fixture
                .broker
                .store()
                .repository_worktree_binding()
                .unwrap()
                .state,
            RepositoryWorktreeBindingState::FreshReserved
        );
    }
}

#[cfg(all(test, unix))]
mod unbound_preparation_cache_open_tests {
    use crate::store::repository_binding::{
        RepositoryWorktreeBindingOrigin, RepositoryWorktreeBindingState,
    };
    use std::path::Path;
    use std::process::Command;

    fn git(repository: &Path, arguments: &[&str]) {
        let mut command = Command::new("git");
        command.arg("-C").arg(repository).args(arguments);
        for (name, _) in
            std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("GIT_"))
        {
            command.env_remove(name);
        }
        let output = command.output().expect("run isolated Git fixture command");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            arguments,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn repository_fixture() -> tempfile::TempDir {
        let repository = tempfile::tempdir().unwrap();
        git(
            repository.path(),
            &["init", "-q", "-b", "main", "--template="],
        );
        git(
            repository.path(),
            &[
                "-c",
                "user.name=Aethyme Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-qm",
                "fixture",
            ],
        );
        repository
    }

    #[test]
    fn fresh_unbound_open_initializes_explicit_cache_without_binding_or_creating_worktree_root() {
        let repository = repository_fixture();
        let storage = crate::test_storage::TestStorage::new();

        let broker = storage.open(repository.path()).unwrap();
        let binding = broker.store_ref().repository_worktree_binding().unwrap();
        assert_eq!(binding.state, RepositoryWorktreeBindingState::FreshUnbound);
        assert_eq!(binding.origin, Some(RepositoryWorktreeBindingOrigin::Fresh));
        assert!(!storage.worktree_root().exists());
        assert!(!repository.path().join(".aethyme/worktrees").exists());
        assert!(
            broker
                .storage_context()
                .preparation_cache_root()
                .unwrap()
                .unwrap()
                .is_dir()
        );
        assert!(
            std::fs::read_dir(storage.root().join("preparation-cache"))
                .unwrap()
                .next()
                .is_some(),
            "fresh-unbound open must write initialization artifacts in the selected cache root"
        );
    }

    #[test]
    fn legacy_unbound_open_leaves_explicit_cache_uninitialized_and_creates_no_root() {
        let repository = repository_fixture();
        let database = repository.path().join(".aethyme/broker.db");
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute_batch(include_str!("../../tests/fixtures/v028-schema52.sql"))
            .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let cache_root = storage.root().join("preparation-cache");

        let broker = storage.open(repository.path()).unwrap();
        let binding = broker.store_ref().repository_worktree_binding().unwrap();
        assert_eq!(binding.state, RepositoryWorktreeBindingState::LegacyUnbound);
        assert_eq!(
            binding.origin,
            Some(RepositoryWorktreeBindingOrigin::Legacy)
        );
        assert!(
            std::fs::read_dir(&cache_root).unwrap().next().is_none(),
            "legacy-unbound open must leave the explicitly selected cache root untouched"
        );
        assert!(!storage.worktree_root().exists());
        assert!(!repository.path().join(".aethyme/worktrees").exists());
    }
}

#[cfg(test)]
mod explicit_path_absence_tests {
    use super::path_is_explicitly_absent;

    #[test]
    fn absence_requires_metadata_to_report_not_found() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing");
        assert!(path_is_explicitly_absent(&missing));

        let present = root.path().join("present");
        std::fs::write(&present, b"present").unwrap();
        assert!(!path_is_explicitly_absent(&present));

        #[cfg(unix)]
        {
            let non_directory_ancestor = present.join("child");
            assert!(!path_is_explicitly_absent(&non_directory_ancestor));
        }
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_is_not_treated_as_absent() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let dangling = root.path().join("dangling");
        symlink(root.path().join("missing-target"), &dangling).unwrap();

        assert!(!path_is_explicitly_absent(&dangling));
    }
}

#[cfg(all(test, unix))]
mod worktree_root_digest_tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn non_utf8_paths_are_refused_by_both_binding_digest_encoders() {
        let non_utf8_root = PathBuf::from(OsString::from_vec(vec![
            b'/', b'r', b'e', b'p', b'o', b'/', 0xff,
        ]));
        let identity = crate::store::repository_binding::RepositoryRootIdentity {
            repository_root: non_utf8_root.clone(),
            git_common_dir: non_utf8_root.join(".git"),
            repository_key: "repo-key".to_owned(),
            broker_db_path: non_utf8_root.join(".aethyme/broker.db"),
            bootstrap_nonce: "a1".repeat(32),
        };

        let fresh_error = fresh_root_reservation_digest(
            &identity,
            &non_utf8_root.join(".aethyme/worktrees"),
            crate::store::repository_binding::RepositoryWorktreeRootLayout::KeyedContainer,
            WorktreeRootSource::RepositoryFallback,
            r#"{"device":1,"inode":2}"#,
        )
        .unwrap_err();
        assert!(matches!(
            fresh_error,
            BrokerOpError::WorktreeRootUnavailable { reason, .. }
                if reason.contains("cannot encode root reservation identity")
        ));

        let git_common_dir = non_utf8_root.join(".git");
        let broker_db_path = non_utf8_root.join(".aethyme/broker.db");
        let worktree_root = non_utf8_root.join(".aethyme/worktrees");
        let legacy_result =
            legacy_worktree_root_binding_digest(LegacyWorktreeRootBindingDigestInput {
                repository_root: &non_utf8_root,
                git_common_dir: &git_common_dir,
                repository_key: "repo-key",
                broker_db_path: &broker_db_path,
                worktree_root: &worktree_root,
                layout: "keyed_container",
                source: WorktreeRootSource::RepositoryFallback,
                parent_identity: r#"{"device":1,"inode":2}"#,
                worktree_identity: r#"{"device":1,"inode":3}"#,
            });
        assert!(legacy_result.is_err());
    }

    #[test]
    fn utf8_digest_encoders_preserve_legacy_canonical_bytes() {
        let identity = crate::store::repository_binding::RepositoryRootIdentity {
            repository_root: PathBuf::from("/repo"),
            git_common_dir: PathBuf::from("/repo/.git"),
            repository_key: "repo-key".to_owned(),
            broker_db_path: PathBuf::from("/repo/.aethyme/broker.db"),
            bootstrap_nonce: "a1".repeat(32),
        };
        let root = PathBuf::from("/repo/.aethyme/worktrees");
        let layout = crate::store::repository_binding::RepositoryWorktreeRootLayout::KeyedContainer;
        let source = WorktreeRootSource::RepositoryFallback;
        let parent_identity = r#"{"device":1,"inode":2}"#;
        let worktree_identity = r#"{"device":1,"inode":3}"#;

        let expected_fresh_bytes = serde_json::to_vec(&serde_json::json!({
            "repository_root": identity.repository_root,
            "git_common_dir": identity.git_common_dir,
            "repository_key": identity.repository_key,
            "broker_db_path": identity.broker_db_path,
            "bootstrap_nonce": identity.bootstrap_nonce,
            "worktree_root": root,
            "layout": format!("{layout:?}"),
            "source": source,
            "parent_identity": parent_identity,
        }))
        .unwrap();
        let fresh_digest =
            fresh_root_reservation_digest(&identity, &root, layout, source, parent_identity)
                .unwrap();
        assert_eq!(fresh_digest, hex_digest(&expected_fresh_bytes));

        let expected_legacy_bytes = serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "repository_root": identity.repository_root,
            "git_common_dir": identity.git_common_dir,
            "repository_key": identity.repository_key,
            "broker_db_path": identity.broker_db_path,
            "worktree_root": root,
            "layout": "keyed_container",
            "source": source,
            "parent_identity": parent_identity,
            "worktree_identity": worktree_identity,
        }))
        .unwrap();
        let legacy_digest =
            legacy_worktree_root_binding_digest(LegacyWorktreeRootBindingDigestInput {
                repository_root: &identity.repository_root,
                git_common_dir: &identity.git_common_dir,
                repository_key: &identity.repository_key,
                broker_db_path: &identity.broker_db_path,
                worktree_root: &root,
                layout: "keyed_container",
                source,
                parent_identity,
                worktree_identity,
            })
            .unwrap();
        assert_eq!(legacy_digest, hex_digest(&expected_legacy_bytes));
    }
}

#[cfg(test)]
mod worktree_root_candidate_tests {
    use super::*;

    fn plan(source: WorktreeRootSource, unavailable: Option<&str>) -> WorktreeRootPlan {
        WorktreeRootPlan {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_root: PathBuf::from("/repo"),
            repository_key: "repo-key".into(),
            preferred_root: Some(PathBuf::from("/external/repo-key")),
            preferred_source: Some(source),
            root_container: None,
            legacy_fallback_root: PathBuf::from("/repo/.aethyme/worktrees"),
            preferred_outside_repository: true,
            host_state_fallback_root: Some(PathBuf::from("/host/worktrees/repo-key")),
            preferred_unavailable_reason: unavailable.map(str::to_string),
            storage_context_refusal: None,
        }
    }

    #[test]
    fn configured_and_host_state_roots_follow_the_session_fallback_order() {
        let configured = plan(WorktreeRootSource::RepositoryConfig, None);
        assert_eq!(
            worktree_root_candidates_for(&configured),
            vec![
                (
                    PathBuf::from("/external/repo-key"),
                    WorktreeRootSource::RepositoryConfig,
                ),
                (
                    PathBuf::from("/host/worktrees/repo-key"),
                    WorktreeRootSource::HostState,
                ),
                (
                    PathBuf::from("/repo/.aethyme/worktrees"),
                    WorktreeRootSource::RepositoryFallback,
                ),
            ]
        );

        let unavailable = plan(WorktreeRootSource::RepositoryConfig, Some("low space"));
        assert_eq!(
            worktree_root_candidates_for(&unavailable),
            vec![
                (
                    PathBuf::from("/host/worktrees/repo-key"),
                    WorktreeRootSource::HostState,
                ),
                (
                    PathBuf::from("/repo/.aethyme/worktrees"),
                    WorktreeRootSource::RepositoryFallback,
                ),
            ]
        );

        let host = plan(WorktreeRootSource::HostState, None);
        assert_eq!(
            worktree_root_candidates_for(&host),
            vec![
                (
                    PathBuf::from("/external/repo-key"),
                    WorktreeRootSource::HostState,
                ),
                (
                    PathBuf::from("/repo/.aethyme/worktrees"),
                    WorktreeRootSource::RepositoryFallback,
                ),
            ]
        );
    }

    #[test]
    fn an_unmounted_strict_override_fails_before_creating_its_path() {
        let temp = tempfile::tempdir().unwrap();
        let repository = temp.path().join("repo");
        std::fs::create_dir(&repository).unwrap();
        let missing = temp.path().join("Volumes/Gone/worktrees/repo-key");
        let plan = plan_worktree_root_for(&repository, None, Some(&missing));

        assert_eq!(
            worktree_root_candidates_for(&plan),
            vec![(missing.clone(), WorktreeRootSource::LibraryOverride)]
        );
        let result = prepare_worktree_root_directory(
            &repository,
            &missing,
            WorktreeRootSource::LibraryOverride,
            true,
            None,
            |_| Some("volume /Volumes/Gone is not mounted".into()),
            |_| None,
        );

        assert!(result.unwrap_err().contains("not mounted"));
        assert!(!missing.exists());
    }

    #[test]
    fn a_configured_root_below_its_existing_floor_is_not_created() {
        let temp = tempfile::tempdir().unwrap();
        let repository = temp.path().join("repo");
        let base = temp.path().join("external");
        std::fs::create_dir_all(&repository).unwrap();
        std::fs::create_dir_all(&base).unwrap();
        let missing = base.join("repo-key");

        let result = prepare_worktree_root_directory(
            &repository,
            &missing,
            WorktreeRootSource::RepositoryConfig,
            true,
            Some(1024),
            |_| None,
            |_| Some(512),
        );

        let reason = result.unwrap_err();
        assert!(reason.contains("worktrees.min_free_bytes"), "{reason}");
        assert!(!missing.exists());
    }

    #[test]
    fn a_non_directory_ancestor_is_refused_before_creating_the_missing_suffix() {
        let temp = tempfile::tempdir().unwrap();
        let repository = temp.path().join("repo");
        let blocker = temp.path().join("external/blocker");
        std::fs::create_dir_all(&repository).unwrap();
        std::fs::create_dir_all(blocker.parent().unwrap()).unwrap();
        std::fs::write(&blocker, "not a directory").unwrap();
        let missing = blocker.join("new/worktree-root");

        let result = prepare_worktree_root_directory(
            &repository,
            &missing,
            WorktreeRootSource::LibraryOverride,
            true,
            None,
            |_| None,
            |_| None,
        );

        assert!(result.unwrap_err().contains("is not a directory"));
        assert!(!blocker.join("new").exists());
        assert!(!missing.exists());
    }

    #[test]
    fn unresolved_parent_traversal_is_refused_before_creating_any_path() {
        let temp = tempfile::tempdir().unwrap();
        let repository = temp.path().join("base/repo");
        std::fs::create_dir_all(&repository).unwrap();
        let missing = temp.path().join("missing");
        // If create_dir_all followed this path, it would create `missing`,
        // walk back to the temp root, then create `new-root` inside the repo.
        let path = temp.path().join("missing/../base/repo/new-root");

        let result = prepare_worktree_root_directory(
            &repository,
            &path,
            WorktreeRootSource::LibraryOverride,
            true,
            None,
            |_| None,
            |_| None,
        );

        let reason = result.unwrap_err();
        assert!(reason.contains("ambiguous path resolution"), "{reason}");
        assert!(!missing.exists());
        assert!(!repository.join("new-root").exists());
    }

    #[test]
    fn every_placement_keeps_a_recovery_reserve_before_creating_storage() {
        let temp = tempfile::tempdir().unwrap();
        let repository = temp.path().join("repo");
        std::fs::create_dir_all(&repository).unwrap();
        for (source, path, require_external) in [
            (
                WorktreeRootSource::RepositoryConfig,
                temp.path().join("configured-root"),
                true,
            ),
            (
                WorktreeRootSource::EnvironmentOverride,
                temp.path().join("env-root"),
                true,
            ),
            (
                WorktreeRootSource::LibraryOverride,
                temp.path().join("library-root"),
                true,
            ),
            (
                WorktreeRootSource::HostState,
                temp.path().join("host-root"),
                true,
            ),
            (
                WorktreeRootSource::RepositoryFallback,
                repository.join(".aethyme/worktrees"),
                false,
            ),
        ] {
            let minimum = if source == WorktreeRootSource::RepositoryConfig {
                1024
            } else {
                crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES
            };
            let result = prepare_worktree_root_directory(
                &repository,
                &path,
                source,
                require_external,
                Some(1024),
                |_| None,
                |_| Some(minimum - 1),
            );
            assert!(result.is_err(), "{source:?} ignored its reserve");
            assert!(!path.exists(), "{source:?} wrote before admission");
            let admitted = prepare_worktree_root_directory(
                &repository,
                &path,
                source,
                require_external,
                Some(1024),
                |_| None,
                |_| Some(minimum),
            )
            .unwrap();
            assert_eq!(admitted, path.canonicalize().unwrap());
        }
    }

    #[test]
    fn unknown_volume_headroom_cannot_authorize_new_checkout_storage() {
        let temp = tempfile::tempdir().unwrap();
        let repository = temp.path().join("repo");
        std::fs::create_dir_all(&repository).unwrap();
        let root = temp.path().join("unknown-root");
        let result = prepare_worktree_root_directory(
            &repository,
            &root,
            WorktreeRootSource::LibraryOverride,
            true,
            None,
            |_| None,
            |_| None,
        );
        assert!(result.unwrap_err().contains("cannot inspect free space"));
        assert!(!root.exists());
    }

    #[test]
    fn a_configured_floor_cannot_disable_an_overrides_default_reserve() {
        assert_eq!(
            worktree_storage_minimum(WorktreeRootSource::RepositoryConfig, Some(0)),
            0
        );
        for source in [
            WorktreeRootSource::EnvironmentOverride,
            WorktreeRootSource::LibraryOverride,
            WorktreeRootSource::HostState,
            WorktreeRootSource::RepositoryFallback,
        ] {
            assert_eq!(
                worktree_storage_minimum(source, Some(0)),
                crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES
            );
        }
    }

    #[test]
    fn explicit_roots_never_receive_an_implicit_fallback() {
        for source in [
            WorktreeRootSource::EnvironmentOverride,
            WorktreeRootSource::LibraryOverride,
        ] {
            assert_eq!(
                worktree_root_candidates_for(&plan(source, None)),
                vec![(PathBuf::from("/external/repo-key"), source)]
            );
        }
    }
}

#[cfg(test)]
mod artifact_sweep_namespace_tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn cache_root_recheck_reuses_pin_and_rejects_changed_ownership() {
        use crate::preparation::rotation_debt;
        use std::os::unix::fs::symlink;

        for change in ["marker", "lock", "extra", "child", "root", "symlink"] {
            let temporary = tempfile::tempdir().unwrap();
            let parent = temporary.path().canonicalize().unwrap();
            let root = parent.join("cache");
            std::fs::create_dir(&root).unwrap();
            let resource_db = parent.join("host-resources.db");
            std::fs::File::create(&resource_db).unwrap();
            let (_, identity, _, handle) = capture_preparation_cache_root(&root).unwrap();
            let initialized = rotation_debt::initialize_preparation_cache_root(
                &root,
                &identity,
                &handle,
                &resource_db,
                || Ok(false),
            )
            .unwrap();
            let (_, identity, state, handle) = capture_preparation_cache_root(&root).unwrap();

            // The old per-mutation sequence walked the whole path four times.
            let before = rotation_debt::root_path_walk_count();
            rotation_debt::validate_preparation_cache_root_handle(&root, &handle, &identity)
                .unwrap();
            rotation_debt::capture_preparation_cache_root(&root).unwrap();
            assert_eq!(rotation_debt::root_path_walk_count() - before, 4);
            let validate = || {
                validate_captured_preparation_cache_root(
                    &root,
                    &identity,
                    &state,
                    Some(&resource_db),
                    &handle,
                )
            };
            let before = rotation_debt::root_path_walk_count();
            validate().unwrap();
            assert_eq!(rotation_debt::root_path_walk_count() - before, 2);

            match change {
                "marker" => {
                    std::fs::write(root.join(".aethyme-preparation-cache-root-v2"), b"{}").unwrap()
                }
                "lock" => std::fs::write(
                    root.join(".aethyme-preparation-cache-root.lock"),
                    b"changed",
                )
                .unwrap(),
                "extra" => std::fs::write(root.join("unowned"), b"preserve").unwrap(),
                "child" => {
                    let child =
                        root.join(format!(".aethyme-preparation-cache-{}", initialized.nonce));
                    std::fs::rename(&child, parent.join("old-child")).unwrap();
                    std::fs::create_dir(&child).unwrap();
                }
                "root" | "symlink" => {
                    let detached = parent.join("detached");
                    std::fs::rename(&root, &detached).unwrap();
                    if change == "root" {
                        std::fs::create_dir(&root).unwrap();
                    } else {
                        symlink(&detached, &root).unwrap();
                    }
                }
                _ => unreachable!(),
            }
            assert!(
                validate().is_err(),
                "must detect {change} after successful validation"
            );
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn worktree_volume_cache_capture_requires_owned_real_marker_bound_roots() {
        use std::os::unix::fs::symlink;

        let temporary = tempfile::tempdir().unwrap();
        let placement_root = temporary.path().join("external/repository-key");
        std::fs::create_dir_all(&placement_root).unwrap();
        let placement_root = placement_root.canonicalize().unwrap();
        let repository_root = temporary.path().join("repository");
        std::fs::create_dir(&repository_root).unwrap();
        let marker = WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: "repository-key".into(),
            repository_root: repository_root.canonicalize().unwrap(),
        };
        std::fs::write(
            placement_root.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
        let host_state = temporary.path().join("host-state");
        std::fs::create_dir(&host_state).unwrap();
        let resource_db = host_state.join("host-resources.db");
        std::fs::File::create(&resource_db).unwrap();
        let resource_db = resource_db.canonicalize().unwrap();

        assert!(
            capture_worktree_volume_preparation_cache_root(&placement_root, &marker, &resource_db,)
                .unwrap()
                .is_none(),
            "an absent child is ordinary absence"
        );

        let cache_root = placement_root.join(WORKTREE_VOLUME_PREPARATION_CACHE_ROOT);
        std::fs::create_dir(&cache_root).unwrap();
        assert!(
            capture_worktree_volume_preparation_cache_root(&placement_root, &marker, &resource_db,)
                .is_err(),
            "an existing but uninitialized child is not adopted"
        );
        std::fs::remove_dir(&cache_root).unwrap();

        let placement_identity =
            crate::preparation::rotation_debt::DirectoryIdentity::capture(&placement_root)
                .unwrap()
                .encode()
                .unwrap();
        crate::preparation::rotation_debt::ensure_preparation_cache_root_child(
            &placement_root,
            WORKTREE_VOLUME_PREPARATION_CACHE_ROOT,
            &placement_identity,
        )
        .unwrap();
        let canonical = cache_root.canonicalize().unwrap();
        let cache_root_capture =
            crate::preparation::rotation_debt::capture_preparation_cache_root(&cache_root).unwrap();
        crate::preparation::rotation_debt::initialize_preparation_cache_root(
            &canonical,
            &cache_root_capture.identity,
            &cache_root_capture.directory,
            &resource_db,
            || Ok(false),
        )
        .unwrap();
        let binding =
            capture_worktree_volume_preparation_cache_root(&placement_root, &marker, &resource_db)
                .unwrap()
                .unwrap();
        binding.validate().unwrap();
        assert_eq!(
            binding
                .root_guard
                .as_ref()
                .unwrap()
                .placement_root
                .as_ref()
                .unwrap()
                .path,
            placement_root
        );

        let mut wrong_marker = marker.clone();
        wrong_marker.repository_key = "different-repository".into();
        assert!(
            capture_worktree_volume_preparation_cache_root(
                &placement_root,
                &wrong_marker,
                &resource_db,
            )
            .is_err()
        );

        let displaced = placement_root.join("displaced-cache");
        std::fs::rename(&cache_root, &displaced).unwrap();
        symlink(&displaced, &cache_root).unwrap();
        assert!(
            binding.validate().is_err(),
            "replacement by symlink is refused"
        );
        assert!(
            capture_worktree_volume_preparation_cache_root(&placement_root, &marker, &resource_db,)
                .is_err()
        );
    }

    #[test]
    fn namespace_matches_the_bounded_child_context_and_tracks_effective_roots() {
        let temporary = tempfile::tempdir().unwrap();
        let repository = temporary.path().join("repo");
        let host_state = temporary.path().join("state");
        let context = BrokerStorageContext {
            repository_root: Some(repository.clone()),
            git_common_dir: Some(repository.join(".git")),
            host_state_dir: Some(host_state.clone()),
            host_resource_db_path: Some(host_state.join("host-resources.db")),
            host_cache_dir: Some(temporary.path().join("cache")),
            host_operation_db_path: Some(host_state.join("operations.db")),
            worktree_root_override: Some(temporary.path().join("worktrees")),
            worktree_root_environment_override: None,
            collaboration_state_dir: Some(temporary.path().join("collaboration")),
            preparation_cache_root_override: None,
            preparation_cache_root_identity: None,
            preparation_cache_root_state: None,
            preparation_cache_root_handle: None,
            host_state_dir_is_explicit: true,
            capture_error: None,
        };

        let encoded = CapturedBrokerStorageContextV2::encode(&context).unwrap();
        let decoded = serde_json::from_str::<CapturedBrokerStorageContextV2>(&encoded)
            .unwrap()
            .into_context()
            .unwrap();
        assert_eq!(
            context.artifact_sweep_namespace().unwrap(),
            decoded.artifact_sweep_namespace().unwrap()
        );

        let mut different_cache = context.clone();
        different_cache.host_cache_dir = Some(temporary.path().join("other-cache"));
        assert_ne!(
            context.artifact_sweep_namespace().unwrap(),
            different_cache.artifact_sweep_namespace().unwrap()
        );
        assert!(
            BrokerStorageContext::default()
                .artifact_sweep_namespace()
                .is_err()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn separate_cache_root_requires_writable_init_and_uses_v4_namespace() {
        use std::os::unix::fs::MetadataExt as _;

        let temporary = tempfile::tempdir().unwrap();
        let temporary_root = temporary.path().canonicalize().unwrap();
        let root = temporary_root.as_path().join("separate-cache");
        std::fs::create_dir(&root).unwrap();
        let host_state_dir = temporary_root.as_path().join("host-state");
        std::fs::create_dir(&host_state_dir).unwrap();
        let host_resource_db_path = host_state_dir.join("host-resources.db");
        std::fs::File::create(&host_resource_db_path).unwrap();
        let host_resource_db_path = host_resource_db_path.canonicalize().unwrap();
        let (canonical, root_identity, state, handle) =
            capture_preparation_cache_root(&root).unwrap();
        let uninitialized = BrokerStorageContext {
            repository_root: Some(temporary_root.as_path().join("repo")),
            git_common_dir: Some(temporary_root.as_path().join("repo/.git")),
            host_state_dir: Some(host_state_dir.clone()),
            host_resource_db_path: Some(host_resource_db_path.clone()),
            preparation_cache_root_override: Some(canonical.clone()),
            preparation_cache_root_identity: Some(root_identity.clone()),
            preparation_cache_root_state: Some(state),
            preparation_cache_root_handle: Some(handle.clone()),
            ..BrokerStorageContext::default()
        };
        assert!(uninitialized.preparation_cache_root_binding().is_err());
        assert!(CapturedBrokerStorageContextV4::encode(&uninitialized).is_err());
        assert!(CapturedBrokerStorageContextV2::encode(&uninitialized).is_err());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);

        let initialized = crate::preparation::rotation_debt::initialize_preparation_cache_root(
            &canonical,
            &root_identity,
            &handle,
            &host_resource_db_path,
            || Ok(false),
        )
        .unwrap();
        let (canonical, root_identity, state, handle) =
            capture_preparation_cache_root(&root).unwrap();
        let mut marked = uninitialized.clone();
        marked.preparation_cache_root_override = Some(canonical.clone());
        marked.preparation_cache_root_identity = Some(root_identity);
        marked.preparation_cache_root_state = Some(state);
        marked.preparation_cache_root_handle = Some(handle);
        let binding = marked.preparation_cache_root_binding().unwrap().unwrap();
        assert_eq!(
            binding.instance_nonce.as_deref(),
            Some(initialized.nonce.as_str())
        );
        assert_eq!(
            binding.path,
            canonical.join(format!(".aethyme-preparation-cache-{}", initialized.nonce))
        );

        let encoded = CapturedBrokerStorageContextV4::encode(&marked).unwrap();
        let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(
            value.get("version").and_then(serde_json::Value::as_u64),
            Some(u64::from(BROKER_OPEN_STORAGE_CONTEXT_V4_VERSION))
        );
        let decoded = serde_json::from_str::<CapturedBrokerStorageContextV4>(&encoded)
            .unwrap()
            .into_context()
            .unwrap();
        let decoded_binding = decoded.preparation_cache_root_binding().unwrap().unwrap();
        assert_eq!(decoded_binding.path, binding.path);
        assert_eq!(decoded_binding.identity, binding.identity);
        assert_eq!(decoded_binding.instance_nonce, binding.instance_nonce);
        decoded_binding.validate().unwrap();
        let decoded_guard = decoded_binding.root_guard.as_ref().unwrap();
        let expected_guard = binding.root_guard.as_ref().unwrap();
        assert_eq!(decoded_guard.root_path, expected_guard.root_path);
        assert_eq!(decoded_guard.root_identity, expected_guard.root_identity);
        assert_eq!(
            decoded_guard.captured_resource_db_path,
            expected_guard.captured_resource_db_path
        );
        let decoded_handle_metadata = decoded_guard.root_handle.metadata().unwrap();
        let expected_handle_metadata = expected_guard.root_handle.metadata().unwrap();
        assert_eq!(
            (decoded_handle_metadata.dev(), decoded_handle_metadata.ino()),
            (
                expected_handle_metadata.dev(),
                expected_handle_metadata.ino()
            )
        );
        assert_eq!(
            decoded.artifact_sweep_namespace().unwrap(),
            marked.artifact_sweep_namespace().unwrap()
        );

        let other_state = temporary_root.as_path().join("other-host-state");
        std::fs::create_dir(&other_state).unwrap();
        let other_db = other_state.join("host-resources.db");
        std::fs::File::create(&other_db).unwrap();
        let other_db = other_db.canonicalize().unwrap();
        let cache_entry = binding.path.join("entry");
        std::fs::create_dir(&cache_entry).unwrap();
        let cache_sentinel = cache_entry.join("payload");
        std::fs::write(&cache_sentinel, b"retain this cache").unwrap();
        let marker_path = canonical.join(".aethyme-preparation-cache-root-v2");
        let marker_before = std::fs::read(&marker_path).unwrap();

        assert!(
            crate::preparation::rotation_debt::initialize_preparation_cache_root(
                &canonical,
                marked.preparation_cache_root_identity.as_deref().unwrap(),
                marked.preparation_cache_root_handle.as_deref().unwrap(),
                &other_db,
                || panic!("a mismatched coordinator must be rejected before debt lookup"),
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&marker_path).unwrap(), marker_before);
        assert_eq!(
            std::fs::read(&cache_sentinel).unwrap(),
            b"retain this cache"
        );

        let mut forged = value.clone();
        forged["preparation_cache_coordinator_db_path"] =
            serde_json::Value::from(other_db.to_string_lossy().into_owned());
        assert!(
            serde_json::from_value::<CapturedBrokerStorageContextV4>(forged)
                .unwrap()
                .into_context()
                .is_err(),
            "a V4 payload cannot rebind a cache root to another coordinator"
        );

        let host_state_alias = temporary_root.as_path().join("host-state-alias");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&host_state_dir, &host_state_alias).unwrap();
        let mut alias_context = marked.clone();
        alias_context.host_state_dir = Some(host_state_alias.clone());
        alias_context.host_resource_db_path = Some(host_state_alias.join("host-resources.db"));
        let alias_payload = CapturedBrokerStorageContextV4::encode(&alias_context).unwrap();
        let alias_decoded = serde_json::from_str::<CapturedBrokerStorageContextV4>(&alias_payload)
            .unwrap()
            .into_context()
            .unwrap();
        assert_eq!(
            alias_decoded
                .preparation_cache_root_binding()
                .unwrap()
                .unwrap()
                .path,
            binding.path,
            "canonical aliases of the bound coordinator DB retain the same cache binding"
        );

        let mut changed_marker: serde_json::Value = serde_json::from_slice(&marker_before).unwrap();
        changed_marker["coordinator_db_path"] =
            serde_json::Value::from(other_db.to_string_lossy().into_owned());
        std::fs::write(&marker_path, serde_json::to_vec(&changed_marker).unwrap()).unwrap();
        assert!(binding.validate().is_err());
        let sweep = crate::storage::sweep_preparation_cache_for_roots_with_binding(
            &temporary_root.as_path().join("repo"),
            &[temporary_root.as_path().join("worktrees")],
            &binding,
            &host_resource_db_path,
            std::time::Instant::now() + Duration::from_secs(1),
        );
        assert!(
            !sweep.complete,
            "marker changes make cache cleanup incomplete"
        );
        assert_eq!(
            std::fs::read(&cache_sentinel).unwrap(),
            b"retain this cache"
        );
        std::fs::write(&marker_path, &marker_before).unwrap();

        let mut legacy = marked.clone();
        legacy.preparation_cache_root_override = None;
        legacy.preparation_cache_root_identity = None;
        legacy.preparation_cache_root_state = None;
        legacy.preparation_cache_root_handle = None;
        assert_ne!(
            marked.artifact_sweep_namespace().unwrap(),
            legacy.artifact_sweep_namespace().unwrap()
        );

        let old_root = temporary_root.as_path().join("moved-cache");
        std::fs::rename(&canonical, &old_root).unwrap();
        std::fs::create_dir(&canonical).unwrap();
        assert!(marked.preparation_cache_root_binding().is_err());
        assert!(CapturedBrokerStorageContextV4::encode(&marked).is_err());
        assert!(
            old_root
                .join(format!(".aethyme-preparation-cache-{}", initialized.nonce))
                .is_dir()
        );
        assert_eq!(std::fs::read_dir(&canonical).unwrap().count(), 0);
    }

    #[test]
    fn default_artifact_context_keeps_the_legacy_v2_payload_and_digest() {
        let context = BrokerStorageContext {
            repository_root: Some(PathBuf::from("/repo")),
            git_common_dir: Some(PathBuf::from("/repo/.git")),
            host_state_dir: Some(PathBuf::from("/state")),
            host_resource_db_path: Some(PathBuf::from("/state/host-resources.db")),
            host_cache_dir: Some(PathBuf::from("/cache")),
            host_operation_db_path: Some(PathBuf::from("/state/operations.db")),
            worktree_root_override: Some(PathBuf::from("/worktrees")),
            worktree_root_environment_override: None,
            collaboration_state_dir: Some(PathBuf::from("/collaboration")),
            preparation_cache_root_override: None,
            preparation_cache_root_identity: None,
            preparation_cache_root_state: None,
            preparation_cache_root_handle: None,
            host_state_dir_is_explicit: true,
            capture_error: None,
        };
        assert_eq!(
            CapturedBrokerStorageContextV2::encode(&context).unwrap(),
            r#"{"version":2,"repository_root":"/repo","git_common_dir":"/repo/.git","host_state_dir":"/state","host_resource_db_path":"/state/host-resources.db","host_cache_dir":"/cache","host_operation_db_path":"/state/operations.db","worktree_root_override":"/worktrees","worktree_root_environment_override":null,"collaboration_state_dir":"/collaboration","host_state_dir_is_explicit":true}"#
        );
        assert_eq!(
            context.artifact_sweep_namespace().unwrap(),
            "9020ef2f465ead9b87ebab4d29e42afe260cc3cd0cf1f5f23ec38678b983acc6"
        );
    }

    #[test]
    fn separate_cache_root_rejects_relative_and_missing_paths() {
        let relative = PathBuf::from("relative-cache-root");
        let context = BrokerStorageContext::capture(
            BrokerOpenOptions::default().with_preparation_cache_root(relative),
        );
        assert!(context.ensure_valid().is_err());
        let temporary = tempfile::tempdir().unwrap();
        let missing = temporary.path().join("not-created");
        let context = BrokerStorageContext::capture(
            BrokerOpenOptions::default().with_preparation_cache_root(missing.clone()),
        );
        assert!(context.ensure_valid().is_err());
        assert!(
            !missing.exists(),
            "capture must not create the override root"
        );
    }
}

#[cfg(test)]
mod graph_write_fence_tests {
    #[test]
    fn mutable_open_enrolls_graph_fence_and_snapshot_does_not() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.name", "Test"],
            vec!["config", "user.email", "test@example.com"],
            vec!["commit", "--allow-empty", "-qm", "init"],
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(&root)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&root).unwrap();
        let marker = root
            .join(".git")
            .join(aethyme_graph_storage::write_guard::BROKER_MANAGED_GRAPH_MARKER);
        assert!(marker.is_file());
        drop(broker);
        std::fs::remove_file(&marker).unwrap();
        let snapshot = super::Broker::open_snapshot(&root).unwrap();
        assert!(
            !marker.exists(),
            "read-only snapshot must not enroll a marker"
        );
        drop(snapshot);
        let _broker = storage.open(&root).unwrap();
        assert!(marker.is_file());
    }
}
