//! Repository-declared, explicit dependency preparation for broker worktrees.

use crate::{
    Broker, BrokerOpError, HostResourceCoordinator, HostResourceKind, HostResourceRequest,
    HostResourceRequirement,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::ffi::{CStr, CString};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::ffi::OsStrExt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

mod activity;
mod budget_background;
mod budget_binding;
mod budget_guard;
mod budget_types;
#[path = "preparation_cache_activity.rs"]
pub(crate) mod cache_activity;
mod cache_activity_reads;
mod cache_budget;
mod cache_downgrade;
mod cache_follow;
mod cache_keys;
#[path = "preparation_cache_measurement.rs"]
pub(crate) mod cache_measurement;
mod cache_modes;
mod cache_policy;
mod cache_reclaim;
mod cache_root;
mod cache_wait;
mod config_load;
mod config_types;
mod config_validate;
mod debt;
mod debt_probe;
mod debt_sweep;
mod directory_bytes;
mod directory_bytes_limits;
mod directory_inventory;
mod directory_stream;
mod directory_walk;
mod directory_walk_counted;
mod directory_walk_start;
mod errno;
mod errors;
mod failure_cleanup;
mod grants;
mod heartbeat;
mod identity;
mod idle_strip;
mod input_digest;
#[path = "preparation_install_cap.rs"]
pub(crate) mod install_cap;
#[path = "preparation_install_history.rs"]
mod install_history;
mod inventory_outcome;
mod inventory_records;
#[path = "preparation_lease_keeper.rs"]
mod lease_keeper;
mod leases;
mod liveness_config;
mod liveness_files;
mod liveness_read;
mod outcome_records;
#[path = "preparation_outcome_recovery.rs"]
mod outcome_recovery;
#[path = "preparation_output_share.rs"]
pub(crate) mod output_share;
mod outputs;
mod package_reclaim;
#[path = "preparation_package_store.rs"]
pub(crate) mod package_store;
mod package_store_setup;
mod prepare;
mod probe_record_reads;
mod probe_record_types;
mod probe_records;
mod quarantine;
mod reclaim;
mod record_types;
mod records;
mod recovery_advice;
mod recovery_after_error;
mod recovery_binding;
mod recovery_requests;
mod recovery_slices;
#[path = "preparation_recovery_state.rs"]
pub(crate) mod recovery_state;
mod recovery_types;
mod report_types;
mod resources;
mod root_identity;
mod rotation;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "preparation_rotation_debt.rs"]
pub(crate) mod rotation_debt;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[path = "preparation_rotation_debt_unsupported.rs"]
pub(crate) mod rotation_debt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "preparation_rotation_journal.rs"]
pub(crate) mod rotation_journal;
mod runtime_cache;
mod runtime_probes;
mod runtime_staleness;
mod scan_refusals;
mod scan_types;
mod source_digest;
mod status;
mod status_config;
mod status_errors;
mod step_environment;
mod step_outcomes;
#[path = "preparation_step_output.rs"]
pub(crate) mod step_output;
mod step_results;
#[path = "preparation_step_snapshot.rs"]
pub(crate) mod step_snapshot;
mod step_storage;
mod step_types;
mod storage_checks;
mod storage_plan;
mod storage_profile;
mod storage_required;
mod stripping;
mod validation;

use budget_background::shared_cache_budget_with_background;
#[cfg(test)]
use budget_binding::shared_cache_budget_at_with_resource_db;
#[cfg(test)]
#[cfg(test)]
use budget_binding::shared_cache_budget_at_with_resource_db_and_identity;
use budget_guard::SharedCacheBudgetRequest;
#[cfg(test)]
use budget_guard::shared_cache_budget_at_with_guard;
#[cfg(test)]
#[cfg(test)]
use budget_guard::shared_cache_budget_at_with_scan_limits;
use budget_types::SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS;
use budget_types::SHARED_CACHE_BUDGET_CHECK_OVERDUE_MS;
use budget_types::SHARED_CACHE_BUDGET_CHECKED_KEY_PREFIX;
pub(crate) use budget_types::SHARED_CACHE_MAX_CONCURRENT;
use budget_types::SHARED_CACHE_ROTATION_PROBE_BUDGET;
use budget_types::SHARED_CACHE_ROTATION_PROBE_MAX_ENTRIES;
use budget_types::SHARED_CACHE_USER_UNITS;
pub use budget_types::SharedCacheBudget;
use cache_budget::ensure_preparation_cache_root_on_worktree_volume;
use cache_budget::shared_cache_budget;
#[cfg(test)]
#[cfg(test)]
use cache_budget::shared_cache_budget_at;
use cache_downgrade::downgrade_preparation_cache;
use cache_downgrade::shared_cache_wait_notice;
use cache_follow::acquire_preparation_cache_following_holder;
#[cfg(test)]
pub(crate) use cache_keys::current_cache_key;
pub(crate) use cache_keys::current_cache_key_before;
use cache_modes::ExclusiveNeed;
pub use cache_modes::SharedCacheMode;
use cache_modes::budget_check_need;
use cache_modes::shared_cache_budget_checked_key;
pub use cache_policy::PreparationCachePolicy;
pub use cache_policy::PreparationPackageCache;
pub use cache_policy::SharedCacheRoot;
use cache_policy::serialize_shared_cache_root;
use cache_reclaim::DEAD_HOLDER_RECLAIMS_PER_PREPARATION;
use cache_reclaim::acquire_preparation_cache_once;
use cache_reclaim::reclaim_dead_cache_holders;
use cache_root::OPERATOR_ROOT_WINS;
use cache_root::prepared_output_roots;
use cache_wait::acquire_preparation_cache;
use cache_wait::is_resource_contention;
use cache_wait::shared_cache_wait_exhausted;
use config_load::config_source_error;
pub(crate) use config_load::load_config;
pub(crate) use config_load::parse_config;
use config_types::ManagedPreparationCachePlan;
use config_types::ManagedPreparationOutputPlan;
#[cfg(test)]
pub use config_types::ManagedPreparationStepStorage;
use config_types::ManagedPreparationStepStoragePlan;
use config_types::ManagedPreparationStoragePlan;
pub use config_types::ManagedPreparationStorageProfile;
pub use config_types::PreparationConfig;
pub use config_types::PreparationRestore;
pub use config_types::RuntimeProbe;
use config_validate::validate_config;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use debt::recover_rotation_debt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg(test)]
use debt::recover_rotation_debt_with_limits;
pub(crate) use debt_probe::probe_rotation_recovery;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use debt_sweep::recover_rotation_debt_for_cache_sweep_with_binding;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) use debt_sweep::recover_rotation_debt_for_cache_sweep_with_binding;
#[cfg(test)]
#[cfg(test)]
use directory_bytes::directory_bytes;
#[cfg(target_os = "linux")]
use directory_bytes::shared_cache_stat_device;
#[cfg(target_os = "macos")]
use directory_bytes::shared_cache_stat_device;
#[cfg(test)]
use directory_bytes_limits::directory_bytes_with_limits;
use directory_inventory::directory_inventory_with_budget;
#[cfg(test)]
use directory_inventory::directory_inventory_with_progress;
#[cfg(test)]
use directory_inventory::shared_cache_inventory_limit_refusal;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use directory_stream::SharedCacheDirectoryStream;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use directory_walk::SharedCacheDirectoryFrame;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use directory_walk::SharedCacheScanOpenTarget;
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[cfg(test)]
use directory_walk::directory_bytes_fd_relative_with_hook;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use directory_walk::directory_inventory_fd_relative_with_progress;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use directory_walk_counted::directory_inventory_fd_relative_walk_counted;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use directory_walk_start::SharedCacheScanConcurrency;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use directory_walk_start::SharedCacheWalkCounts;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use directory_walk_start::directory_inventory_fd_relative_walk;
#[cfg(target_os = "linux")]
use errno::shared_cache_errno_location;
#[cfg(target_os = "macos")]
use errno::shared_cache_errno_location;
pub use errors::PreparationError;
use failure_cleanup::best_effort_failed_preparation_cleanup;
use failure_cleanup::route_preparation_command_failure;
use grants::ensure_preparation_retry_allowed;
use grants::lease_released_in;
use grants::release_grant_best_effort;
use heartbeat::PreparationHeartbeat;
use heartbeat::renew_cache_for_install_slot;
use identity::release_grant;
use identity::repository_identity;
pub(crate) use identity::repository_identity_for_repo;
pub(crate) use idle_strip::IDLE_STRIP_NOTICE_HEADER;
use idle_strip::clear_idle_strip_notice;
pub(crate) use idle_strip::is_idle_strip_notice;
pub(crate) use idle_strip::mark_stripped;
pub(crate) use idle_strip::prepare_command;
use input_digest::preparation_input_digest;
use inventory_records::record_shared_cache_inventory;
use liveness_config::load_config_for_cache_liveness;
use liveness_files::check_liveness_deadline;
use liveness_files::open_liveness_file;
use liveness_files::renew_cache_lease_best_effort;
use liveness_files::same_regular_file_version;
pub(crate) use liveness_read::read_bounded_regular_file_for_liveness;
use liveness_read::resolve_runtime_executable_before;
use outputs::missing_outputs;
use outputs::missing_step_outputs;
use outputs::stripped_marker_path;
use package_store_setup::prepare_package_store;
use probe_record_types::PACKAGE_STORE_VOLUME_KEY;
pub(crate) use probe_record_types::PackageStoreVolumeRecord;
pub use probe_record_types::PreparationCacheWaitingOn;
pub(crate) use probe_record_types::SHARED_CACHE_INVENTORY_INCONCLUSIVE_ADVICE_AFTER;
use probe_record_types::SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY;
pub(crate) use probe_record_types::SharedCacheInventoryInconclusive;
use probe_record_types::UNSTABLE_RUNTIME_PROBES_KEY;
use probe_record_types::UNVERIFIED_RUNTIME_PROBES_KEY;
pub(crate) use probe_record_types::UnstableRuntimeProbes;
pub(crate) use probe_record_types::UnverifiedRuntimeProbe;
pub(crate) use probe_record_types::UnverifiedRuntimeProbes;
use quarantine::quarantine_grant_best_effort;
use quarantine::warn_preparation_cleanup_failure;
pub use record_types::PreparationCacheOutcome;
use record_types::PreparationRecord;
use record_types::PreparationStepTiming;
use records::read_record;
use records::record_path;
use records::write_record;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg(test)]
use recovery_advice::count_tree_entries_bounded;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use recovery_advice::remaining_rotation_debt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use recovery_advice::rotation_recovery_next_action;
use recovery_binding::current_cache_holder;
use recovery_binding::validate_preparation_cache_binding_for_recovery;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use recovery_slices::run_rotation_recovery_slices;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use recovery_types::RotationRecoveryIncomplete;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use recovery_types::RotationRecoveryStop;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use recovery_types::RotationRecoveryStopReason;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg(test)]
use recovery_types::SHARED_CACHE_RECOVERY_MAX_TOTAL;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use recovery_types::SHARED_CACHE_RECOVERY_REMAINING_MAX_ELAPSED;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use recovery_types::SHARED_CACHE_RECOVERY_REMAINING_MAX_ENTRIES;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg(test)]
use recovery_types::SHARED_CACHE_RECOVERY_SLICE;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use recovery_types::SharedCacheRecoveryLimits;
pub use report_types::PreparationReport;
pub use report_types::PreparationStatus;
pub use report_types::PreparationStepResult;
pub(crate) use resources::preparation_cache_exclusive_resources;
pub(crate) use resources::preparation_cache_lease_name;
#[cfg(test)]
use resources::preparation_cache_users;
use resources::preparation_resource_request;
use root_identity::ensure_preparation_cache_root_identity;
pub(crate) use root_identity::preparation_cache_root_identity_matches;
pub use rotation::SharedCacheRotation;
pub use rotation::SharedCacheRotationReason;
#[cfg(test)]
pub(crate) use rotation::preparation_cache_root;
use rotation::preparation_cache_root_binding_for_broker;
use runtime_cache::RuntimeKeys;
use runtime_cache::read_runtime_probe_cache;
use runtime_cache::unverified_runtime_nonce;
use runtime_cache::update_runtime_probe_cache;
use runtime_probes::run_runtime_probes;
use runtime_probes::runtime_identities;
use runtime_staleness::ensure_shared_package_cache_directory;
use runtime_staleness::runtime_stale_reason;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use scan_refusals::shared_cache_scan_deadline_exceeded;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use scan_refusals::shared_cache_scan_io_refusal;
use scan_refusals::shared_cache_scan_refusal;
use scan_types::FULL_TIMEOUT_KEY;
use scan_types::SHARED_CACHE_RETRY_ELAPSED;
use scan_types::SharedCacheInventory;
use scan_types::SharedCacheInventoryLimit;
use scan_types::SharedCacheScanLimits;
use scan_types::retry_scan_limits;
use source_digest::preparation_source_digest;
use source_digest::preparation_source_digest_before;
use source_digest::preparation_source_digest_with;
use status_errors::invalid_config;
#[cfg(test)]
use status_errors::invalid_status;
use status_errors::invalid_status_for;
#[cfg(test)]
#[cfg(test)]
use step_environment::preparation_step_environment;
use step_environment::preparation_step_environment_with_store;
use step_outcomes::preparation_cache_kind;
use step_outcomes::preparation_step_outcome;
use step_outcomes::preparation_step_succeeded;
use step_outcomes::warn_preparation_step_ownership;
use step_results::attach_preparation_steps;
use step_results::preparation_step_error_outcome;
use step_results::preparation_step_timings;
use step_storage::preparation_storage_with;
#[cfg(test)]
use step_storage::preparation_storage_within;
use step_storage::require_running_step_storage;
#[cfg(test)]
use step_storage::running_step_storage_with;
pub(crate) use step_types::PreparationActivity;
pub use step_types::PreparationState;
pub use step_types::PreparationStep;
use step_types::default_shared_cache_max_bytes;
use storage_checks::refuse_managed_storage_symlink_components;
use storage_checks::require_managed_storage_execution_ready;
use storage_plan::managed_preparation_storage_plan;
use storage_plan::normalized_managed_output_path;
use storage_plan::paths_overlap;
use storage_profile::validate_managed_storage_profile;
use storage_required::ensure_preparation_cache_root_binding;
use storage_required::is_storage_unavailable;
use storage_required::require_preparation_storage;
use storage_required::require_preparation_storage_with_cache_root;
pub(crate) use stripping::completed_preparation_window;
pub(crate) use stripping::stripped_since_prepared;
#[cfg(test)]
#[cfg(test)]
use validation::preparation_digest;
use validation::validate_name_and_command;
use validation::validate_relative_path;

pub const PREPARATION_CONFIG_RELPATH: &str = ".aethyme/prepare.toml";

pub const PREPARATION_SCHEMA_VERSION: u32 = 1;

pub const PREPARATION_REPORT_SCHEMA_VERSION: u32 = 2;

/// Long enough that two renewals may be lost to a locked host database. A
/// holder that died is reclaimed by its process id, not by this expiry.
const PREPARATION_LEASE_TTL_SECONDS: u64 = 120;

/// How often the preparing thread renews the cache lease and install slot.
const PREPARATION_RENEWAL_INTERVAL: Duration = Duration::from_secs(10);

/// How long releasing a preparation's lease waits out a locked database.
const PREPARATION_RELEASE_WAIT: Duration = Duration::from_secs(30);

const PREPARATION_STORAGE_CHECK_INTERVAL: Duration = Duration::from_secs(1);

const PREPARATION_CACHE_CONFIG_MAX_BYTES: u64 = 1024 * 1024;

/// How often a `prepare` waiting on the shared cache repeats its notice.
const SHARED_CACHE_WAIT_NOTICE_INTERVAL: Duration = Duration::from_secs(30);

const PREPARATION_CACHE_HASH_BUFFER_BYTES: usize = 64 * 1024;

// The scanner checks the deadline between filesystem operations. Individual
// filesystem calls are not interruptible by this cooperative time limit.
//
// The time limit is what bounds an inventory under the cache lease (the scan
// keeps constant memory per entry); the entry limit only stops a runaway tree
// and sits far above one healthy store. An inventory that stops at either limit
// with the bytes it saw still within budget is inconclusive and keeps the store
// (see `shared_cache_budget_at_with_scan_limits`); only bytes proven over budget rotate it.
// The limit used to be 100,000, below a single monorepo's pnpm and uv stores
// (about 141,000 entries in the busiest repository, measured 2026-11-14), when
// a stopped inventory still rotated the store whatever its size.
const SHARED_CACHE_SCAN_MAX_ENTRIES: usize = 2_000_000;

const SHARED_CACHE_SCAN_MAX_DEPTH: usize = 64;

const SHARED_CACHE_SCAN_MAX_ELAPSED: Duration = Duration::from_secs(30);

#[cfg(test)]
thread_local! {
    /// Preparation keys computed on this thread (each hashes every input).
    pub(crate) static SOURCE_DIGESTS_COMPUTED: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

struct PreparationCommandFailureContext<'a> {
    step: &'a str,
    state_path: &'a Path,
    record: &'a mut PreparationRecord,
    coordinator: &'a mut Option<HostResourceCoordinator>,
    grant: &'a mut Option<crate::HostResourceGrant>,
    exit_code: Option<i32>,
    write_exit_code: bool,
}

fn hash_text(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Test hook: run on the preparing thread before each step is dispatched,
/// where it stands in for the slow census and storage checks that run there
/// outside the step heartbeat.
#[cfg(test)]
mod before_step_test_hook {
    use std::cell::RefCell;

    thread_local! {
        static HOOK: RefCell<Option<Box<dyn FnMut()>>> = RefCell::new(None);
    }

    pub(super) fn set(hook: Box<dyn FnMut()>) {
        HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
    }

    pub(super) fn clear() {
        HOOK.with(|slot| slot.borrow_mut().take());
    }

    pub(super) fn run() {
        let hook = HOOK.with(|slot| slot.borrow_mut().take());
        if let Some(mut hook) = hook {
            hook();
            HOOK.with(|slot| {
                let mut slot = slot.borrow_mut();
                if slot.is_none() {
                    *slot = Some(hook);
                }
            });
        }
    }
}

#[cfg(all(test, unix))]
mod prepare_failure_tests;

#[cfg(test)]
mod tests {
    /// The idle strip's marker makes preparation read stale until a later
    /// preparation record is written.
    #[test]
    fn a_strip_after_the_last_preparation_reads_stale_until_prepared_again() {
        let root = tempfile::tempdir().unwrap();
        let record = record_path(root.path(), 9);
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        assert!(!stripped_since_prepared(root.path(), 9));
        std::fs::write(&record, "{}").unwrap();
        let set_age = |path: &Path, seconds_ago: u64| {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(
                    std::time::SystemTime::now() - std::time::Duration::from_secs(seconds_ago),
                )
                .unwrap();
        };
        set_age(&record, 60);
        mark_stripped(root.path(), 9, &["node_modules".into()]).unwrap();
        assert!(stripped_since_prepared(root.path(), 9));
        std::fs::write(&record, "{}").unwrap();
        set_age(&stripped_marker_path(root.path(), 9), 30);
        assert!(!stripped_since_prepared(root.path(), 9));
    }

    use super::*;

    const SHARED_CACHE_TEST_REPOSITORY: &str =
        "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn initialized_cache_root_binding(
        cache_root: &Path,
        resource_db_path: &Path,
    ) -> crate::broker::PreparationCacheRootBinding {
        let captured = rotation_debt::capture_preparation_cache_root(cache_root).unwrap();
        let initialized = rotation_debt::initialize_preparation_cache_root(
            cache_root,
            &captured.identity,
            &captured.directory,
            resource_db_path,
            || Ok(false),
        )
        .unwrap();
        let captured = rotation_debt::capture_preparation_cache_root(cache_root).unwrap();
        let state = match captured.state {
            rotation_debt::PreparationCacheRootCaptureState::Marked {
                coordinator_db_path,
                nonce,
                cache_root_identity: Some(cache_root_identity),
            } => crate::broker::PreparationCacheRootState::Marked {
                coordinator_db_path,
                nonce,
                cache_root_identity: Some(cache_root_identity),
            },
            other => panic!("expected an initialized cache root, got {other:?}"),
        };
        crate::broker::PreparationCacheRootBinding {
            path: cache_root.join(format!(".aethyme-preparation-cache-{}", initialized.nonce)),
            identity: Some(initialized.cache_root_identity),
            instance_nonce: Some(initialized.nonce),
            root_guard: Some(crate::broker::PreparationCacheRootGuard {
                root_path: cache_root.to_path_buf(),
                root_identity: captured.identity,
                state,
                captured_resource_db_path: resource_db_path.to_path_buf(),
                root_handle: std::sync::Arc::new(captured.directory),
                placement_root: None,
            }),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rotation_recovery_revalidates_outer_binding_before_staging_mutation() {
        use std::time::Duration;

        let tmp = tempfile::tempdir().unwrap();
        let tmp_root = tmp.path().canonicalize().unwrap();
        let outer_root = tmp_root.as_path().join("preparation-cache-root");
        let host_state = tmp_root.as_path().join("host-state");
        std::fs::create_dir(&outer_root).unwrap();
        std::fs::create_dir(&host_state).unwrap();
        let resource_db = host_state.join("host-resources.db");
        std::fs::File::create(&resource_db).unwrap();
        let resource_db = resource_db.canonicalize().unwrap();
        let binding = initialized_cache_root_binding(&outer_root, &resource_db);
        let cache_root = binding.path.clone();
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        std::fs::create_dir(&store).unwrap();
        std::fs::write(store.join("payload"), b"preserve during refusal").unwrap();

        let root_identity = rotation_debt::DirectoryIdentity::capture(&cache_root).unwrap();
        let store_identity = rotation_debt::DirectoryIdentity::capture(&store).unwrap();
        let debt = rotation_debt::RotationDebt::new(
            SHARED_CACHE_TEST_REPOSITORY,
            &rotation_debt::new_transaction_id(),
            root_identity.clone(),
            store_identity,
        )
        .unwrap();
        let payload = rotation_debt::encode(&debt).unwrap();
        let root_identity_bytes = root_identity.encode().unwrap();
        rotation_journal::publish(
            &resource_db,
            &cache_root,
            &root_identity_bytes,
            SHARED_CACHE_TEST_REPOSITORY,
            &payload,
        )
        .unwrap();
        rotation_debt::publish(&cache_root, debt.clone()).unwrap();
        let entries_before: std::collections::BTreeSet<_> = std::fs::read_dir(&cache_root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();

        let marker_path = outer_root.join(".aethyme-preparation-cache-root-v2");
        let mut validations = 0;
        let error = rotation_debt::recover_with_journal_and_root_guard(
            &cache_root,
            &resource_db,
            SHARED_CACHE_TEST_REPOSITORY,
            Instant::now() + Duration::from_secs(5),
            || {
                validations += 1;
                if validations == 2 {
                    let mut marker: serde_json::Value =
                        serde_json::from_slice(&std::fs::read(&marker_path)?).map_err(|error| {
                            std::io::Error::new(std::io::ErrorKind::InvalidData, error)
                        })?;
                    marker["coordinator_db_path"] = serde_json::Value::from(
                        tmp_root
                            .as_path()
                            .join("replacement-host-state/host-resources.db")
                            .to_string_lossy()
                            .into_owned(),
                    );
                    std::fs::write(
                        &marker_path,
                        serde_json::to_vec(&marker).map_err(|error| {
                            std::io::Error::new(std::io::ErrorKind::InvalidData, error)
                        })?,
                    )?;
                }
                binding.validate().map_err(|error| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
                })
            },
        )
        .expect_err("recovery must stop when its captured root marker changes");

        assert_eq!(validations, 2);
        assert_eq!(error.source.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(
            std::fs::read(store.join("payload")).unwrap(),
            b"preserve during refusal"
        );
        let entries_after: std::collections::BTreeSet<_> = std::fs::read_dir(&cache_root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries_after, entries_before);
        let row = rotation_journal::load_record(
            &resource_db,
            &cache_root,
            &root_identity_bytes,
            SHARED_CACHE_TEST_REPOSITORY,
        )
        .unwrap()
        .expect("the pending journal row remains available for recovery");
        assert!(row.fresh_store_identity.is_none());
        assert!(
            rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
                .unwrap()
                .is_some()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn preparation_writer_refuses_a_changed_cache_root_marker_before_measuring() {
        let tmp = tempfile::tempdir().unwrap();
        let tmp_root = tmp.path().canonicalize().unwrap();
        let cache_root = tmp_root.as_path().join("preparation-cache");
        let host_state = tmp_root.as_path().join("host-state");
        std::fs::create_dir(&cache_root).unwrap();
        std::fs::create_dir(&host_state).unwrap();
        let resource_db = host_state.join("host-resources.db");
        std::fs::File::create(&resource_db).unwrap();
        let resource_db = resource_db.canonicalize().unwrap();
        let binding = initialized_cache_root_binding(&cache_root, &resource_db);
        let store = binding
            .path
            .join(SHARED_CACHE_TEST_REPOSITORY)
            .join("abcdef123456");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("payload"), b"keep after marker change").unwrap();

        let marker_path = cache_root.join(".aethyme-preparation-cache-root-v2");
        let mut marker: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&marker_path).unwrap()).unwrap();
        marker["coordinator_db_path"] = serde_json::Value::from(
            tmp_root
                .as_path()
                .join("different-host-state/host-resources.db")
                .to_string_lossy()
                .into_owned(),
        );
        std::fs::write(&marker_path, serde_json::to_vec(&marker).unwrap()).unwrap();

        let error = ensure_preparation_cache_root_binding(Some(&binding))
            .expect_err("preparation refuses a changed outer-root marker");
        assert!(
            error
                .to_string()
                .contains("captured preparation-cache root changed")
        );
        assert_eq!(
            std::fs::read(store.join("payload")).unwrap(),
            b"keep after marker change"
        );
    }

    #[test]
    fn preparation_argv_preserves_empty_arguments_but_rejects_empty_program() {
        assert!(
            validate_name_and_command("step", "build", &["/bin/echo".into(), "".into()]).is_ok()
        );
        assert!(validate_name_and_command("step", "build", &["".into(), "arg".into()]).is_err());
    }

    #[test]
    fn storage_heartbeat_checks_before_the_first_and_between_renewals() {
        use std::cell::Cell;

        let now = Instant::now();
        let mut heartbeat = PreparationHeartbeat::new(now);
        let storage_checks = Cell::new(0);
        let renewals = Cell::new(0);
        for (elapsed_ms, expected_storage, expected_renewals) in [
            (0, 1, 0),
            (200, 1, 0),
            (999, 1, 0),
            (1000, 2, 0),
            (10_000, 3, 1),
            (10_200, 3, 1),
            (11_000, 4, 1),
            (20_000, 5, 2),
        ] {
            heartbeat
                .tick(
                    now + Duration::from_millis(elapsed_ms),
                    || {
                        storage_checks.set(storage_checks.get() + 1);
                        Ok(())
                    },
                    || {
                        renewals.set(renewals.get() + 1);
                        Ok(())
                    },
                )
                .unwrap();
            assert_eq!(storage_checks.get(), expected_storage, "{elapsed_ms} ms");
            assert_eq!(renewals.get(), expected_renewals, "{elapsed_ms} ms");
        }
    }

    #[test]
    fn storage_heartbeat_pressure_prevents_renewal_and_stays_due() {
        use std::cell::Cell;

        for reason in ["reserve exhausted", "filesystem observation unavailable"] {
            let now = Instant::now();
            let mut heartbeat = PreparationHeartbeat::new(now);
            let due = now + PREPARATION_RENEWAL_INTERVAL;
            let renewals = Cell::new(0);
            let error = heartbeat
                .tick(
                    due,
                    || {
                        Err(PreparationError::StorageUnavailable {
                            path: "/fixture/write-volume".into(),
                            reason: reason.into(),
                        })
                    },
                    || {
                        renewals.set(renewals.get() + 1);
                        Ok(())
                    },
                )
                .unwrap_err();
            assert!(is_storage_unavailable(&error));
            assert_eq!(renewals.get(), 0, "pressure must be checked before renewal");
            assert_eq!(heartbeat.next_storage_check, now);
            assert_eq!(heartbeat.next_renewal, due);

            let checked = Cell::new(false);
            heartbeat
                .tick(
                    due,
                    || {
                        checked.set(true);
                        Ok(())
                    },
                    || {
                        renewals.set(renewals.get() + 1);
                        Ok(())
                    },
                )
                .unwrap();
            assert!(checked.get(), "failed observation must remain due");
            assert_eq!(renewals.get(), 1);
        }
    }

    #[test]
    fn storage_heartbeat_renewal_failure_stays_due() {
        let now = Instant::now();
        let mut heartbeat = PreparationHeartbeat::new(now);
        let due = now + PREPARATION_RENEWAL_INTERVAL;
        let error = heartbeat
            .tick(
                due,
                || Ok(()),
                || Err(invalid_config("injected renewal failure")),
            )
            .unwrap_err();
        assert!(!is_storage_unavailable(&error));
        assert_eq!(heartbeat.next_renewal, due);
        assert_eq!(
            heartbeat.next_storage_check,
            due + PREPARATION_STORAGE_CHECK_INTERVAL
        );
    }

    #[test]
    fn a_storage_refusal_persists_a_cache_recovery_request() {
        let tmp = tempfile::tempdir().unwrap();
        let run_git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(tmp.path())
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&["init", "-q", "-b", "main"]);
        std::fs::write(tmp.path().join("README.md"), "fixture\n").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-qm", "fixture"]);

        let mut broker = Broker::open(tmp.path()).unwrap();
        let unrelated = BrokerOpError::from(PreparationError::StepFailed {
            step: "deps".into(),
            exit_code: Some(1),
            session_id: 1,
            output_log: String::new(),
        });
        broker.recover_storage_pressure_after_command_failure(&unrelated, || Ok(()));
        assert!(!broker.artifact_sweep_recovery_requested().unwrap());

        broker.recover_storage_pressure_after_command_failure(&unrelated, || {
            Err(PreparationError::InvalidConfig {
                path: PREPARATION_CONFIG_RELPATH.into(),
                reason: "injected non-storage recheck error".into(),
            })
        });
        assert!(!broker.artifact_sweep_recovery_requested().unwrap());

        broker.recover_storage_pressure_after_command_failure(&unrelated, || {
            Err(PreparationError::StorageUnavailable {
                path: tmp.path().join("target"),
                reason: "injected post-command pressure".into(),
            })
        });
        assert!(broker.artifact_sweep_recovery_requested().unwrap());

        let refusal = BrokerOpError::from(PreparationError::StorageUnavailable {
            path: tmp.path().join("target"),
            reason: "injected test refusal".into(),
        });

        let checked = std::cell::Cell::new(false);
        broker.recover_storage_pressure_after_command_failure(&refusal, || {
            checked.set(true);
            Ok(())
        });
        assert!(
            !checked.get(),
            "typed storage refusals need no second probe"
        );

        assert!(matches!(
            refusal,
            BrokerOpError::Preparation(PreparationError::StorageUnavailable { .. })
        ));
        assert!(broker.artifact_sweep_recovery_requested().unwrap());
    }

    #[test]
    fn a_failed_state_write_does_not_skip_host_lease_release() {
        use std::cell::Cell;

        let released = Cell::new(false);
        best_effort_failed_preparation_cleanup(
            || {
                Err(PreparationError::InvalidState {
                    path: ".aethyme/test-state.json".into(),
                    reason: "injected write failure".into(),
                })
            },
            || {
                released.set(true);
                Ok(())
            },
        );

        assert!(released.get());
    }

    #[test]
    fn unverified_process_cleanup_quarantines_and_retains_the_named_cache_lease() {
        let owner = tempfile::tempdir().unwrap();
        let mut coordinator =
            Some(HostResourceCoordinator::open(&owner.path().join("host-resources.db")).unwrap());
        let request = HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: "cleanup-unknown-request".into(),
            repository: "fixture-repository".into(),
            worktree_fingerprint: "a".repeat(64),
            run_id: "cleanup-unknown-run".into(),
            ttl_seconds: PREPARATION_LEASE_TTL_SECONDS,
            holder_pid: Some(std::process::id()),
            resources: vec![HostResourceRequirement {
                key: "preparation_cache".into(),
                resource: HostResourceKind::ExclusiveKey {
                    name: preparation_cache_lease_name("fixture-repository"),
                },
            }],
        };
        let grant = coordinator.as_mut().unwrap().acquire(&request).unwrap();
        let lease_id = grant.lease.lease_id.clone();
        let mut grant = Some(grant);

        assert!(quarantine_grant_best_effort(&mut coordinator, &mut grant));
        assert!(grant.is_none());
        let retained = coordinator
            .as_ref()
            .unwrap()
            .list(true)
            .unwrap()
            .into_iter()
            .find(|lease| lease.lease_id == lease_id)
            .unwrap();
        assert_eq!(retained.state, crate::HostLeaseState::Quarantined);

        let mut retry = request;
        retry.request_id = "cleanup-unknown-retry".into();
        retry.run_id = "cleanup-unknown-retry".into();
        assert!(matches!(
            coordinator.as_mut().unwrap().acquire(&retry),
            Err(crate::HostResourceError::Conflict { .. })
        ));
    }

    fn preparation_failure_test_request(request_id: &str) -> HostResourceRequest {
        HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: request_id.into(),
            repository: "fixture-repository".into(),
            worktree_fingerprint: "f".repeat(64),
            run_id: format!("{request_id}-run"),
            ttl_seconds: PREPARATION_LEASE_TTL_SECONDS,
            holder_pid: Some(std::process::id()),
            resources: vec![HostResourceRequirement {
                key: "preparation_cache".into(),
                resource: HostResourceKind::ExclusiveKey {
                    name: preparation_cache_lease_name("fixture-repository"),
                },
            }],
        }
    }

    fn cache_test_request(mode: SharedCacheMode, max_concurrent: u32) -> HostResourceRequest {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: format!("cache-test-{id}"),
            repository: "fixture-repository".into(),
            worktree_fingerprint: "f".repeat(64),
            run_id: format!("cache-test-{id}-run"),
            ttl_seconds: PREPARATION_LEASE_TTL_SECONDS,
            holder_pid: Some(std::process::id()),
            resources: match mode {
                SharedCacheMode::Exclusive => {
                    preparation_cache_exclusive_resources("fixture-repository")
                }
                SharedCacheMode::Shared => vec![preparation_cache_users(
                    "fixture-repository",
                    SHARED_CACHE_USER_UNITS / max_concurrent,
                )],
            },
        }
    }

    #[test]
    fn install_slot_wait_renews_a_due_cache_lease_without_resetting_its_identity() {
        let host = tempfile::tempdir().unwrap();
        std::fs::write(
            host.path().join(install_cap::INSTALL_CAP_FILE),
            "[installs]\nmax_concurrent = 1\n",
        )
        .unwrap();
        let db = host.path().join("host-resources.sqlite3");
        let worktree = host.path().join("checkout");
        let (holder, _) = install_cap::acquire_install_slot(
            &db,
            Some(host.path()),
            "first",
            1,
            &worktree,
            Duration::ZERO,
            None,
            false,
            || Ok(()),
        )
        .unwrap();
        let mut holder = Some(holder);
        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        let mut grant = coordinator
            .acquire(&cache_test_request(SharedCacheMode::Shared, 4))
            .unwrap();
        let identity = (grant.lease.lease_id.clone(), grant.lease.generation);
        // Model a due renewal in the caller's copy without sleeping or
        // changing the authoritative lease in the host database.
        let now = now_ms();
        grant.lease.expires_at = now + 1000;
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let (_slot, _) = install_cap::acquire_install_slot(
            &db,
            Some(host.path()),
            "second",
            2,
            &worktree,
            Duration::from_secs(10),
            None,
            false,
            || {
                renew_cache_for_install_slot(Some(&mut coordinator), Some(&mut grant), now)?;
                // The slot becomes available only after a real wait callback.
                drop(holder.take());
                Ok(())
            },
        )
        .unwrap();
        assert!(holder.is_none());
        assert_eq!(
            (grant.lease.lease_id.clone(), grant.lease.generation),
            identity
        );
        assert!(grant.lease.expires_at > now + 1000);
        renew_cache_for_install_slot(Some(&mut coordinator), Some(&mut grant), now).unwrap();
        assert_eq!(
            recorder.totals().1.get("install_slot_cache_renewal"),
            Some(&1)
        );
    }

    fn acquire_for_test(
        coordinator: &mut HostResourceCoordinator,
        max_concurrent: u32,
        budget_check: Option<ExclusiveNeed>,
        rotation_unsettled: bool,
    ) -> Result<
        (
            crate::HostResourceGrant,
            SharedCacheMode,
            Option<ExclusiveNeed>,
        ),
        PreparationError,
    > {
        acquire_preparation_cache(
            coordinator,
            &|mode| Ok(cache_test_request(mode, max_concurrent)),
            max_concurrent > 1,
            budget_check,
            Duration::ZERO,
            &mut || rotation_unsettled,
            &|| None,
        )
    }

    /// A preparation-cache request whose holder has already exited.
    fn request_from_a_dead_holder(mode: SharedCacheMode) -> HostResourceRequest {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        let mut request = cache_test_request(mode, 2);
        request.holder_pid = Some(pid);
        request
    }

    #[test]
    fn a_cache_held_by_a_dead_preparation_is_reclaimed_without_a_reviewer() {
        let tmp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&tmp.path().join("r.db")).unwrap();
        let dead = coordinator
            .acquire(&request_from_a_dead_holder(SharedCacheMode::Exclusive))
            .unwrap();
        // Without sharing, the next preparation needs the cache alone.
        let (grant, mode, _) = acquire_for_test(&mut coordinator, 1, None, false).unwrap();
        assert_eq!(mode, SharedCacheMode::Exclusive);
        assert_ne!(grant.lease.lease_id, dead.lease.lease_id);
        let released = coordinator
            .list(true)
            .unwrap()
            .into_iter()
            .find(|lease| lease.lease_id == dead.lease.lease_id)
            .unwrap();
        assert_eq!(released.state, crate::HostLeaseState::Released);
    }

    #[test]
    fn a_cache_held_by_a_living_preparation_is_never_reclaimed() {
        let tmp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&tmp.path().join("r.db")).unwrap();
        let living = coordinator
            .acquire(&cache_test_request(SharedCacheMode::Exclusive, 2))
            .unwrap();
        let error = acquire_for_test(&mut coordinator, 1, None, false).unwrap_err();
        assert!(is_contention(&error), "{error}");
        let held = coordinator
            .list(false)
            .unwrap()
            .into_iter()
            .find(|lease| lease.lease_id == living.lease.lease_id)
            .unwrap();
        assert_eq!(held.state, crate::HostLeaseState::Active);
    }

    #[test]
    fn a_dead_holder_of_another_resource_keeps_the_reviewed_path() {
        let tmp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&tmp.path().join("r.db")).unwrap();
        // The dead holder took the cache together with something else, so
        // releasing its lease would release more than the cache.
        let mut request = request_from_a_dead_holder(SharedCacheMode::Exclusive);
        request.resources.push(HostResourceRequirement {
            key: "something_else".into(),
            resource: HostResourceKind::ExclusiveKey {
                name: "fixture-something-else".into(),
            },
        });
        let dead = coordinator.acquire(&request).unwrap();
        let error = acquire_for_test(&mut coordinator, 1, None, false).unwrap_err();
        assert!(!is_contention(&error), "{error}");
        let kept = coordinator
            .list(false)
            .unwrap()
            .into_iter()
            .find(|lease| lease.lease_id == dead.lease.lease_id)
            .unwrap();
        assert_ne!(kept.state, crate::HostLeaseState::Released);
    }

    fn is_contention(error: &PreparationError) -> bool {
        matches!(error, PreparationError::HostResource(source) if is_resource_contention(source))
    }

    /// An `in_progress` record is judged interrupted only when its exact
    /// lease is released and its holder process is gone. A live lease, the
    /// success path's window (released, holder still running), a lease the
    /// host database does not hold yet, another generation and a missing
    /// database all keep it in progress.
    #[test]
    fn only_a_released_preparation_lease_marks_its_record_interrupted() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("r.db");
        let mut coordinator = HostResourceCoordinator::open(&path).unwrap();
        let live = coordinator
            .acquire(&cache_test_request(SharedCacheMode::Exclusive, 1))
            .unwrap();
        let lease_id = live.lease.lease_id.clone();
        let generation = live.lease.generation;

        assert!(
            !lease_released_in(&path, &lease_id, generation),
            "a live preparer's lease keeps the record in progress"
        );
        assert!(
            !lease_released_in(&path, "lease-not-acquired-yet", 1),
            "a lease the host does not hold is no evidence the run ended"
        );
        assert!(!lease_released_in(
            &tmp.path().join("missing.db"),
            &lease_id,
            generation
        ));
        coordinator
            .release(&lease_id, generation, &live.ownership_token)
            .unwrap();
        assert!(
            !lease_released_in(&path, &lease_id, generation),
            "released by a preparer that still runs: it is about to write current"
        );

        let dead = coordinator
            .acquire(&request_from_a_dead_holder(SharedCacheMode::Exclusive))
            .unwrap();
        let dead_id = dead.lease.lease_id.clone();
        let dead_generation = dead.lease.generation;
        coordinator
            .release(&dead_id, dead_generation, &dead.ownership_token)
            .unwrap();
        assert!(
            lease_released_in(&path, &dead_id, dead_generation),
            "released and its preparer gone: nobody holds the run"
        );
        assert!(!lease_released_in(&path, &dead_id, dead_generation + 1));
    }

    #[test]
    fn sharing_admits_up_to_the_declared_number_of_preparations() {
        let tmp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&tmp.path().join("r.db")).unwrap();
        let (_first, first_mode, need) =
            acquire_for_test(&mut coordinator, 2, None, false).unwrap();
        let (second, second_mode, _) = acquire_for_test(&mut coordinator, 2, None, false).unwrap();
        assert_eq!(
            (first_mode, second_mode, need),
            (SharedCacheMode::Shared, SharedCacheMode::Shared, None)
        );
        let third = acquire_for_test(&mut coordinator, 2, None, false).unwrap_err();
        assert!(is_contention(&third), "{third}");
        coordinator
            .release(
                &second.lease.lease_id,
                second.lease.generation,
                &second.ownership_token,
            )
            .unwrap();
        acquire_for_test(&mut coordinator, 2, None, false).expect("a released share is reusable");
    }

    #[test]
    fn a_preparation_holding_the_cache_alone_and_sharers_exclude_each_other() {
        let tmp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&tmp.path().join("r.db")).unwrap();
        let (sharer, _, _) = acquire_for_test(&mut coordinator, 3, None, false).unwrap();
        // The sweep, cache-root initialization and a non-sharing preparation
        // all ask for exactly this.
        let alone = coordinator
            .acquire(&cache_test_request(SharedCacheMode::Exclusive, 1))
            .unwrap_err();
        assert!(is_resource_contention(&alone), "{alone}");
        coordinator
            .release(
                &sharer.lease.lease_id,
                sharer.lease.generation,
                &sharer.ownership_token,
            )
            .unwrap();
        let (_alone, mode, need) = acquire_for_test(&mut coordinator, 1, None, false).unwrap();
        assert_eq!((mode, need), (SharedCacheMode::Exclusive, None));
        let sharer = acquire_for_test(&mut coordinator, 3, None, false).unwrap_err();
        assert!(is_contention(&sharer), "{sharer}");
        let second_alone = acquire_for_test(&mut coordinator, 1, None, false).unwrap_err();
        assert!(is_contention(&second_alone), "{second_alone}");
    }

    #[test]
    fn a_due_budget_check_takes_the_cache_alone_only_when_it_is_free() {
        let tmp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&tmp.path().join("r.db")).unwrap();
        let due = Some(ExclusiveNeed::BudgetCheckDue);
        let (free, mode, need) = acquire_for_test(&mut coordinator, 2, due, false).unwrap();
        assert_eq!((mode, need), (SharedCacheMode::Exclusive, due));
        coordinator
            .release(
                &free.lease.lease_id,
                free.lease.generation,
                &free.ownership_token,
            )
            .unwrap();

        let (_sharer, _, _) = acquire_for_test(&mut coordinator, 2, None, false).unwrap();
        let (_busy, mode, need) = acquire_for_test(&mut coordinator, 2, due, false).unwrap();
        assert_eq!(
            (mode, need),
            (SharedCacheMode::Shared, None),
            "a busy cache leaves the check for a later preparation"
        );
    }

    #[test]
    fn an_exhausted_wait_names_the_remedy_and_stays_contention() {
        let tmp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&tmp.path().join("r.db")).unwrap();
        let (_holder, _, _) = acquire_for_test(&mut coordinator, 1, None, false).unwrap();
        let alone = acquire_for_test(&mut coordinator, 1, None, false).unwrap_err();
        assert!(is_contention(&alone), "{alone}");
        assert!(
            alone.to_string().contains("pass a longer --wait"),
            "{alone}"
        );
        let error = crate::BrokerOpError::from(alone);
        assert_eq!(
            crate::exit_status::for_broker_error(&error),
            crate::exit_status::ENVIRONMENT
        );
    }

    #[test]
    fn an_overdue_budget_check_waits_for_the_cache_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&tmp.path().join("r.db")).unwrap();
        let overdue = Some(ExclusiveNeed::BudgetCheckOverdue);
        let (sharer, _, _) = acquire_for_test(&mut coordinator, 2, None, false).unwrap();
        let waiting = acquire_for_test(&mut coordinator, 2, overdue, false).unwrap_err();
        assert!(is_contention(&waiting), "{waiting}");
        coordinator
            .release(
                &sharer.lease.lease_id,
                sharer.lease.generation,
                &sharer.ownership_token,
            )
            .unwrap();
        let (_alone, mode, need) = acquire_for_test(&mut coordinator, 2, overdue, false).unwrap();
        assert_eq!((mode, need), (SharedCacheMode::Exclusive, overdue));
    }

    #[test]
    fn an_unsettled_rotation_gives_up_the_share_and_takes_the_cache_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&tmp.path().join("r.db")).unwrap();
        let (_alone, mode, need) = acquire_for_test(&mut coordinator, 2, None, true).unwrap();
        assert_eq!(
            (mode, need),
            (SharedCacheMode::Exclusive, Some(ExclusiveNeed::Recovery))
        );
        // Nothing is left behind from the share it gave up: the pool is
        // wholly held by the one lease.
        let sharer = acquire_for_test(&mut coordinator, 2, None, false).unwrap_err();
        assert!(is_contention(&sharer), "{sharer}");
    }

    #[test]
    fn budget_checks_become_due_after_an_hour_and_overdue_after_a_day() {
        let now = 10 * SHARED_CACHE_BUDGET_CHECK_OVERDUE_MS;
        assert_eq!(budget_check_need(Some(now - 1), now), None);
        assert_eq!(
            budget_check_need(Some(now - SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS), now),
            Some(ExclusiveNeed::BudgetCheckDue)
        );
        assert_eq!(
            budget_check_need(Some(now - SHARED_CACHE_BUDGET_CHECK_OVERDUE_MS), now),
            Some(ExclusiveNeed::BudgetCheckOverdue)
        );
        assert_eq!(
            budget_check_need(None, now),
            Some(ExclusiveNeed::BudgetCheckDue),
            "a first run measures when free, without waiting"
        );
    }

    #[test]
    fn max_concurrent_is_bounded_and_defaults_to_one_without_changing_the_digest_input() {
        let base = shared_budget_config(true, 1024);
        let parsed = parse_config(&base).unwrap();
        assert_eq!(parsed.shared_cache.unwrap().max_concurrent, 1);
        assert!(
            !serde_json::to_string(&parsed.shared_cache.unwrap())
                .unwrap()
                .contains("max_concurrent"),
            "the default must serialize as before so existing digests stand"
        );
        let three = parse_config(&format!("{base}max_concurrent = 3\n")).unwrap();
        assert_eq!(three.shared_cache.unwrap().max_concurrent, 3);
        for refused in [0, SHARED_CACHE_MAX_CONCURRENT + 1] {
            let error = parse_config(&format!("{base}max_concurrent = {refused}\n"))
                .expect_err("out of range");
            assert!(error.to_string().contains("max_concurrent"), "{error}");
        }
        for allowed in 1..=SHARED_CACHE_MAX_CONCURRENT {
            assert_eq!(SHARED_CACHE_USER_UNITS % allowed, 0);
        }
    }

    /// The record check keeps the host-lease rule of the full status: an
    /// in-progress record is idle only once its lease, at its recorded
    /// generation, is released and the holder process is gone.
    #[test]
    fn the_record_check_reads_an_interrupted_preparation_as_idle() {
        let repository = tempfile::tempdir().unwrap();
        let run_git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(repository.path())
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&["init", "-q", "-b", "main"]);
        run_git(&["commit", "-q", "--allow-empty", "-m", "fixture"]);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(repository.path()).unwrap();
        let session = broker.start_worktree("record check", None).unwrap();
        let host_db = broker
            .storage_context()
            .host_resource_db_path
            .clone()
            .expect("the test storage has a host resource database");
        let mut coordinator = HostResourceCoordinator::open(&host_db).unwrap();
        let grant = coordinator
            .acquire(&request_from_a_dead_holder(SharedCacheMode::Exclusive))
            .unwrap();
        let mut record = in_progress_test_record(session.id, &grant);
        let path = record_path(broker.main_root(), session.id);
        write_record(&path, &record).unwrap();

        assert_eq!(
            broker.preparation_activity(&session).unwrap(),
            PreparationActivity::InProgress,
            "an unreleased lease keeps the record in progress"
        );
        // No declaration and a start before the boot: the boot rule is for
        // records without a lease only.
        record.started_at = 1;
        write_record(&path, &record).unwrap();
        crate::host_boot::set_boot_time_ms_for_tests(Some(now_ms() - 3_600_000));
        let leased = broker.preparation_activity(&session).unwrap();
        crate::host_boot::set_boot_time_ms_for_tests(None);
        assert_eq!(leased, PreparationActivity::InProgress);
        coordinator
            .release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
            .unwrap();
        assert_eq!(
            broker.preparation_activity(&session).unwrap(),
            PreparationActivity::Idle
        );
        record.host_lease_generation = Some(grant.lease.generation + 1);
        write_record(&path, &record).unwrap();
        assert_eq!(
            broker.preparation_activity(&session).unwrap(),
            PreparationActivity::InProgress,
            "another generation is no evidence"
        );
        record.state = PreparationState::Invalid;
        write_record(&path, &record).unwrap();
        assert!(
            broker.preparation_activity(&session).is_err(),
            "a state no preparation writes"
        );
        record.state = PreparationState::Current;
        record.session_id += 1;
        write_record(&path, &record).unwrap();
        assert!(
            broker.preparation_activity(&session).is_err(),
            "a record of another session"
        );
    }

    fn in_progress_test_record(
        session_id: i64,
        grant: &crate::HostResourceGrant,
    ) -> PreparationRecord {
        PreparationRecord {
            schema_version: PREPARATION_SCHEMA_VERSION,
            session_id,
            state: PreparationState::InProgress,
            digest: "test-digest".into(),
            source_digest: "test-source-digest".into(),
            started_at: now_ms(),
            completed_at: None,
            failed_step: None,
            exit_code: None,
            host_lease_id: Some(grant.lease.lease_id.clone()),
            host_lease_generation: Some(grant.lease.generation),
            package_store: None,
            runtimes: Vec::new(),
            steps: Vec::new(),
        }
    }

    #[test]
    fn step_timings_report_every_configured_step_and_skip_those_not_run() {
        let step = |name: &str, cache| PreparationStep {
            name: name.into(),
            command: vec!["true".into()],
            offline_command: None,
            inputs: Vec::new(),
            outputs: Vec::new(),
            cache,
            shared_package_caches: Vec::new(),
            restore: PreparationRestore::None,
            required_for_hooks: false,
        };
        let steps = [
            step("first", PreparationCachePolicy::RepositoryShared),
            step("second", PreparationCachePolicy::WorktreeLocal),
            step("third", PreparationCachePolicy::WorktreeLocal),
        ];
        let ran = [
            PreparationStepTiming::ran(0, &steps[0], false, Duration::from_millis(12), "ok"),
            PreparationStepTiming::ran(1, &steps[1], true, Duration::from_millis(5), "failed"),
        ];
        let timings = preparation_step_timings(&steps, &ran);
        let summary: Vec<_> = timings
            .iter()
            .map(|timing| {
                (
                    timing.index,
                    timing.cache.as_str(),
                    timing.mode.as_str(),
                    timing.duration_ms,
                    timing.outcome.as_str(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (0, "repository_shared", "online", 12, "ok"),
                (1, "worktree_local", "offline", 5, "failed"),
                (2, "worktree_local", "skipped", 0, "skipped"),
            ]
        );
        // A cache hit runs nothing: every step is skipped.
        assert!(
            preparation_step_timings(&steps, &[])
                .iter()
                .all(|timing| timing.outcome == "skipped")
        );

        // A broker error without a command result is `error`; a lost result
        // or unconfirmed cleanup is `unknown`.
        assert_eq!(
            preparation_step_error_outcome(&BrokerOpError::MissingExecCommand),
            "error"
        );
        for error in [
            PreparationError::CommandOutcomeUnknown {
                session_id: 1,
                reason: "lost".into(),
            },
            PreparationError::CleanupUnknown {
                session_id: 1,
                reason: "unconfirmed".into(),
            },
        ] {
            assert_eq!(preparation_step_error_outcome(&error.into()), "unknown");
        }
    }

    /// Only a completed, current record with a real start gives a window.
    #[test]
    fn the_completed_preparation_window_needs_a_current_record_with_a_start() {
        let root = tempfile::tempdir().unwrap();
        let write = |state: &str, started: i64, completed: serde_json::Value| {
            let record: PreparationRecord = serde_json::from_value(serde_json::json!({
                "schema_version": PREPARATION_SCHEMA_VERSION,
                "session_id": 7,
                "state": state,
                "digest": "d",
                "source_digest": "s",
                "started_at": started,
                "completed_at": completed,
                "failed_step": null,
                "exit_code": null,
                "host_lease_id": null,
                "host_lease_generation": null,
            }))
            .unwrap();
            write_record(&record_path(root.path(), 7), &record).unwrap();
        };
        write("current", 1_000, serde_json::json!(2_000));
        assert_eq!(
            completed_preparation_window(root.path(), 7),
            Some((1_000, 2_000))
        );
        write("current", 0, serde_json::json!(2_000));
        assert_eq!(completed_preparation_window(root.path(), 7), None);
        write("current", 1_000, serde_json::Value::Null);
        assert_eq!(completed_preparation_window(root.path(), 7), None);
        write("failed", 1_000, serde_json::json!(2_000));
        assert_eq!(completed_preparation_window(root.path(), 7), None);
    }

    #[test]
    fn preparation_records_read_with_or_without_step_timings() {
        let base = serde_json::json!({
            "schema_version": PREPARATION_SCHEMA_VERSION,
            "session_id": 7,
            "state": "failed",
            "digest": "d",
            "source_digest": "s",
            "started_at": 1,
            "completed_at": 2,
            "failed_step": "second",
            "exit_code": 3,
            "host_lease_id": null,
            "host_lease_generation": null,
        });
        let legacy: PreparationRecord = serde_json::from_value(base.clone()).unwrap();
        assert!(legacy.steps.is_empty());
        assert!(
            !serde_json::to_value(&legacy)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("steps")
        );

        let mut newer = base;
        newer["steps"] = serde_json::json!([
            {"index": 0, "name": "first", "cache": "worktree_local", "mode": "online",
             "duration_ms": 40, "outcome": "ok"},
            // A later outcome or field must not make the record unreadable.
            {"index": 1, "outcome": "cancelled", "future_field": true},
        ]);
        let record: PreparationRecord = serde_json::from_value(newer).unwrap();
        assert_eq!(record.steps.len(), 2);
        assert_eq!(record.steps[0].duration_ms, 40);
        assert_eq!(record.steps[1].outcome, "cancelled");
    }

    /// Only unverified cleanup (a step process may still run) keeps the
    /// lease quarantined and the retry refused; an unconfirmed outcome with
    /// verified cleanup is covered by
    /// `an_unconfirmed_outcome_is_retried_as_its_action_advertises`.
    #[test]
    fn unverified_cleanup_keeps_preparation_unresolved_and_retry_blocked() {
        let errors: Vec<BrokerOpError> = vec![
            PreparationError::CleanupUnknown {
                session_id: 41,
                reason: "injected unconfirmed cleanup".into(),
            }
            .into(),
        ];

        for (index, error) in errors.into_iter().enumerate() {
            let owner = tempfile::tempdir().unwrap();
            let mut coordinator = Some(
                HostResourceCoordinator::open(&owner.path().join("host-resources.db")).unwrap(),
            );
            let request = preparation_failure_test_request(&format!("unknown-{index}"));
            let acquired = coordinator.as_mut().unwrap().acquire(&request).unwrap();
            let lease_id = acquired.lease.lease_id.clone();
            let mut grant = Some(acquired);
            let session_id = 41;
            let mut record = in_progress_test_record(session_id, grant.as_ref().unwrap());
            let state_path = record_path(owner.path(), session_id);
            write_record(&state_path, &record).unwrap();
            let initial_record = fs::read(&state_path).unwrap();

            let restart_storage_worker = route_preparation_command_failure(
                &error,
                PreparationCommandFailureContext {
                    step: "dependencies",
                    state_path: &state_path,
                    record: &mut record,
                    coordinator: &mut coordinator,
                    grant: &mut grant,
                    exit_code: None,
                    write_exit_code: false,
                },
                |_| panic!("unknown outcomes must not trigger storage recovery"),
            );

            assert!(!restart_storage_worker);
            assert!(grant.is_none());
            assert_eq!(fs::read(&state_path).unwrap(), initial_record);
            let persisted = read_record(&state_path).unwrap().unwrap();
            assert_eq!(persisted.state, PreparationState::InProgress);
            assert_eq!(persisted.failed_step, None);
            assert_eq!(persisted.completed_at, None);
            assert!(matches!(
                ensure_preparation_retry_allowed(session_id, persisted.state),
                Err(PreparationError::PriorPreparationIncomplete { session_id: 41 })
            ));

            let retained = coordinator
                .as_ref()
                .unwrap()
                .list(true)
                .unwrap()
                .into_iter()
                .find(|lease| lease.lease_id == lease_id)
                .unwrap();
            assert_eq!(retained.state, crate::HostLeaseState::Quarantined);
            let mut retry = request;
            retry.request_id = format!("unknown-{index}-retry");
            retry.run_id = format!("unknown-{index}-retry-run");
            assert!(matches!(
                coordinator.as_mut().unwrap().acquire(&retry),
                Err(crate::HostResourceError::Conflict { .. })
            ));
        }
    }

    /// An unconfirmed outcome (cleanup verified) advertises a retry with
    /// `retry_after_seconds: 0`. The retry must not be refused: the lease is
    /// released, the record still in progress reads `interrupted` once its
    /// preparer is gone, the retry gate admits it, the cache can be taken
    /// again, and the steps the run recorded as finished are accepted.
    #[test]
    fn an_unconfirmed_outcome_is_retried_as_its_action_advertises() {
        let owner = tempfile::tempdir().unwrap();
        let db = owner.path().join("host-resources.db");
        let mut coordinator = Some(HostResourceCoordinator::open(&db).unwrap());
        // The preparer is a process that has already exited.
        let mut exited = std::process::Command::new("true").spawn().unwrap();
        let dead_pid = exited.id();
        exited.wait().unwrap();
        let mut request = preparation_failure_test_request("unconfirmed");
        request.holder_pid = Some(dead_pid);
        let mut grant = Some(coordinator.as_mut().unwrap().acquire(&request).unwrap());
        let session_id = 43;
        let mut record = in_progress_test_record(session_id, grant.as_ref().unwrap());
        record.steps = vec![PreparationStepTiming {
            index: 0,
            name: "dependencies".into(),
            outcome: "ok".into(),
            ..PreparationStepTiming::default()
        }];
        let state_path = record_path(owner.path(), session_id);
        write_record(&state_path, &record).unwrap();
        let (lease_id, generation) = (
            record.host_lease_id.clone().unwrap(),
            record.host_lease_generation.unwrap(),
        );
        let error: BrokerOpError = PreparationError::CommandOutcomeUnknown {
            session_id,
            reason: "injected lost result".into(),
        }
        .into();

        let restart_storage_worker = route_preparation_command_failure(
            &error,
            PreparationCommandFailureContext {
                step: "build",
                state_path: &state_path,
                record: &mut record,
                coordinator: &mut coordinator,
                grant: &mut grant,
                exit_code: None,
                write_exit_code: false,
            },
            |_| panic!("unknown outcomes must not trigger storage recovery"),
        );

        assert!(!restart_storage_worker);
        assert!(grant.is_none());
        let persisted = read_record(&state_path).unwrap().unwrap();
        assert_eq!(persisted.state, PreparationState::InProgress);
        assert!(
            lease_released_in(&db, &lease_id, generation),
            "the lease is released, so the run reads interrupted"
        );
        ensure_preparation_retry_allowed(session_id, PreparationState::Interrupted)
            .expect("the advertised retry is admitted");
        assert_eq!(
            outcome_recovery::uncertain_outcome_verdict(
                PreparationState::Interrupted,
                Some(&persisted),
                &persisted.source_digest,
                &[],
                false,
                &["dependencies"],
            ),
            outcome_recovery::UncertainVerdict::AcceptComplete
        );
        let mut retry = preparation_failure_test_request("unconfirmed-retry");
        retry.run_id = "unconfirmed-retry-run".into();
        coordinator
            .as_mut()
            .unwrap()
            .acquire(&retry)
            .expect("the cache is free for the retry");
    }

    #[test]
    fn known_command_failure_records_failed_state_and_releases_lease() {
        let owner = tempfile::tempdir().unwrap();
        let mut coordinator =
            Some(HostResourceCoordinator::open(&owner.path().join("host-resources.db")).unwrap());
        let request = preparation_failure_test_request("known-failure");
        let acquired = coordinator.as_mut().unwrap().acquire(&request).unwrap();
        let lease_id = acquired.lease.lease_id.clone();
        let mut grant = Some(acquired);
        let session_id = 42;
        let mut record = in_progress_test_record(session_id, grant.as_ref().unwrap());
        let state_path = record_path(owner.path(), session_id);
        write_record(&state_path, &record).unwrap();
        let error: BrokerOpError = PreparationError::StepFailed {
            step: "dependencies".into(),
            exit_code: Some(17),
            session_id,
            output_log: String::new(),
        }
        .into();

        let restart_storage_worker = route_preparation_command_failure(
            &error,
            PreparationCommandFailureContext {
                step: "dependencies",
                state_path: &state_path,
                record: &mut record,
                coordinator: &mut coordinator,
                grant: &mut grant,
                exit_code: Some(17),
                write_exit_code: true,
            },
            |_| false,
        );

        assert!(!restart_storage_worker);
        assert!(grant.is_none());
        let persisted = read_record(&state_path).unwrap().unwrap();
        assert_eq!(persisted.state, PreparationState::Failed);
        assert_eq!(persisted.failed_step.as_deref(), Some("dependencies"));
        assert_eq!(persisted.exit_code, Some(17));
        assert!(persisted.completed_at.is_some());
        assert!(ensure_preparation_retry_allowed(session_id, persisted.state).is_ok());
        let released = coordinator
            .as_ref()
            .unwrap()
            .list(true)
            .unwrap()
            .into_iter()
            .find(|lease| lease.lease_id == lease_id)
            .unwrap();
        assert_eq!(released.state, crate::HostLeaseState::Released);

        let mut retry = request;
        retry.request_id = "known-failure-retry".into();
        retry.run_id = "known-failure-retry-run".into();
        coordinator.as_mut().unwrap().acquire(&retry).unwrap();
    }

    #[test]
    fn an_initial_preparation_state_write_error_releases_the_acquired_host_lease() {
        let tmp = tempfile::tempdir().unwrap();
        let run_git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(tmp.path())
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&["init", "-q", "-b", "main"]);
        std::fs::write(tmp.path().join("README.md"), "fixture\n").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-qm", "fixture"]);
        let mut broker = Broker::open(tmp.path()).unwrap();
        let resource_db = tmp.path().join("host-state/host-resources.db");
        let mut coordinator = Some(HostResourceCoordinator::open(&resource_db).unwrap());
        let request = preparation_resource_request(
            &broker,
            7,
            tmp.path(),
            &"a".repeat(64),
            SharedCacheMode::Exclusive,
            1,
        )
        .unwrap();
        let acquired = coordinator.as_mut().unwrap().acquire(&request).unwrap();
        let lease_id = acquired.lease.lease_id.clone();
        let mut grant = Some(acquired);

        let result: Result<(), PreparationError> = broker.release_grant_after_error(
            Err(PreparationError::InvalidState {
                path: ".aethyme/preparation/7.json".into(),
                reason: "injected initial state write failure".into(),
            }),
            &mut coordinator,
            &mut grant,
            || Ok(()),
        );

        assert!(result.is_err());
        assert!(grant.is_none());
        assert_eq!(
            coordinator
                .as_ref()
                .unwrap()
                .list(true)
                .unwrap()
                .into_iter()
                .find(|lease| lease.lease_id == lease_id)
                .unwrap()
                .state,
            crate::HostLeaseState::Released,
            "the original state-write failure must not strand the acquired lease"
        );
    }

    #[test]
    fn preparation_checks_every_write_volume_and_inode_reserve() {
        let paths = [PathBuf::from("/checkout"), PathBuf::from("/cache")];
        for (bytes, inodes) in [
            (crate::DEFAULT_GATE_HEADROOM_BYTES - 1, Some(1_000_000)),
            (crate::DEFAULT_GATE_HEADROOM_BYTES, Some(99_999)),
        ] {
            let result = preparation_storage_with(
                &paths,
                |_| None,
                |path| {
                    Some(crate::disk_headroom::DiskHeadroom {
                        bytes: if path == Path::new("/cache") {
                            bytes
                        } else {
                            u64::MAX
                        },
                        inodes: if path == Path::new("/cache") {
                            inodes
                        } else {
                            None
                        },
                    })
                },
            );
            assert!(
                matches!(result, Err(PreparationError::StorageUnavailable { path, .. }) if path == paths[1])
            );
        }
    }

    #[test]
    fn preparation_refuses_unmounted_storage_but_preserves_unknown_headroom() {
        let paths = [PathBuf::from("/missing-volume")];
        let result = preparation_storage_with(
            &paths,
            |_| Some("volume is absent".into()),
            |_| panic!("must not probe an absent volume"),
        );
        assert!(matches!(
            result,
            Err(PreparationError::StorageUnavailable { .. })
        ));
        assert!(preparation_storage_with(&paths, |_| None, |_| None).is_ok());
        assert!(
            preparation_storage_with(
                &paths,
                |_| None,
                |_| Some(crate::disk_headroom::DiskHeadroom {
                    bytes: crate::DEFAULT_GATE_HEADROOM_BYTES,
                    inodes: Some(crate::disk_headroom::MIN_GATE_HEADROOM_INODES),
                })
            )
            .is_ok()
        );
    }

    fn config() -> PreparationConfig {
        PreparationConfig {
            schema_version: 1,
            runtimes: Vec::new(),
            steps: vec![PreparationStep {
                name: "deps".into(),
                command: vec!["tool".into(), "install".into()],
                offline_command: None,
                inputs: vec!["lock.file".into()],
                outputs: vec!["vendor/".into()],
                cache: PreparationCachePolicy::WorktreeLocal,
                shared_package_caches: Vec::new(),
                restore: PreparationRestore::None,
                required_for_hooks: true,
            }],
            shared_cache: None,
            managed_storage: None,
        }
    }

    #[test]
    fn package_store_scope_defaults_to_repository_and_keeps_existing_digests() {
        let text = r#"
schema_version = 1

[[steps]]
name = "deps"
command = ["tool", "install"]
outputs = ["vendor/"]
cache = "repository_shared"
"#;
        let config = parse_config(text).unwrap();
        let cache = config.shared_cache.unwrap();
        assert_eq!(
            cache.package_store,
            package_store::PackageStoreScope::Repository
        );
        // The default is not serialized, so existing preparation digests and
        // trusted policies are unchanged.
        assert!(
            !serde_json::to_string(&config)
                .unwrap()
                .contains("package_store")
        );

        let isolated = parse_config(&format!(
            "{text}\n[shared_cache]\npackage_store = \"per_input\"\n"
        ))
        .unwrap();
        assert_eq!(
            isolated.shared_cache.unwrap().package_store,
            package_store::PackageStoreScope::PerInput
        );
        assert!(
            parse_config(&format!(
                "{text}\n[shared_cache]\npackage_store = \"per_session\"\n"
            ))
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn package_caches_resolve_to_the_repository_store_across_input_sets() {
        let cache_owner = tempfile::tempdir().unwrap();
        let repository = cache_owner.path().join("canonical-repository");
        let first = repository.join("0123456789ab");
        let second = repository.join("ba9876543210");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let worktree = cache_owner.path().join("checkout");
        fs::create_dir_all(&worktree).unwrap();
        let mut base_config = config();
        let mut step = base_config.steps.remove(0);
        step.cache = PreparationCachePolicy::RepositoryShared;
        step.shared_package_caches = vec![PreparationPackageCache::Pnpm];

        let report = prepare_package_store(
            &worktree,
            &first,
            package_store::PackageStoreScope::Repository,
            "canonical-repository",
            Vec::new(),
        );
        assert_eq!(report.scope, package_store::PackageStoreScope::Repository);
        assert_eq!(report.same_volume, Some(true));
        assert_ne!(
            report.import_method,
            package_store::PackageImportMethod::Copy
        );
        assert_eq!(report.compatibility_links.len(), 4);
        assert_eq!(report.key.os, std::env::consts::OS);
        assert_eq!(report.key.arch, std::env::consts::ARCH);
        let second_report = prepare_package_store(
            &worktree,
            &second,
            package_store::PackageStoreScope::Repository,
            "canonical-repository",
            Vec::new(),
        );
        assert_eq!(report.path, second_report.path);

        let pnpm = |cache_dir: &Path, store: Option<&Path>| {
            preparation_step_environment_with_store(Some(cache_dir), store, &step)
                .unwrap()
                .into_iter()
                .find(|(name, _)| name == "AETHYME_PREPARE_PNPM_STORE_DIR")
                .unwrap()
                .1
        };
        let shared = report
            .path
            .join("pnpm-store")
            .to_string_lossy()
            .into_owned();
        assert_eq!(pnpm(&first, Some(&report.path)), shared);
        assert_eq!(pnpm(&second, Some(&report.path)), shared);
        // The digest-directory spelling reaches the same store.
        assert_eq!(
            fs::canonicalize(first.join("pnpm-store")).unwrap(),
            fs::canonicalize(second.join("pnpm-store")).unwrap()
        );

        let isolated = repository.join("aaaaaaaaaaaa");
        fs::create_dir_all(&isolated).unwrap();
        let per_input = prepare_package_store(
            &worktree,
            &isolated,
            package_store::PackageStoreScope::PerInput,
            "canonical-repository",
            Vec::new(),
        );
        assert_eq!(per_input.path, isolated);
        assert!(per_input.compatibility_links.is_empty());
        assert_eq!(
            pnpm(&isolated, None),
            isolated.join("pnpm-store").to_string_lossy().into_owned()
        );
    }

    #[test]
    fn stale_reasons_name_changed_and_unverified_runtimes() {
        let runtime = |name: &str, size: u64, probe: &str| package_store::RuntimeIdentity {
            name: name.into(),
            executable: Some(PathBuf::from(format!("/usr/bin/{name}"))),
            size: Some(size),
            modified_ns: Some(1),
            runtime_identity: Some(package_store::RuntimeIdentityState::Verified),
            probe_sha256: Some(probe.into()),
            probe_summary: Some(format!("{name} {probe}")),
            unverified_reason: None,
        };
        let recorded = vec![runtime("node", 1, "a"), runtime("python", 1, "b")];
        let reason = runtime_stale_reason(
            &recorded,
            &[runtime("node", 1, "a"), runtime("python", 1, "c")],
            true,
        )
        .unwrap();
        assert!(reason.contains("python (probe output now"), "{reason}");
        assert!(!reason.contains("node"), "{reason}");
        let mut moved = runtime("node", 2, "a");
        moved.probe_sha256 = None;
        let reason = runtime_stale_reason(&recorded, &[moved], false).unwrap();
        assert!(reason.contains("node (executable changed"), "{reason}");
        let mut failed = runtime("node", 1, "a");
        failed.runtime_identity = Some(package_store::RuntimeIdentityState::Unverified);
        failed.probe_sha256 = None;
        failed.unverified_reason = Some("the probe exited with status 1".into());
        let reason = runtime_stale_reason(
            std::slice::from_ref(&failed),
            &[runtime("node", 1, "a")],
            true,
        )
        .unwrap();
        assert!(
            reason.contains("node (unverified: the probe exited with status 1)"),
            "{reason}"
        );
        assert!(
            runtime_stale_reason(&[], &[runtime("node", 1, "a")], false)
                .unwrap()
                .contains("not probed yet")
        );

        let mut status = invalid_status(1, "unused".into());
        status.state = PreparationState::Stale;
        status.reason = reason;
        let outcome = PreparationCacheOutcome::miss(&status);
        assert!(!outcome.hit);
        assert!(
            outcome
                .miss_reason
                .unwrap()
                .starts_with("stale: runtime changed")
        );
        assert!(PreparationCacheOutcome::hit().hit);
    }

    #[cfg(unix)]
    #[test]
    fn the_key_holds_the_probe_output_and_never_shares_an_unverified_probe() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join(".git")).unwrap();
        fs::write(root.path().join("lock.file"), "v1\n").unwrap();
        let mut config = config();
        config.runtimes = vec![RuntimeProbe {
            name: "shell".into(),
            command: vec!["sh".into(), "-c".into(), "echo v1".into()],
        }];
        let probes = run_runtime_probes(root.path(), &config);
        assert!(probes[0].verified(), "{probes:?}");
        let probed = |probes: &[package_store::RuntimeIdentity], nonce: &str| {
            preparation_source_digest_with(
                root.path(),
                &config,
                1,
                None,
                RuntimeKeys::Probed { probes, nonce },
            )
            .unwrap()
        };
        let verified = probed(&probes, "n1");
        // The nonce never enters a verified key.
        assert_eq!(probed(&probes, "n2"), verified);
        // Before the cache is written a status read cannot reproduce it.
        assert_ne!(
            preparation_source_digest(root.path(), &config, 1).unwrap(),
            verified
        );
        assert!(update_runtime_probe_cache(root.path(), &config, &probes).is_empty());
        assert_eq!(
            preparation_source_digest(root.path(), &config, 1).unwrap(),
            verified
        );
        // Another output is another key.
        let mut other = probes.clone();
        other[0].probe_sha256 = Some("different".into());
        assert_ne!(probed(&other, "n1"), verified);
        // An unverified probe keys per run and matches no status read.
        let mut failed = probes.clone();
        failed[0].runtime_identity = Some(package_store::RuntimeIdentityState::Unverified);
        failed[0].probe_sha256 = None;
        let first = probed(&failed, "n1");
        assert_ne!(probed(&failed, "n2"), first);
        assert_ne!(
            preparation_source_digest(root.path(), &config, 1).unwrap(),
            first
        );
        // The same executable printing something else is reported unstable.
        assert_eq!(
            update_runtime_probe_cache(root.path(), &config, &other),
            vec!["shell".to_string()]
        );
    }

    #[test]
    fn runtime_identities_name_every_declared_runtime() {
        let root = tempfile::tempdir().unwrap();
        let mut config = config();
        config.runtimes = vec![
            RuntimeProbe {
                name: "present".into(),
                command: vec!["sh".into(), "-c".into(), "true".into()],
            },
            RuntimeProbe {
                name: "absent".into(),
                command: vec!["aethyme-no-such-runtime-binary".into()],
            },
        ];
        let identities = runtime_identities(root.path(), &config);
        assert_eq!(identities.len(), 2);
        assert_eq!(identities[0].name, "present");
        assert!(identities[0].executable.is_some() && identities[0].size.is_some());
        assert_eq!(identities[1].executable, None);
    }

    #[test]
    fn package_cache_paths_stay_under_the_bound_cache_and_are_opt_in() {
        let cache_owner = tempfile::tempdir().unwrap();
        let cache_root = cache_owner
            .path()
            .join("host-cache/canonical-repository/0123456789ab");
        fs::create_dir_all(&cache_root).unwrap();
        let mut base_config = config();
        let mut shared_step = base_config.steps.remove(0);
        shared_step.cache = PreparationCachePolicy::RepositoryShared;
        shared_step.shared_package_caches = vec![
            PreparationPackageCache::Pnpm,
            PreparationPackageCache::Npm,
            PreparationPackageCache::Uv,
            PreparationPackageCache::Pip,
        ];

        let environment = preparation_step_environment(Some(&cache_root), &shared_step).unwrap();
        assert_eq!(
            environment,
            vec![
                (
                    "AETHYME_PREPARE_CACHE_DIR".into(),
                    cache_root.to_string_lossy().into_owned(),
                ),
                (
                    "AETHYME_PREPARE_PNPM_STORE_DIR".into(),
                    cache_root.join("pnpm-store").to_string_lossy().into_owned(),
                ),
                (
                    "AETHYME_PREPARE_NPM_CACHE_DIR".into(),
                    cache_root.join("npm-cache").to_string_lossy().into_owned(),
                ),
                (
                    "AETHYME_PREPARE_UV_CACHE_DIR".into(),
                    cache_root.join("uv-cache").to_string_lossy().into_owned(),
                ),
                (
                    "AETHYME_PREPARE_PIP_CACHE_DIR".into(),
                    cache_root.join("pip-cache").to_string_lossy().into_owned(),
                ),
            ]
        );
        assert!(environment.iter().all(|(name, _)| !matches!(
            name.as_str(),
            "PNPM_HOME" | "UV_CACHE_DIR" | "CARGO_HOME" | "CARGO_TARGET_DIR"
        )));

        let mut another_step = shared_step.clone();
        another_step.name = "tools".into();
        assert_eq!(
            preparation_step_environment(Some(&cache_root), &another_step).unwrap(),
            environment,
            "steps selecting the same manager reuse its digest-specific store"
        );

        let mut local_config = config();
        let local_step = local_config.steps.remove(0);
        let local_environment =
            preparation_step_environment(Some(&cache_root), &local_step).unwrap();
        assert_eq!(local_environment.len(), 1);
        assert_eq!(
            local_environment[0].0, "AETHYME_PREPARE_CACHE_DIR",
            "unlisted package caches are not exposed to the step"
        );
        assert!(
            preparation_step_environment(None, &shared_step)
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(unix)]
    #[test]
    fn package_cache_environment_rejects_symlink_leaf_without_touching_target() {
        use std::os::unix::fs::symlink;

        let owner = tempfile::tempdir().unwrap();
        let cache_root = owner.path().join("cache");
        let outside = owner.path().join("outside");
        fs::create_dir(&cache_root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("preserve.txt"), b"untouched").unwrap();
        symlink(&outside, cache_root.join("uv-cache")).unwrap();

        let mut step = config().steps.remove(0);
        step.cache = PreparationCachePolicy::RepositoryShared;
        step.shared_package_caches = vec![PreparationPackageCache::Uv];
        assert!(matches!(
            preparation_step_environment(Some(&cache_root), &step),
            Err(PreparationError::SharedPackageCachePathInvalid { .. })
        ));
        assert_eq!(
            fs::read(outside.join("preserve.txt")).unwrap(),
            b"untouched"
        );
        assert!(
            fs::symlink_metadata(cache_root.join("uv-cache"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let file_leaf = cache_root.join("npm-cache");
        fs::write(&file_leaf, b"preserve file").unwrap();
        step.shared_package_caches = vec![PreparationPackageCache::Npm];
        assert!(matches!(
            preparation_step_environment(Some(&cache_root), &step),
            Err(PreparationError::SharedPackageCachePathInvalid { .. })
        ));
        assert_eq!(fs::read(file_leaf).unwrap(), b"preserve file");
    }

    #[cfg(unix)]
    #[test]
    fn selected_shared_cache_alias_reaches_child_environment_alone() {
        let owner = tempfile::tempdir().unwrap();
        let cache_root = owner.path().join("cache");
        fs::create_dir(&cache_root).unwrap();
        let mut step = config().steps.remove(0);
        step.cache = PreparationCachePolicy::RepositoryShared;
        step.shared_package_caches = vec![PreparationPackageCache::Uv];
        let environment = preparation_step_environment(Some(&cache_root), &step).unwrap();
        assert!(cache_root.join("uv-cache").is_dir());

        let child = std::process::Command::new("sh")
            .args([
                "-c",
                "printf '%s|%s' \"$AETHYME_PREPARE_UV_CACHE_DIR\" \"${AETHYME_PREPARE_NPM_CACHE_DIR-unset}\"",
            ])
            .envs(environment)
            .env_remove("AETHYME_PREPARE_NPM_CACHE_DIR")
            .output()
            .unwrap();
        assert!(child.status.success());
        let stdout = String::from_utf8(child.stdout).unwrap();
        assert_eq!(
            stdout,
            format!("{}|unset", cache_root.join("uv-cache").display())
        );
    }

    #[test]
    fn package_cache_opt_in_is_hashed_but_empty_defaults_keep_legacy_serialization() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("lock.file"), "locked").unwrap();
        let mut base = config();
        base.steps[0].cache = PreparationCachePolicy::RepositoryShared;
        base.shared_cache = Some(SharedCacheBudget::default());
        assert!(
            serde_json::to_value(&base).unwrap()["steps"][0]
                .get("shared_package_caches")
                .is_none()
        );

        let base_digest = preparation_digest(root.path(), &base, 1).unwrap();
        let mut uv = base.clone();
        uv.steps[0].shared_package_caches = vec![PreparationPackageCache::Uv];
        let uv_digest = preparation_digest(root.path(), &uv, 1).unwrap();
        assert_ne!(base_digest, uv_digest);
    }

    #[test]
    fn package_cache_names_require_shared_steps_and_reject_unsupported_home_caches() {
        let base = "schema_version = 1\n\
            [[steps]]\n\
            name = \"deps\"\n\
            command = [\"tool\", \"install\"]\n\
            inputs = [\"lock.file\"]\n\
            outputs = [\"vendor/\"]\n\
            shared_package_caches = [\"uv\"]\n";
        assert!(
            parse_config(base).is_err(),
            "worktree-local sharing is refused"
        );

        let shared = format!("{base}cache = \"repository_shared\"\n");
        assert!(parse_config(&shared).is_ok());
        assert!(parse_config(&shared.replace("[\"uv\"]", "[\"uv\", \"uv\"]")).is_err());
        assert!(parse_config(&shared.replace("[\"uv\"]", "[\"cargo_home\"]")).is_err());
    }

    fn managed_profile_config() -> PreparationConfig {
        let mut config = config();
        let mut output_growth_bytes = BTreeMap::new();
        output_growth_bytes.insert("vendor/".into(), 4096);
        config.managed_storage = Some(ManagedPreparationStorageProfile {
            steps: BTreeMap::from([(
                "deps".into(),
                ManagedPreparationStepStorage {
                    output_growth_bytes,
                    shared_cache_growth_bytes: None,
                },
            )]),
        });
        config
    }

    fn shared_budget_config(shared: bool, max_bytes: u64) -> String {
        format!(
            "schema_version = 1\n\
             [[steps]]\n\
             name = \"deps\"\n\
             command = [\"tool\", \"install\"]\n\
             inputs = [\"lock.file\"]\n\
             outputs = [\"vendor/\"]\n\
             cache = \"{}\"\n\
             [shared_cache]\n\
             max_bytes = {max_bytes}\n",
            if shared {
                "repository_shared"
            } else {
                "worktree_local"
            }
        )
    }

    /// A budget on a per-worktree policy reads as a disk bound that is not
    /// being applied, which is the exact belief the field exists to remove.
    /// Refuse it at parse time rather than accepting a silent no-op.
    #[test]
    fn a_cache_budget_without_a_shared_step_is_refused() {
        let error = parse_config(&shared_budget_config(false, 1024))
            .expect_err("a budget on a per-worktree policy is a mistake, not a no-op");
        assert!(
            error.to_string().contains("repository_shared"),
            "the error must name the remedy: {error}"
        );
    }

    #[test]
    fn a_cache_budget_on_a_shared_step_is_accepted() {
        let parsed = parse_config(&shared_budget_config(true, 1024))
            .expect("a budget on a shared store is the supported shape");
        assert_eq!(
            parsed.shared_cache.map(|budget| budget.max_bytes),
            Some(1024)
        );
    }

    #[test]
    fn a_shared_cache_without_a_root_selector_places_automatically_and_keeps_its_digest() {
        let parsed = parse_config(&shared_budget_config(true, 1024)).unwrap();
        let serialized = serde_json::to_value(&parsed).unwrap();
        assert_eq!(
            parsed.shared_cache.expect("declared").root,
            SharedCacheRoot::Auto
        );
        // `auto` serializes as the `host` that omission used to produce, so
        // every existing preparation digest is unchanged.
        assert_eq!(serialized["shared_cache"]["root"], "host");
        let explicit = format!(
            "{}\nroot = \"host\"\n",
            shared_budget_config(true, 1024).trim_end()
        );
        let explicit = parse_config(&explicit).unwrap();
        assert_eq!(
            explicit.shared_cache.as_ref().expect("declared").root,
            SharedCacheRoot::Host
        );
        assert_eq!(serde_json::to_value(&explicit).unwrap(), serialized);
        let auto = format!(
            "{}\nroot = \"auto\"\n",
            shared_budget_config(true, 1024).trim_end()
        );
        assert_eq!(
            parse_config(&auto)
                .unwrap()
                .shared_cache
                .expect("declared")
                .root,
            SharedCacheRoot::Auto
        );
    }

    #[test]
    fn a_worktree_volume_root_selector_keeps_the_default_budget() {
        let source = "schema_version = 1\n\
            [[steps]]\n\
            name = \"deps\"\n\
            command = [\"tool\", \"install\"]\n\
            inputs = [\"lock.file\"]\n\
            outputs = [\"vendor/\"]\n\
            cache = \"repository_shared\"\n\
            [shared_cache]\n\
            root = \"worktree_volume\"\n";
        let parsed = parse_config(source).expect("root selection is independent of the budget");
        let shared_cache = parsed.shared_cache.expect("declared");
        assert_eq!(shared_cache.root, SharedCacheRoot::WorktreeVolume);
        assert_eq!(shared_cache.max_bytes, 8_589_934_592);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn omitted_shared_budget_rotates_all_digest_keys_above_eight_gib() {
        let source = shared_budget_config(true, 0);
        let source = source.split("[shared_cache]").next().unwrap();
        let parsed = parse_config(source).unwrap();
        let budget = parsed
            .shared_cache
            .expect("shared steps receive a default budget");
        assert_eq!(budget.max_bytes, 8_589_934_592);
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("preparation-cache");
        let store = root.join(SHARED_CACHE_TEST_REPOSITORY);
        std::fs::create_dir_all(store.join("old-digest")).unwrap();
        std::fs::create_dir_all(store.join("new-digest")).unwrap();
        // Logical bytes are the documented threshold. Sparse files exercise
        // a real oversized inventory without allocating gigabytes on disk.
        std::fs::File::create(store.join("old-digest/payload"))
            .unwrap()
            .set_len(4_294_967_297)
            .unwrap();
        std::fs::File::create(store.join("new-digest/payload"))
            .unwrap()
            .set_len(4_294_967_297)
            .unwrap();
        let report = shared_cache_budget_at(
            Some(&budget),
            &root,
            SHARED_CACHE_TEST_REPOSITORY,
            "new-digest",
        )
        .unwrap()
        .expect("omitted configuration must not retain unbounded digest keys");
        assert!(report.removed);
        assert_eq!(report.budget_bytes, 8_589_934_592);
        assert!(!store.join("old-digest").exists());
        assert!(!store.join("new-digest").exists());
    }

    #[test]
    fn local_only_preparation_does_not_acquire_a_shared_cache_budget() {
        let source = shared_budget_config(false, 0);
        let source = source.split("[shared_cache]").next().unwrap();
        assert!(parse_config(source).unwrap().shared_cache.is_none());
    }

    /// `0` used to mean "unbounded". The repository store now holds the
    /// shared package store, which must stay reclaimable, so zero means the
    /// default cap.
    #[test]
    fn a_zero_budget_means_the_default_cap() {
        let parsed = parse_config(&shared_budget_config(true, 0)).unwrap();
        let budget = parsed.shared_cache.expect("declared");
        assert_eq!(budget.max_bytes, default_shared_cache_max_bytes());
    }

    /// The low-level recovery primitive can still run without a threshold.
    /// User-facing shared profiles receive the default during parsing.
    #[test]
    fn an_absent_budget_means_no_rotation() {
        assert!(config().shared_cache.is_none());
        let tmp = tempfile::tempdir().unwrap();
        let cache_root = tmp.path().join("preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("big"), vec![0_u8; 4096]).unwrap();
        let report = shared_cache_budget_at(
            None,
            &cache_root,
            SHARED_CACHE_TEST_REPOSITORY,
            "abcdef123456",
        )
        .unwrap();
        assert!(report.is_none(), "no budget must mean no measurement");
        assert!(store.join("big").exists(), "the store must be untouched");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_absent_budget_still_finishes_a_previously_published_rotation() {
        let tmp = tempfile::tempdir().unwrap();
        let fixture_root = tmp.path().canonicalize().unwrap();
        let cache_root = fixture_root.join("preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("payload"), b"old cache").unwrap();
        let cache_root_identity = rotation_debt::DirectoryIdentity::capture(&cache_root).unwrap();
        let store_identity = rotation_debt::DirectoryIdentity::capture(&store).unwrap();
        let debt = rotation_debt::RotationDebt::new(
            SHARED_CACHE_TEST_REPOSITORY,
            &rotation_debt::new_transaction_id(),
            cache_root_identity,
            store_identity,
        )
        .unwrap();
        rotation_debt::publish(&cache_root, debt.clone()).unwrap();
        rotation_debt::retire_original_store(
            &cache_root,
            &rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
                .unwrap()
                .unwrap(),
        )
        .unwrap();

        assert!(
            shared_cache_budget_at(
                None,
                &cache_root,
                SHARED_CACHE_TEST_REPOSITORY,
                "abcdef123456",
            )
            .unwrap()
            .is_none()
        );
        assert!(store.is_dir());
        assert_eq!(fs::read_dir(&store).unwrap().count(), 0);
        assert!(
            rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
                .unwrap()
                .is_none()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_missing_shared_store_is_not_created_by_budget_measurement() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_root = tmp.path().join("preparation-cache");
        std::fs::create_dir(&cache_root).unwrap();
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);

        assert_eq!(directory_bytes(&store).unwrap(), None);
        assert!(
            shared_cache_budget_at(
                Some(&SharedCacheBudget {
                    max_bytes: 1,
                    ..SharedCacheBudget::default()
                }),
                &cache_root,
                SHARED_CACHE_TEST_REPOSITORY,
                "abcdef123456",
            )
            .unwrap()
            .is_none()
        );
        assert!(!store.exists());
    }

    /// Over budget rotates the store and leaves a usable one behind; under
    /// budget measures and does nothing.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_over_budget_shared_store_is_rotated_while_under_budget_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let fixture_root = tmp.path().canonicalize().unwrap();
        let cache_root = fixture_root.join("preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        std::fs::create_dir_all(store.join("nested")).unwrap();
        std::fs::write(store.join("nested/payload"), vec![0_u8; 8192]).unwrap();
        let bytes = directory_bytes(&store).unwrap().unwrap();
        assert!(bytes >= 8192);

        let budget = SharedCacheBudget {
            max_bytes: bytes - 1,
            ..SharedCacheBudget::default()
        };
        let rotation = shared_cache_budget_at(
            Some(&budget),
            &cache_root,
            SHARED_CACHE_TEST_REPOSITORY,
            "abcdef123456",
        )
        .expect("rotation is reported")
        .expect("over budget");
        // The scan stops the moment the running total passes the budget,
        // here on the store's only file, so the size is a lower bound.
        assert_eq!(rotation.bytes_before, None);
        assert_eq!(rotation.observed_bytes_lower_bound, bytes);
        assert_eq!(rotation.budget_bytes, budget.max_bytes);
        assert_eq!(rotation.key, "abcdef123456");
        assert!(rotation.removed, "the retired tree is reclaimed");
        assert!(!rotation.inventory_complete);
        assert_eq!(
            rotation.rotation_reason,
            SharedCacheRotationReason::BudgetExceeded
        );
        assert!(
            store.is_dir() && std::fs::read_dir(&store).unwrap().next().is_none(),
            "rotation must leave an empty, usable store"
        );

        // Under budget: measured, reported as no rotation, store preserved.
        std::fs::write(store.join("payload"), vec![0_u8; 64]).unwrap();
        assert!(
            shared_cache_budget_at(
                Some(&budget),
                &cache_root,
                SHARED_CACHE_TEST_REPOSITORY,
                "abcdef123456",
            )
            .unwrap()
            .is_none()
        );
        assert!(store.join("payload").exists());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_inventory_stopped_under_budget_is_inconclusive_and_keeps_the_store() {
        let tmp = tempfile::tempdir().unwrap();
        let fixture_root = tmp.path().canonicalize().unwrap();
        let cache_root = fixture_root.join("preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("payload"), b"bounded inventory").unwrap();
        let budget = SharedCacheBudget {
            max_bytes: 1_000_000,
            ..SharedCacheBudget::default()
        };
        for (limits, outcome) in [
            (
                SharedCacheScanLimits {
                    max_entries: 0,
                    max_depth: SHARED_CACHE_SCAN_MAX_DEPTH,
                    max_elapsed: Duration::from_secs(5),
                },
                "inconclusive_entry_limit",
            ),
            (
                SharedCacheScanLimits {
                    max_entries: SHARED_CACHE_SCAN_MAX_ENTRIES,
                    max_depth: SHARED_CACHE_SCAN_MAX_DEPTH,
                    max_elapsed: Duration::ZERO,
                },
                "inconclusive_time_limit",
            ),
        ] {
            let (_lines, guard) = captured_activity(Duration::from_secs(3600));
            let rotation = shared_cache_budget_at_with_scan_limits(
                SharedCacheBudgetRequest {
                    budget: Some(&budget),
                    cache_root: &cache_root,
                    resource_db_path: &fixture_root.join(".aethyme-test-host-resources.sqlite3"),
                    repository: SHARED_CACHE_TEST_REPOSITORY,
                    digest: "0123456789ab",
                    expected_root_identity: None,
                    root_binding: None,
                },
                &mut |_| Ok(()),
                limits,
            )
            .unwrap();
            assert_eq!(
                rotation, None,
                "a store too large to measure is not rotated for that alone ({outcome})"
            );
            assert_eq!(
                fs::read(store.join("payload")).unwrap(),
                b"bounded inventory"
            );
            assert!(
                rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
                    .unwrap()
                    .is_none()
            );
            let inventory = guard
                .finish()
                .into_iter()
                .find(|operation| {
                    operation.operation
                        == cache_activity::PreparationCacheOperation::BudgetInventory
                })
                .expect("the inventory is summarized");
            assert_eq!(inventory.outcome, Some(outcome));
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_inventory_stops_as_soon_as_the_store_passes_its_budget_and_rotates() {
        let tmp = tempfile::tempdir().unwrap();
        let fixture_root = tmp.path().canonicalize().unwrap();
        let cache_root = fixture_root.join("preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        for index in 0..20 {
            fs::write(store.join(format!("file-{index}")), vec![0_u8; 100]).unwrap();
        }
        let (_lines, guard) = captured_activity(Duration::from_secs(3600));
        let rotation = shared_cache_budget_at_with_scan_limits(
            SharedCacheBudgetRequest {
                budget: Some(&SharedCacheBudget {
                    max_bytes: 150,
                    ..SharedCacheBudget::default()
                }),
                cache_root: &cache_root,
                resource_db_path: &fixture_root.join(".aethyme-test-host-resources.sqlite3"),
                repository: SHARED_CACHE_TEST_REPOSITORY,
                digest: "0123456789ab",
                expected_root_identity: None,
                root_binding: None,
            },
            &mut |_| Ok(()),
            SharedCacheScanLimits::default(),
        )
        .unwrap()
        .expect("an over-budget store rotates");
        assert!(rotation.removed);
        assert_eq!(
            rotation.rotation_reason,
            SharedCacheRotationReason::BudgetExceeded
        );
        assert_eq!(rotation.bytes_before, None, "the scan stopped early");
        assert!(!rotation.inventory_complete);
        assert_eq!(rotation.observed_bytes_lower_bound, 200);
        assert!(store.is_dir());
        assert_eq!(fs::read_dir(&store).unwrap().count(), 0);
        let summaries = guard.finish();
        let inventory = summaries
            .iter()
            .find(|operation| {
                operation.operation == cache_activity::PreparationCacheOperation::BudgetInventory
            })
            .expect("the inventory is summarized");
        assert_eq!(inventory.outcome, Some("over_budget"));
        assert_eq!(
            inventory.items_done, 2,
            "the scan stopped at the second file"
        );
        assert!(
            summaries.iter().any(|operation| operation.operation
                == cache_activity::PreparationCacheOperation::RotationDrain),
            "{summaries:?}"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn preparation_writer_refuses_a_replaced_captured_cache_root() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_root = tmp.path().join("preparation-cache");
        let original_store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        std::fs::create_dir_all(&original_store).unwrap();
        std::fs::write(original_store.join("payload"), b"original").unwrap();
        let root_identity = rotation_debt::DirectoryIdentity::capture(&cache_root)
            .unwrap()
            .encode()
            .unwrap();
        let original_root = tmp.path().join("preparation-cache-original");
        std::fs::rename(&cache_root, &original_root).unwrap();
        let replacement_store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        std::fs::create_dir_all(&replacement_store).unwrap();
        std::fs::write(replacement_store.join("payload"), b"replacement").unwrap();
        let resource_db = tmp.path().join("host-state/host-resources.db");

        let error = shared_cache_budget_at_with_resource_db_and_identity(
            Some(&SharedCacheBudget {
                max_bytes: 1,
                ..SharedCacheBudget::default()
            }),
            &cache_root,
            &resource_db,
            SHARED_CACHE_TEST_REPOSITORY,
            "0123456789ab",
            Some(&root_identity),
        )
        .expect_err("a replacement root must not receive preparation writes");

        assert!(error.to_string().contains("captured identity"));
        assert_eq!(
            std::fs::read(replacement_store.join("payload")).unwrap(),
            b"replacement"
        );
        assert_eq!(
            std::fs::read(
                original_root
                    .join(SHARED_CACHE_TEST_REPOSITORY)
                    .join("payload")
            )
            .unwrap(),
            b"original"
        );
        assert!(
            !resource_db.exists(),
            "mismatch is rejected before debt journal creation"
        );
    }

    /// The report must not disclose where the store lives: it is host state
    /// outside the repository, and this record reaches JSON output.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_rotation_report_carries_no_host_path() {
        let tmp = tempfile::tempdir().unwrap();
        let fixture_root = tmp.path().canonicalize().unwrap();
        let cache_root = fixture_root.join("host-state/preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("payload"), vec![0_u8; 4096]).unwrap();
        let rotation = shared_cache_budget_at(
            Some(&SharedCacheBudget {
                max_bytes: 1,
                ..SharedCacheBudget::default()
            }),
            &cache_root,
            SHARED_CACHE_TEST_REPOSITORY,
            "0123456789ab",
        )
        .unwrap()
        .unwrap();
        let json = serde_json::to_string(&rotation).unwrap();
        assert!(
            !json.contains(fixture_root.to_string_lossy().as_ref()),
            "rotation report leaked a host path: {json}"
        );
        assert!(!json.contains("preparation-cache"), "{json}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn failed_inventory_progress_never_rotates_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_root = tmp.path().join("cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("payload"), b"preserve").unwrap();
        let mut checks = 0;
        let result = shared_cache_budget_at_with_guard(
            Some(&SharedCacheBudget {
                max_bytes: 1,
                ..SharedCacheBudget::default()
            }),
            &cache_root,
            &tmp.path().join("resources.db"),
            SHARED_CACHE_TEST_REPOSITORY,
            "0123456789ab",
            None,
            None,
            &mut |_| {
                checks += 1;
                if checks == 4 {
                    return Err(PreparationError::LivenessIncomplete {
                        reason: "lease lost".into(),
                    });
                }
                Ok(())
            },
        );
        assert!(matches!(
            result,
            Err(PreparationError::LivenessIncomplete { .. })
        ));
        assert_eq!(checks, 4);
        assert_eq!(fs::read(store.join("payload")).unwrap(), b"preserve");
    }

    /// The debt's volume UUID is recorded when the rotation journals it, so
    /// a crash right after journaling followed by a remount can still be
    /// re-proven. The rotation is stopped at its first lease check after the
    /// journal row exists, before any recovery could backfill the binding.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_journaled_rotation_debt_records_its_volume_uuid_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let cache_root = base.join("cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("payload"), vec![0_u8; 4096]).unwrap();
        let resource_db = base.join("resources.db");
        let journaled = || {
            matches!(
                rotation_journal::probe(&resource_db, &cache_root, None),
                Ok(Some(rotation_journal::JournalProbe::Unknown))
            )
        };
        let result = shared_cache_budget_at_with_guard(
            Some(&SharedCacheBudget {
                max_bytes: 1,
                ..SharedCacheBudget::default()
            }),
            &cache_root,
            &resource_db,
            SHARED_CACHE_TEST_REPOSITORY,
            "0123456789ab",
            None,
            None,
            &mut |_| {
                if journaled() {
                    return Err(PreparationError::LivenessIncomplete {
                        reason: "stop right after journaling".into(),
                    });
                }
                Ok(())
            },
        );
        assert!(matches!(
            result,
            Err(PreparationError::LivenessIncomplete { .. })
        ));
        assert!(journaled(), "the rotation must have journaled its debt");
        assert!(
            rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
                .unwrap()
                .is_none(),
            "stopped before the in-cache witness"
        );
        let identity = rotation_debt::DirectoryIdentity::capture(&cache_root).unwrap();
        let encoded = identity.encode().unwrap();
        let uuid_known = rotation_debt::volume_uuid_for_test(&cache_root);
        let binding = rotation_journal::debt_volume_binding(
            &resource_db,
            &cache_root,
            SHARED_CACHE_TEST_REPOSITORY,
        )
        .unwrap();
        assert_eq!(binding.is_some(), uuid_known.is_some());
        if let Some(binding) = binding {
            assert_eq!(Some(binding.volume_uuid), uuid_known);
            assert_eq!(binding.root_identity, encoded);
            assert_eq!(binding.rule, rotation_journal::ROOT_VOLUME_OBSERVED);
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn failed_post_inventory_lease_check_prevents_rotation() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_root = tmp.path().join("cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("payload"), b"preserve").unwrap();
        fs::write(store.join("second"), b"preserve too").unwrap();
        let mut scanned = false;
        let result = shared_cache_budget_at_with_scan_limits(
            SharedCacheBudgetRequest {
                budget: Some(&SharedCacheBudget {
                    max_bytes: 1,
                    ..SharedCacheBudget::default()
                }),
                cache_root: &cache_root,
                resource_db_path: &tmp.path().join("resources.db"),
                repository: SHARED_CACHE_TEST_REPOSITORY,
                digest: "0123456789ab",
                expected_root_identity: None,
                root_binding: None,
            },
            &mut |force| {
                if force && scanned {
                    return Err(PreparationError::LivenessIncomplete {
                        reason: "lease lost after scan".into(),
                    });
                }
                scanned |= !force;
                Ok(())
            },
            SharedCacheScanLimits {
                max_entries: 1,
                max_depth: SHARED_CACHE_SCAN_MAX_DEPTH,
                max_elapsed: Duration::from_secs(5),
            },
        );
        assert!(scanned);
        assert!(matches!(
            result,
            Err(PreparationError::LivenessIncomplete { .. })
        ));
        assert_eq!(fs::read(store.join("payload")).unwrap(), b"preserve");
        assert_eq!(fs::read(store.join("second")).unwrap(), b"preserve too");
        assert!(
            rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
                .unwrap()
                .is_none()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn shared_cache_inventory_counts_links_without_following_targets_or_cycles() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("store");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(store.join("nested")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(store.join("nested/payload"), b"inside-data").unwrap();
        fs::write(outside.join("large"), vec![0_u8; 128 * 1024]).unwrap();
        symlink(&outside, store.join("external")).unwrap();
        symlink(&store, store.join("cycle")).unwrap();

        let expected = b"inside-data".len() as u64
            + fs::symlink_metadata(store.join("external")).unwrap().len()
            + fs::symlink_metadata(store.join("cycle")).unwrap().len();
        assert_eq!(directory_bytes(&store).unwrap(), Some(expected));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn shared_cache_inventory_refuses_a_symlink_root_without_touching_target() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let link = tmp.path().join("store");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("payload"), b"preserve me").unwrap();
        symlink(&target, &link).unwrap();

        assert!(matches!(
            directory_bytes(&link),
            Err(PreparationError::StorageUnavailable { .. })
        ));
        assert_eq!(fs::read(target.join("payload")).unwrap(), b"preserve me");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn shared_cache_inventory_rejects_root_replaced_after_metadata_check() {
        let temporary = tempfile::tempdir().unwrap();
        let store = temporary.path().join("cache");
        let original = temporary.path().join("cache-original");
        fs::create_dir(&store).unwrap();
        fs::write(store.join("original"), b"x").unwrap();
        let mut replaced = false;

        let result = directory_bytes_fd_relative_with_hook(
            &store,
            SharedCacheScanLimits::default(),
            |target| {
                if matches!(target, SharedCacheScanOpenTarget::Root) && !replaced {
                    fs::rename(&store, &original).unwrap();
                    fs::create_dir(&store).unwrap();
                    fs::write(store.join("replacement"), [0_u8; 64]).unwrap();
                    replaced = true;
                }
            },
        );

        assert!(replaced);
        assert!(matches!(
            result,
            Err(PreparationError::StorageUnavailable { .. })
        ));
        assert_eq!(fs::read(original.join("original")).unwrap(), b"x");
        assert_eq!(fs::metadata(store.join("replacement")).unwrap().len(), 64);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn shared_cache_inventory_rejects_child_replaced_after_lstat() {
        let temporary = tempfile::tempdir().unwrap();
        let store = temporary.path().join("cache");
        let child = store.join("child");
        let original = store.join("child-original");
        fs::create_dir_all(&child).unwrap();
        fs::write(child.join("original"), b"x").unwrap();
        let mut replaced = false;

        let result = directory_bytes_fd_relative_with_hook(
            &store,
            SharedCacheScanLimits::default(),
            |target| {
                if matches!(target, SharedCacheScanOpenTarget::Child) && !replaced {
                    fs::rename(&child, &original).unwrap();
                    fs::create_dir(&child).unwrap();
                    fs::write(child.join("replacement"), [0_u8; 64]).unwrap();
                    replaced = true;
                }
            },
        );

        assert!(replaced);
        assert!(matches!(
            result,
            Err(PreparationError::StorageUnavailable { .. })
        ));
        assert_eq!(fs::read(original.join("original")).unwrap(), b"x");
        assert_eq!(fs::metadata(child.join("replacement")).unwrap().len(), 64);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn shared_cache_inventory_refuses_entry_and_depth_caps() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("store");
        fs::create_dir_all(store.join("nested/deeper")).unwrap();
        fs::write(store.join("one"), b"1").unwrap();
        fs::write(store.join("two"), b"2").unwrap();
        fs::write(store.join("nested/deeper/three"), b"3").unwrap();
        let base = SharedCacheScanLimits {
            max_entries: 100,
            max_depth: SHARED_CACHE_SCAN_MAX_DEPTH,
            max_elapsed: Duration::from_secs(5),
        };

        let entry_limited = directory_bytes_with_limits(
            &store,
            SharedCacheScanLimits {
                max_entries: 2,
                ..base
            },
        );
        assert!(matches!(
            entry_limited,
            Err(PreparationError::StorageUnavailable { .. })
        ));

        let depth_limited = directory_bytes_with_limits(
            &store,
            SharedCacheScanLimits {
                max_depth: 1,
                ..base
            },
        );
        assert!(matches!(
            depth_limited,
            Err(PreparationError::StorageUnavailable { .. })
        ));

        let time_limited = directory_bytes_with_limits(
            &store,
            SharedCacheScanLimits {
                max_elapsed: Duration::ZERO,
                ..base
            },
        );
        assert!(matches!(
            time_limited,
            Err(PreparationError::StorageUnavailable { .. })
        ));

        assert!(matches!(
            directory_inventory_with_progress(
                &store,
                SharedCacheScanLimits {
                    max_entries: 2,
                    ..base
                },
                &mut |_| Ok(()),
            )
            .unwrap(),
            SharedCacheInventory::BoundedIncomplete {
                limit: SharedCacheInventoryLimit::Entries,
                ..
            }
        ));
        assert!(matches!(
            directory_inventory_with_progress(
                &store,
                SharedCacheScanLimits {
                    max_elapsed: Duration::ZERO,
                    ..base
                },
                &mut |_| Ok(()),
            )
            .unwrap(),
            SharedCacheInventory::BoundedIncomplete {
                limit: SharedCacheInventoryLimit::Time,
                ..
            }
        ));
        assert!(matches!(
            directory_inventory_with_progress(
                &store,
                SharedCacheScanLimits {
                    max_depth: 1,
                    ..base
                },
                &mut |_| Ok(()),
            ),
            Err(PreparationError::StorageUnavailable { .. })
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn shared_cache_inventory_fails_closed_on_permission_denied_directory() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("store");
        let denied = store.join("denied");
        fs::create_dir_all(&denied).unwrap();
        fs::write(denied.join("payload"), b"not readable").unwrap();
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();
        let result = directory_bytes(&store);
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o700)).unwrap();

        // SAFETY: geteuid reads the calling process's effective user ID.
        if unsafe { libc::geteuid() } == 0 {
            // Root can bypass mode bits; the production scan still fails
            // closed on the same openat error under an unprivileged caller.
            return;
        }
        assert!(matches!(
            result,
            Err(PreparationError::StorageUnavailable { .. })
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn shared_cache_inventory_refuses_special_files_without_opening_them() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let tmp = tempfile::tempdir().unwrap();
        let cache_root = tmp.path().join("preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("keep"), b"preserve me").unwrap();
        let fifo = store.join("blocked-pipe");
        let fifo_c = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: fifo_c is a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);

        // A budget the regular file cannot pass, so the scan reaches the
        // FIFO instead of stopping early over budget.
        assert!(matches!(
            shared_cache_budget_at(
                Some(&SharedCacheBudget {
                    max_bytes: 1_000_000,
                    ..SharedCacheBudget::default()
                }),
                &cache_root,
                SHARED_CACHE_TEST_REPOSITORY,
                "abcdef123456",
            ),
            Err(PreparationError::StorageUnavailable { .. })
        ));
        assert_eq!(fs::read(store.join("keep")).unwrap(), b"preserve me");
        assert!(fifo.exists());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn incomplete_rotation_refuses_fifo_and_recovers_debt_after_removal() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::FileTypeExt;

        let tmp = tempfile::tempdir().unwrap();
        let fixture_root = tmp.path().canonicalize().unwrap();
        let cache_root = fixture_root.join("preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("keep"), b"preserved until rotation").unwrap();
        let fifo = store.join("blocked-pipe");
        let fifo_c = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // The FIFO appears after the inventory stopped over budget on the
        // regular file and before the rotation removes the store, so only the
        // remover meets it.
        let (_lines, activity) = captured_activity(Duration::from_secs(3600));
        let mut made_fifo = false;
        let refusal = shared_cache_budget_at_with_scan_limits(
            SharedCacheBudgetRequest {
                budget: Some(&SharedCacheBudget {
                    max_bytes: 1,
                    ..SharedCacheBudget::default()
                }),
                cache_root: &cache_root,
                resource_db_path: &fixture_root.join(".aethyme-test-host-resources.sqlite3"),
                repository: SHARED_CACHE_TEST_REPOSITORY,
                digest: "0123456789ab",
                expected_root_identity: None,
                root_binding: None,
            },
            &mut |force| {
                // The first lease check after the inventory started runs once
                // it has stopped: the scan itself only makes unforced calls.
                if force
                    && !made_fifo
                    && cache_activity::last_operation(
                        cache_activity::PreparationCacheOperation::BudgetInventory,
                    )
                    .is_some()
                {
                    // SAFETY: fifo_c is a valid NUL-terminated path.
                    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
                    made_fifo = true;
                }
                Ok(())
            },
            SharedCacheScanLimits::default(),
        )
        .expect_err("the rotation remover must refuse the FIFO");
        assert!(made_fifo);
        drop(activity);
        assert!(
            refusal.to_string().contains("special cache entry"),
            "unexpected refusal: {refusal}"
        );

        let retained = rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
            .unwrap()
            .expect("an interrupted rotation must retain durable debt");
        let retired = cache_root.join(retained.debt.retired_component());
        let retired_fifo = retired.join("blocked-pipe");
        assert!(
            fs::symlink_metadata(&retired_fifo)
                .unwrap()
                .file_type()
                .is_fifo(),
            "the special node must remain intact under the retired tree"
        );
        assert!(
            !store.exists(),
            "the original store has been durably retired"
        );

        fs::remove_file(&retired_fifo).unwrap();
        assert!(
            shared_cache_budget_at(
                None,
                &cache_root,
                SHARED_CACHE_TEST_REPOSITORY,
                "0123456789ab",
            )
            .unwrap()
            .is_none(),
            "retrying must finish prior debt without requiring a budget"
        );
        assert!(store.is_dir());
        assert_eq!(fs::read_dir(&store).unwrap().count(), 0);
        assert!(
            rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
                .unwrap()
                .is_none(),
            "completed recovery must clear its durable debt"
        );
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    #[test]
    fn shared_cache_budget_fails_closed_on_unsupported_platforms() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_root = tmp.path().join("preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("keep"), b"keep").unwrap();

        assert!(matches!(
            shared_cache_budget_at(
                Some(&SharedCacheBudget {
                    max_bytes: 1,
                    ..SharedCacheBudget::default()
                }),
                &cache_root,
                SHARED_CACHE_TEST_REPOSITORY,
                "abcdef123456",
            ),
            Err(PreparationError::StorageUnavailable { .. })
        ));
        assert_eq!(fs::read(store.join("keep")).unwrap(), b"keep");
    }

    #[test]
    fn digest_changes_with_same_named_input_bytes() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("lock.file"), "one").unwrap();
        let one = preparation_digest(root.path(), &config(), 1).unwrap();
        fs::write(root.path().join("lock.file"), "two").unwrap();
        let two = preparation_digest(root.path(), &config(), 1).unwrap();
        assert_ne!(one, two);
    }

    #[test]
    fn streamed_large_input_keeps_the_existing_digest() {
        let root = tempfile::tempdir().unwrap();
        let contents = (0..3 * 1024 * 1024)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        fs::write(root.path().join("lock.file"), &contents).unwrap();
        let config = config();

        // Reproduce the established digest framing using the old whole-file
        // read shape. The streaming implementation must be byte-for-byte
        // compatible so already populated cache keys remain reusable.
        let mut expected = Sha256::new();
        expected.update(PREPARATION_SCHEMA_VERSION.to_le_bytes());
        expected.update(std::env::consts::OS.as_bytes());
        expected.update([0]);
        expected.update(std::env::consts::ARCH.as_bytes());
        expected.update(serde_json::to_vec(&config).unwrap());
        expected.update(b"lock.file");
        expected.update((contents.len() as u64).to_le_bytes());
        expected.update(Sha256::digest(&contents));
        let expected = format!("{:x}", expected.finalize());

        assert_eq!(
            preparation_source_digest(root.path(), &config, 1).unwrap(),
            expected
        );
    }

    #[test]
    fn converting_prepare_toml_to_yaml_keeps_the_source_digest() {
        let text = "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\ninputs = [\"lock.file\"]\noutputs = [\"out/\"]\ncache = \"repository_shared\"\nrequired_for_hooks = false\n";
        let yaml = "schema_version: 1\nsteps:\n  - name: deps\n    command: [sh, -c, 'true']\n    inputs: [lock.file]\n    outputs: [out/]\n    cache: repository_shared\n    required_for_hooks: false\n";
        let digest = |name: &str, body: &str| {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir_all(root.path().join(".aethyme")).unwrap();
            fs::write(root.path().join(".aethyme").join(name), body).unwrap();
            fs::write(root.path().join("lock.file"), b"locked").unwrap();
            let config = load_config(root.path()).unwrap().unwrap();
            preparation_source_digest(root.path(), &config, 1).unwrap()
        };
        assert_eq!(digest("prepare.toml", text), digest("prepare.yaml", yaml));
        assert_eq!(digest("prepare.toml", text), digest("prepare.yml", yaml));
        assert_ne!(
            digest("prepare.toml", text),
            digest("prepare.yaml", &yaml.replace("deps", "other")),
            "content changes still change the digest"
        );
    }

    #[test]
    fn expired_liveness_deadline_refuses_before_reading_large_input() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(".aethyme")).unwrap();
        let text = "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\ninputs = [\"lock.file\"]\noutputs = [\"out/\"]\ncache = \"repository_shared\"\nrequired_for_hooks = false\n";
        assert!(parse_config(text).is_ok(), "fixture config must be valid");
        fs::write(root.path().join(".aethyme/prepare.toml"), text).unwrap();
        fs::write(root.path().join("lock.file"), vec![b'x'; 8 * 1024 * 1024]).unwrap();

        let result =
            current_cache_key_before(root.path(), Some(Instant::now() - Duration::from_millis(1)));

        assert!(matches!(
            result,
            Err(PreparationError::LivenessDeadlineElapsed)
        ));
    }

    #[test]
    fn config_is_language_neutral_and_rejects_traversal() {
        let mut config = config();
        validate_config(&config).unwrap();
        config.steps[0].outputs = vec!["../elsewhere".into()];
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn absent_managed_storage_profile_preserves_legacy_serialization_and_execution_gate() {
        let config = config();
        assert!(config.managed_storage.is_none());
        assert!(
            serde_json::to_value(&config)
                .unwrap()
                .get("managed_storage")
                .is_none()
        );
        let plan = managed_preparation_storage_plan(Path::new("."), &config, None).unwrap();
        assert!(plan.is_none());
        assert!(require_managed_storage_execution_ready(plan.as_ref()).is_ok());
    }

    #[test]
    fn managed_storage_plan_resolves_exact_outputs_and_refuses_before_command_start() {
        use std::cell::Cell;

        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let config = managed_profile_config();
        let plan = managed_preparation_storage_plan(&root, &config, None)
            .unwrap()
            .expect("explicit managed profile produces a plan");

        assert_eq!(plan.worktree_root, root);
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].name, "deps");
        assert_eq!(plan.steps[0].outputs.len(), 1);
        assert_eq!(plan.steps[0].outputs[0].relative_path, Path::new("vendor"));
        assert_eq!(plan.steps[0].outputs[0].absolute_path, root.join("vendor"));
        assert_eq!(plan.steps[0].outputs[0].growth_bytes, 4096);
        assert!(plan.steps[0].shared_cache.is_none());

        let command_started = Cell::new(false);
        let result = require_managed_storage_execution_ready(Some(&plan)).map(|()| {
            command_started.set(true);
        });
        assert!(matches!(
            result,
            Err(PreparationError::ManagedStorageNotReady { paths: 1, steps: 1 })
        ));
        assert!(
            !command_started.get(),
            "the managed-storage guard must stop before a preparation command starts"
        );
    }

    #[test]
    fn managed_shared_cache_plan_uses_the_captured_digest_specific_path() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let cache_root = tempfile::tempdir().unwrap();
        let cache_root = cache_root.path().canonicalize().unwrap();
        let cache_path = cache_root.join("repository").join("digest-prefix");
        let mut config = managed_profile_config();
        config.steps[0].cache = PreparationCachePolicy::RepositoryShared;
        config
            .managed_storage
            .as_mut()
            .unwrap()
            .steps
            .get_mut("deps")
            .unwrap()
            .shared_cache_growth_bytes = Some(8192);

        let plan = managed_preparation_storage_plan(&root, &config, Some(&cache_path))
            .unwrap()
            .expect("explicit managed profile produces a plan");
        let cache = plan.steps[0]
            .shared_cache
            .as_ref()
            .expect("repository-shared step has a bounded cache root");
        assert_eq!(cache.path, cache_path);
        assert_eq!(cache.growth_bytes, 8192);
    }

    #[test]
    fn managed_storage_profile_requires_exact_positive_checked_growth_bounds() {
        let mut missing_step = managed_profile_config();
        missing_step.managed_storage.as_mut().unwrap().steps.clear();
        assert!(validate_config(&missing_step).is_err());

        let mut unknown_step = managed_profile_config();
        unknown_step.managed_storage.as_mut().unwrap().steps.insert(
            "other".into(),
            ManagedPreparationStepStorage {
                output_growth_bytes: BTreeMap::new(),
                shared_cache_growth_bytes: None,
            },
        );
        assert!(validate_config(&unknown_step).is_err());

        let mut missing_output = managed_profile_config();
        missing_output
            .managed_storage
            .as_mut()
            .unwrap()
            .steps
            .get_mut("deps")
            .unwrap()
            .output_growth_bytes
            .clear();
        assert!(validate_config(&missing_output).is_err());

        let mut zero_growth = managed_profile_config();
        zero_growth
            .managed_storage
            .as_mut()
            .unwrap()
            .steps
            .get_mut("deps")
            .unwrap()
            .output_growth_bytes
            .insert("vendor/".into(), 0);
        assert!(validate_config(&zero_growth).is_err());

        let mut unknown_output = managed_profile_config();
        unknown_output
            .managed_storage
            .as_mut()
            .unwrap()
            .steps
            .get_mut("deps")
            .unwrap()
            .output_growth_bytes
            .insert("elsewhere/".into(), 1);
        assert!(validate_config(&unknown_output).is_err());

        let mut shared_growth_without_shared_cache = managed_profile_config();
        shared_growth_without_shared_cache
            .managed_storage
            .as_mut()
            .unwrap()
            .steps
            .get_mut("deps")
            .unwrap()
            .shared_cache_growth_bytes = Some(1);
        assert!(validate_config(&shared_growth_without_shared_cache).is_err());

        let mut missing_shared_growth = managed_profile_config();
        missing_shared_growth.steps[0].cache = PreparationCachePolicy::RepositoryShared;
        assert!(validate_config(&missing_shared_growth).is_err());

        let mut zero_shared_growth = managed_profile_config();
        zero_shared_growth.steps[0].cache = PreparationCachePolicy::RepositoryShared;
        zero_shared_growth
            .managed_storage
            .as_mut()
            .unwrap()
            .steps
            .get_mut("deps")
            .unwrap()
            .shared_cache_growth_bytes = Some(0);
        assert!(validate_config(&zero_shared_growth).is_err());

        let mut overflowing = managed_profile_config();
        overflowing.steps.push(PreparationStep {
            name: "tools".into(),
            command: vec!["tool".into(), "install".into()],
            offline_command: None,
            inputs: Vec::new(),
            outputs: vec![".venv/".into()],
            cache: PreparationCachePolicy::WorktreeLocal,
            shared_package_caches: Vec::new(),
            restore: PreparationRestore::None,
            required_for_hooks: false,
        });
        let profile = overflowing.managed_storage.as_mut().unwrap();
        profile
            .steps
            .get_mut("deps")
            .unwrap()
            .output_growth_bytes
            .insert("vendor/".into(), u64::MAX);
        profile.steps.insert(
            "tools".into(),
            ManagedPreparationStepStorage {
                output_growth_bytes: BTreeMap::from([(".venv/".into(), 1)]),
                shared_cache_growth_bytes: None,
            },
        );
        assert!(validate_config(&overflowing).is_err());
    }

    #[test]
    fn managed_storage_profile_rejects_empty_steps_and_zero_resource_profiles() {
        let mut empty_steps = config();
        empty_steps.steps.clear();
        let empty_profile = ManagedPreparationStorageProfile {
            steps: BTreeMap::new(),
        };
        assert!(matches!(
            validate_managed_storage_profile(&empty_steps, &empty_profile),
            Err(PreparationError::InvalidConfig { .. })
        ));

        let mut zero_outputs = managed_profile_config();
        zero_outputs.steps[0].outputs.clear();
        zero_outputs
            .managed_storage
            .as_mut()
            .unwrap()
            .steps
            .get_mut("deps")
            .unwrap()
            .output_growth_bytes
            .clear();
        let profile = zero_outputs.managed_storage.as_ref().unwrap();
        assert!(matches!(
            validate_managed_storage_profile(&zero_outputs, profile),
            Err(PreparationError::InvalidConfig { .. })
        ));
        assert!(matches!(
            validate_config(&zero_outputs),
            Err(PreparationError::InvalidConfig { .. })
        ));
    }

    #[test]
    fn the_cache_lease_is_renewed_while_the_preparing_thread_is_busy_between_steps() {
        let repository = tempfile::tempdir().unwrap();
        let run_git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(repository.path())
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(repository.path().join(".aethyme")).unwrap();
        std::fs::write(repository.path().join(".gitignore"), "/vendor/\n/target/\n").unwrap();
        std::fs::write(repository.path().join("deps.lock"), "lock\n").unwrap();
        std::fs::write(
            repository.path().join(PREPARATION_CONFIG_RELPATH),
            "schema_version = 1\n\
             [[steps]]\n\
             name = \"install\"\n\
             command = [\"/bin/sh\", \"-c\", \"mkdir -p vendor\"]\n\
             inputs = [\"deps.lock\"]\n\
             outputs = [\"vendor/\"]\n\
             cache = \"repository_shared\"\n\
             [[steps]]\n\
             name = \"build\"\n\
             command = [\"/bin/sh\", \"-c\", \"mkdir -p target\"]\n\
             outputs = [\"target/\"]\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-qm", "fixture"]);

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(repository.path()).unwrap();
        let session = broker.start_worktree("lease keeper", None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        let config = load_config(&worktree)
            .unwrap()
            .expect("fixture declares steps");
        let policy = crate::broker::gate_trust::GatePolicy::from_parts(&[], Some(&config));
        let host_state = storage.options().host_state_dir.unwrap();
        crate::broker::gate_trust::record_trust_for_host_state(
            repository.path(),
            &host_state,
            &[policy.policy_sha256.as_str()],
            "lease keeper fixture",
        )
        .unwrap();
        let db = broker
            .storage_context()
            .host_resource_db_path
            .clone()
            .expect("a shared step uses the host resource database");

        lease_keeper::set_test_interval(Duration::from_millis(50));
        // Before the second step the preparing thread is busy (as in a long
        // census) and nothing on it renews the lease: only a keeper can.
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        before_step_test_hook::set(Box::new({
            let observed = observed.clone();
            let calls = calls.clone();
            let db = db.clone();
            move || {
                calls.set(calls.get() + 1);
                if calls.get() != 2 {
                    return;
                }
                let expiry = || {
                    HostResourceCoordinator::open(&db)
                        .unwrap()
                        .list(false)
                        .unwrap()
                        .into_iter()
                        .find(|lease| {
                            lease
                                .allocations
                                .iter()
                                .any(|allocation| allocation.key.starts_with("preparation_cache"))
                        })
                        .map(|lease| lease.expires_at)
                };
                let before = expiry();
                std::thread::sleep(Duration::from_millis(600));
                observed.borrow_mut().push((before, expiry()));
            }
        }));
        let result = broker.prepare_session(session.id, false, Duration::from_secs(30));
        before_step_test_hook::clear();
        result.unwrap();

        let observed = observed.borrow();
        let [(Some(before), Some(after))] = observed.as_slice() else {
            panic!("the hook did not see the cache lease before the second step: {observed:?}");
        };
        assert!(
            after > before,
            "nothing renewed the cache lease while the preparing thread was busy: \
             expiry {before} then {after}"
        );
    }

    #[test]
    fn prepare_session_opt_in_guard_prevents_command_start() {
        let repository = tempfile::tempdir().unwrap();
        let run_git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(repository.path())
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(repository.path().join(".aethyme")).unwrap();
        std::fs::write(
            repository.path().join(PREPARATION_CONFIG_RELPATH),
            "schema_version = 1\n\
             [[steps]]\n\
             name = \"deps\"\n\
             command = [\"/bin/sh\", \"-c\", \"touch managed-storage-command-started && mkdir -p vendor\"]\n\
             outputs = [\"vendor/\"]\n\
             required_for_hooks = false\n\
             [managed_storage.steps.deps.output_growth_bytes]\n\
             \"vendor/\" = 4096\n",
        )
        .unwrap();
        run_git(&["add", PREPARATION_CONFIG_RELPATH]);
        run_git(&["commit", "-qm", "fixture"]);

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(repository.path()).unwrap();
        let session = broker
            .start_worktree("managed preparation guard", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        let config = load_config(&worktree)
            .unwrap()
            .expect("fixture declares managed preparation");
        let policy = crate::broker::gate_trust::GatePolicy::from_parts(&[], Some(&config));
        let host_state = storage.options().host_state_dir.unwrap();
        crate::broker::gate_trust::record_trust_for_host_state(
            repository.path(),
            &host_state,
            &[policy.policy_sha256.as_str()],
            "managed preparation fixture",
        )
        .unwrap();

        let sentinel = worktree.join("managed-storage-command-started");
        assert!(!sentinel.exists());

        #[cfg(unix)]
        {
            let reservation = match crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                broker.main_root(),
                &worktree,
            )
            .unwrap()
            {
                crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(reservation) => {
                    reservation
                }
                blocked => {
                    panic!("fresh checkout should admit the test reclaimer: {blocked:?}")
                }
            };
            let error = broker
                .prepare_session(session.id, false, Duration::ZERO)
                .expect_err("preparation must refuse while artifact reclamation is reserved");
            assert!(matches!(
                error,
                BrokerOpError::Store(crate::BrokerError::Io { source, .. })
                    if source.kind() == std::io::ErrorKind::WouldBlock
            ));
            assert!(
                !sentinel.exists(),
                "preparation must not dispatch after artifact admission refusal"
            );
            drop(reservation);
        }

        let result = broker.prepare_session(session.id, false, Duration::ZERO);
        assert!(
            !sentinel.exists(),
            "an opted-in preparation command must not start without managed-storage enforcement"
        );
        assert!(matches!(
            result,
            Err(BrokerOpError::Preparation(
                PreparationError::ManagedStorageNotReady { paths: 1, steps: 1 }
            ))
        ));

        #[cfg(unix)]
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                broker.main_root(),
                &worktree,
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn managed_storage_profile_rejects_overlapping_and_symlinked_output_roots() {
        let mut overlapping = managed_profile_config();
        overlapping.steps[0].outputs.push("vendor/nested/".into());
        overlapping
            .managed_storage
            .as_mut()
            .unwrap()
            .steps
            .get_mut("deps")
            .unwrap()
            .output_growth_bytes
            .insert("vendor/nested/".into(), 1);
        assert!(validate_config(&overlapping).is_err());

        let mut duplicate = managed_profile_config();
        duplicate.steps[0].outputs.push("vendor/".into());
        assert!(validate_config(&duplicate).is_err());

        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside = outside.path().canonicalize().unwrap();
        std::os::unix::fs::symlink(&outside, root.join("vendor")).unwrap();
        let error = managed_preparation_storage_plan(&root, &managed_profile_config(), None)
            .expect_err("a symlink in an output path must be refused");
        assert!(matches!(
            error,
            PreparationError::ManagedStorageSymlink { .. }
        ));
    }

    #[test]
    fn managed_storage_toml_requires_integer_bounds_and_rejects_escaped_outputs() {
        let text = "schema_version = 1\n\
             [[steps]]\n\
             name = \"deps\"\n\
             command = [\"tool\", \"install\"]\n\
             outputs = [\"vendor/\"]\n\
             required_for_hooks = false\n\
             [managed_storage.steps.deps]\n\
             [managed_storage.steps.deps.output_growth_bytes]\n\
             \"vendor/\" = 4096\n";
        let parsed = parse_config(text).expect("documented managed-storage shape parses");
        assert_eq!(
            parsed.managed_storage.unwrap().steps["deps"].output_growth_bytes["vendor/"],
            4096
        );
        assert!(parse_config(&text.replace("4096", "1.5")).is_err());

        let mut escaped = managed_profile_config();
        escaped.steps[0].outputs = vec!["../outside".into()];
        let storage = escaped
            .managed_storage
            .as_mut()
            .unwrap()
            .steps
            .get_mut("deps")
            .unwrap();
        storage.output_growth_bytes.clear();
        storage.output_growth_bytes.insert("../outside".into(), 1);
        assert!(validate_config(&escaped).is_err());
    }

    #[test]
    fn symlinked_outputs_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), root.path().join("vendor")).unwrap();
        assert!(matches!(
            missing_outputs(root.path(), &config()),
            Err(PreparationError::SymlinkOutput { .. })
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn timed_out_slice(entries_reclaimed: usize) -> rotation_debt::RecoveryError {
        rotation_debt::RecoveryError {
            source: std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "preparation-cache rotation recovery deadline elapsed",
            ),
            progress: rotation_debt::RecoveryProgress {
                found_debt: true,
                entries_reclaimed,
                ..rotation_debt::RecoveryProgress::default()
            },
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rotation_recovery_slices_continue_while_each_slice_makes_progress() {
        // Each slice can drain only a tenth of the retired store. Before
        // #1236 one slice was the whole attempt, so no attempt could finish.
        let mut remaining = 10_000usize;
        let mut slices = 0usize;
        let mut boundaries = 0usize;
        let recovered = run_rotation_recovery_slices(
            |_deadline, _heartbeat| {
                slices += 1;
                let unlinked = remaining.min(1_000);
                remaining -= unlinked;
                if remaining == 0 {
                    Ok(rotation_debt::RecoveryProgress {
                        found_debt: true,
                        complete: true,
                        bytes_reclaimed: 0,
                        entries_reclaimed: unlinked,
                    })
                } else {
                    Err(timed_out_slice(unlinked))
                }
            },
            &mut |force| {
                if force {
                    boundaries += 1;
                }
                Ok(())
            },
            &mut |_| {},
            SharedCacheRecoveryLimits::default(),
        )
        .expect("recovery that progresses every slice must finish in one call");
        assert!(recovered.complete && recovered.found_debt);
        assert_eq!(recovered.entries_reclaimed, 10_000);
        assert_eq!(slices, 10);
        assert_eq!(boundaries, 9, "the lease is renewed between slices");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rotation_recovery_slices_stop_when_a_slice_makes_no_progress() {
        let mut slices = 0usize;
        let stop = run_rotation_recovery_slices(
            |_deadline, _heartbeat| {
                slices += 1;
                Err(timed_out_slice(if slices == 1 { 7 } else { 0 }))
            },
            &mut |_| Ok(()),
            &mut |_| {},
            SharedCacheRecoveryLimits::default(),
        )
        .expect_err("a stalled slice must stop recovery");
        let RotationRecoveryStop::Incomplete(incomplete) = stop else {
            panic!("expected an incomplete recovery, got {stop:?}");
        };
        assert_eq!(slices, 2);
        assert_eq!(incomplete.entries_reclaimed, 7);
        assert!(matches!(
            incomplete.reason,
            RotationRecoveryStopReason::NoProgress(_)
        ));
        let message = incomplete.describe("3 filesystem entries remain in the retired store");
        assert!(
            message.contains("after unlinking 7 filesystem entries in 2 recovery slice(s)")
                && message.contains("the last recovery slice unlinked nothing")
                && message.contains("progress is kept between attempts")
                && message.ends_with("3 filesystem entries remain in the retired store"),
            "unexpected message: {message}"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rotation_recovery_slices_stop_on_failure_and_at_the_total_limit() {
        let mut slices = 0usize;
        let stop = run_rotation_recovery_slices(
            |_deadline, _heartbeat| {
                slices += 1;
                Err(rotation_debt::RecoveryError {
                    source: std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "rotation debt conflicts with current cache state",
                    ),
                    progress: rotation_debt::RecoveryProgress {
                        entries_reclaimed: 4,
                        ..rotation_debt::RecoveryProgress::default()
                    },
                })
            },
            &mut |_| Ok(()),
            &mut |_| {},
            SharedCacheRecoveryLimits::default(),
        )
        .expect_err("a non-time failure must stop recovery");
        assert_eq!(slices, 1, "a refusal is never retried within one call");
        assert!(matches!(
            stop,
            RotationRecoveryStop::Incomplete(RotationRecoveryIncomplete {
                reason: RotationRecoveryStopReason::Failed(_),
                ..
            })
        ));

        let mut slices = 0usize;
        let stop = run_rotation_recovery_slices(
            |_deadline, _heartbeat| {
                slices += 1;
                Err(timed_out_slice(100))
            },
            &mut |_| Ok(()),
            &mut |_| {},
            SharedCacheRecoveryLimits {
                slice: SHARED_CACHE_RECOVERY_SLICE,
                max_total: Duration::ZERO,
            },
        )
        .expect_err("progressing recovery still stops at its overall ceiling");
        assert_eq!(slices, 1);
        assert!(matches!(
            stop,
            RotationRecoveryStop::Incomplete(RotationRecoveryIncomplete {
                reason: RotationRecoveryStopReason::TotalLimit(..),
                ..
            })
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rotation_recovery_slices_report_a_failed_heartbeat_unchanged() {
        let stop = run_rotation_recovery_slices(
            |_deadline, heartbeat| {
                let source = heartbeat().expect_err("the heartbeat must fail");
                Err(rotation_debt::RecoveryError {
                    source,
                    progress: rotation_debt::RecoveryProgress::default(),
                })
            },
            &mut |_| {
                Err(PreparationError::LivenessIncomplete {
                    reason: "lease renewal refused".into(),
                })
            },
            &mut |_| {},
            SharedCacheRecoveryLimits::default(),
        )
        .expect_err("a failed heartbeat must stop recovery");
        assert!(matches!(
            stop,
            RotationRecoveryStop::Heartbeat(PreparationError::LivenessIncomplete { .. })
        ));
    }

    /// Publish rotation debt for a populated store, as a rotation interrupted
    /// right after journaling its intent leaves it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn interrupted_rotation_fixture(
        directories: usize,
        files_per_directory: usize,
    ) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let fixture_root = tmp.path().canonicalize().unwrap();
        let cache_root = fixture_root.join("preparation-cache");
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        for directory in 0..directories {
            let directory = store.join(format!("package-{directory}"));
            fs::create_dir(&directory).unwrap();
            for file in 0..files_per_directory {
                fs::write(directory.join(format!("file-{file}")), b"cached").unwrap();
            }
        }
        let resource_db = fixture_root.join("host-resources.db");
        fs::File::create(&resource_db).unwrap();
        let root_identity = rotation_debt::DirectoryIdentity::capture(&cache_root).unwrap();
        let store_identity = rotation_debt::DirectoryIdentity::capture(&store).unwrap();
        let debt = rotation_debt::RotationDebt::new(
            SHARED_CACHE_TEST_REPOSITORY,
            &rotation_debt::new_transaction_id(),
            root_identity.clone(),
            store_identity,
        )
        .unwrap();
        rotation_journal::publish(
            &resource_db,
            &cache_root,
            &root_identity.encode().unwrap(),
            SHARED_CACHE_TEST_REPOSITORY,
            &rotation_debt::encode(&debt).unwrap(),
        )
        .unwrap();
        rotation_debt::publish(&cache_root, debt).unwrap();
        (tmp, cache_root, resource_db)
    }

    /// Guard calls a slice gets before its deadline passes. It exceeds the
    /// recovery preamble's own guard calls, so every slice unlinks something.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    const SLOW_SLICE_MUTATIONS: usize = 200;

    /// A heartbeat that lets each slice run out of time after a fixed number
    /// of recovery mutations, so one slice can never drain the whole store.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn slow_slice_heartbeat(
        slice: Duration,
        boundaries: &mut usize,
    ) -> impl FnMut(bool) -> Result<(), PreparationError> + '_ {
        let mut since_boundary = 0usize;
        move |force| {
            if force {
                *boundaries += 1;
                since_boundary = 0;
            } else {
                since_boundary += 1;
                if since_boundary == SLOW_SLICE_MUTATIONS {
                    std::thread::sleep(slice + Duration::from_millis(50));
                }
            }
            Ok(())
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn interrupted_rotation_recovery_converges_when_one_slice_cannot_drain_the_store() {
        let (_tmp, cache_root, resource_db) = interrupted_rotation_fixture(5, 100);
        // Far longer than the recovery preamble (journal and rename fsyncs),
        // so a slice only runs out of time through the heartbeat's sleep.
        let slice = Duration::from_secs(2);
        let mut boundaries = 0usize;
        let mut progress = slow_slice_heartbeat(slice, &mut boundaries);
        let recovered = recover_rotation_debt_with_limits(
            &resource_db,
            &cache_root,
            SHARED_CACHE_TEST_REPOSITORY,
            None,
            None,
            &mut progress,
            SharedCacheRecoveryLimits {
                slice,
                max_total: SHARED_CACHE_RECOVERY_MAX_TOTAL,
            },
        )
        .expect("recovery must finish in one call while every slice makes progress");
        drop(progress);
        assert!(recovered.complete && recovered.found_debt);
        assert!(
            boundaries >= 2,
            "the fixture must need several slices, got {boundaries} boundaries"
        );
        // 500 files, 5 package directories, the retired root and its witness.
        assert!(recovered.entries_reclaimed >= 505);
        let store = cache_root.join(SHARED_CACHE_TEST_REPOSITORY);
        assert!(store.is_dir());
        assert_eq!(fs::read_dir(&store).unwrap().count(), 0);
        assert!(
            rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
                .unwrap()
                .is_none()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn incomplete_rotation_recovery_reports_what_remains_and_resumes() {
        let (_tmp, cache_root, resource_db) = interrupted_rotation_fixture(5, 100);
        // Far longer than the recovery preamble (journal and rename fsyncs),
        // so a slice only runs out of time through the heartbeat's sleep.
        let slice = Duration::from_secs(2);
        let mut boundaries = 0usize;
        let mut progress = slow_slice_heartbeat(slice, &mut boundaries);
        let error = recover_rotation_debt_with_limits(
            &resource_db,
            &cache_root,
            SHARED_CACHE_TEST_REPOSITORY,
            None,
            None,
            &mut progress,
            SharedCacheRecoveryLimits {
                slice,
                max_total: Duration::ZERO,
            },
        )
        .expect_err("a zero ceiling stops after the first slice");
        drop(progress);
        let retained = rotation_debt::read(&cache_root, SHARED_CACHE_TEST_REPOSITORY)
            .unwrap()
            .expect("incomplete recovery keeps its durable debt");
        let retired = cache_root.join(retained.debt.retired_component());
        fn count(path: &Path) -> usize {
            1 + fs::read_dir(path)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    if entry.file_type().unwrap().is_dir() {
                        count(&entry.path())
                    } else {
                        1
                    }
                })
                .sum::<usize>()
        }
        let remaining = count(&retired);
        assert!(remaining > 1 && remaining < 507, "remaining: {remaining}");
        let message = error.to_string();
        assert!(
            message.contains("in 1 recovery slice(s)")
                && message.contains("recovery limit")
                && message.contains("progress is kept between attempts")
                && message.contains(&format!(
                    "{remaining} filesystem entries remain in the retired store"
                )),
            "unexpected message: {message}"
        );
        let records = recovery_state::read_records(&resource_db, now_ms());
        assert_eq!(records.len(), 1, "records: {records:?}");
        let stalled = &records[0];
        assert_eq!(
            stalled.state,
            recovery_state::RotationRecoveryState::Stalled
        );
        assert_eq!(stalled.cache_root, cache_root);
        assert_eq!(stalled.repository, SHARED_CACHE_TEST_REPOSITORY);
        assert_eq!(
            stalled.retired_generation.as_deref(),
            Some(retained.debt.retired_component())
        );
        assert_eq!(stalled.attempts, 1);
        assert_eq!(stalled.remaining_entries, Some(remaining as u64));
        assert!(!stalled.remaining_entries_is_lower_bound);
        assert!(stalled.last_progress_at_ms.is_some());
        let unlinked_first = stalled.entries_unlinked_total;
        assert!(unlinked_first > 0);
        assert!(
            stalled
                .last_stop_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("recovery limit"))
        );

        let recovered = recover_rotation_debt(
            &resource_db,
            &cache_root,
            SHARED_CACHE_TEST_REPOSITORY,
            None,
            None,
            &mut |_| Ok(()),
        )
        .expect("the next attempt resumes on what remains");
        assert!(recovered.complete);
        assert_eq!(recovered.entries_reclaimed, remaining);
        assert!(!retired.exists());
        let complete = &recovery_state::read_records(&resource_db, now_ms())[0];
        assert_eq!(
            complete.state,
            recovery_state::RotationRecoveryState::Complete
        );
        assert_eq!(complete.attempts, 2);
        assert_eq!(complete.remaining_entries, Some(0));
        assert_eq!(
            complete.entries_unlinked_total,
            unlinked_first + remaining as u64,
            "unlinked entries accumulate across attempts"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn bounded_tree_count_reports_whether_it_is_complete() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("tree");
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::write(root.join("nested/file"), b"x").unwrap();
        fs::write(root.join("file"), b"x").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            count_tree_entries_bounded(&root, 100, deadline).unwrap(),
            (4, true)
        );
        assert_eq!(
            count_tree_entries_bounded(&root, 2, deadline).unwrap(),
            (2, false)
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[allow(clippy::type_complexity)]
    fn captured_activity(
        interval: Duration,
    ) -> (
        std::rc::Rc<std::cell::RefCell<Vec<String>>>,
        cache_activity::ActivityGuard,
    ) {
        let lines = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink_lines = std::rc::Rc::clone(&lines);
        let guard = cache_activity::install_with(
            None,
            "repository",
            1,
            interval,
            Box::new(move |line: &str| sink_lines.borrow_mut().push(line.to_owned())),
        );
        (lines, guard)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rotation_recovery_reports_its_cumulative_progress_while_the_lease_is_held() {
        let (lines, guard) = captured_activity(Duration::ZERO);
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::RotationDrain,
            None,
            true,
        );
        let mut remaining = 3_000usize;
        run_rotation_recovery_slices(
            |_deadline, heartbeat| {
                heartbeat().unwrap();
                let unlinked = remaining.min(1_000);
                remaining -= unlinked;
                if remaining == 0 {
                    Ok(rotation_debt::RecoveryProgress {
                        found_debt: true,
                        complete: true,
                        bytes_reclaimed: 0,
                        entries_reclaimed: unlinked,
                    })
                } else {
                    Err(timed_out_slice(unlinked))
                }
            },
            &mut |_| {
                cache_activity::tick();
                Ok(())
            },
            &mut |_| {},
            SharedCacheRecoveryLimits::default(),
        )
        .expect("progressing recovery completes");
        let summaries = guard.finish();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].items_done, 3_000);
        let lines = lines.borrow();
        for expected in ["1000 entries unlinked", "2000 entries unlinked"] {
            assert!(
                lines.iter().any(|line| line.contains(expected)),
                "no progress line with {expected:?}: {lines:?}"
            );
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_budget_inventory_reports_entries_and_bytes_as_it_measures() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("store");
        fs::create_dir_all(store.join("nested")).unwrap();
        for index in 0..20 {
            fs::write(store.join("nested").join(format!("f{index}")), b"1234").unwrap();
        }
        let (lines, guard) = captured_activity(Duration::ZERO);
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::BudgetInventory,
            None,
            true,
        );
        let inventory = directory_inventory_with_progress(
            &store,
            SharedCacheScanLimits::default(),
            &mut |_| {
                cache_activity::tick();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(inventory, SharedCacheInventory::Complete { bytes: 80 });
        let summaries = guard.finish();
        assert_eq!(summaries[0].items_done, 21, "one directory and 20 files");
        assert!(
            lines.borrow().iter().any(|line| line
                .contains("measuring the shared cache against its budget")
                && line.contains("entries measured")
                && line.contains("bytes")),
            "{:?}",
            lines.borrow()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_root_identity_refusal_names_its_recovery_path_and_other_stops_do_not() {
        let refused = RotationRecoveryIncomplete {
            entries_reclaimed: 0,
            slices: 1,
            elapsed: Duration::ZERO,
            reason: RotationRecoveryStopReason::Failed(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid rotation journal: preparation cache root identity differs from its \
                 durable journal (root_volume_reproof_refused: volume UUID differs)",
            )),
        };
        let reason =
            refused.refusal_reason("no in-cache rotation record names the remaining store");
        assert!(reason.contains("; next: "), "{reason}");
        assert!(
            reason.contains("aethyme broker advanced resources pressure --json"),
            "{reason}"
        );
        assert!(reason.contains("mount the original volume"), "{reason}");
        assert!(
            reason.contains("remove that preparation cache root"),
            "{reason}"
        );
        assert!(
            reason.contains("Never edit the host journal by hand"),
            "{reason}"
        );
        assert!(reason.contains("debt_volume_reproof_refused"), "{reason}");

        // The real journal refusal, not a copy of its text.
        let tmp = tempfile::tempdir().unwrap();
        let fixture_root = tmp.path().canonicalize().unwrap();
        let resource_db = fixture_root.join("host-resources.db");
        let cache_root = fixture_root.join("preparation-cache");
        fs::create_dir(&cache_root).unwrap();
        rotation_journal::publish(
            &resource_db,
            &cache_root,
            b"recorded-root",
            SHARED_CACHE_TEST_REPOSITORY,
            b"pending-debt",
        )
        .unwrap();
        let journal_refusal = rotation_journal::load(
            &resource_db,
            &cache_root,
            b"replacement-root",
            SHARED_CACHE_TEST_REPOSITORY,
        )
        .unwrap_err();
        let real = RotationRecoveryIncomplete {
            entries_reclaimed: 0,
            slices: 1,
            elapsed: Duration::ZERO,
            reason: RotationRecoveryStopReason::Failed(journal_refusal),
        };
        assert!(
            real.refusal_reason("no in-cache rotation record names the remaining store")
                .contains("; next: "),
            "the journal's own refusal must be recognized"
        );

        let stalled = RotationRecoveryIncomplete {
            entries_reclaimed: 7,
            slices: 2,
            elapsed: Duration::ZERO,
            reason: RotationRecoveryStopReason::NoProgress(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "deadline elapsed",
            )),
        };
        let reason = stalled.refusal_reason("3 filesystem entries remain in the retired store");
        assert!(!reason.contains("; next: "), "{reason}");
    }

    #[test]
    fn a_waiting_prepare_says_what_the_holder_is_doing() {
        let with_holder = shared_cache_wait_notice(
            Duration::from_secs(600),
            "exclusive key is held by lease abc",
            Some("the holder, session 4 (pid 9), is removing the rotated shared cache".into()),
        );
        assert!(
            with_holder.starts_with("waiting up to 600s"),
            "{with_holder}"
        );
        assert!(with_holder.contains("exclusive key is held by lease abc"));
        assert!(with_holder.contains("the holder, session 4 (pid 9)"));
        let unreported = shared_cache_wait_notice(Duration::from_secs(600), "held", None);
        assert!(
            unreported.contains("has not reported its current work"),
            "{unreported}"
        );
    }

    #[test]
    fn the_command_metric_attributes_a_rotation_and_each_held_operation() {
        let report = PreparationReport {
            schema_version: PREPARATION_REPORT_SCHEMA_VERSION,
            session_id: 1,
            digest: "0123456789abcdef".into(),
            state: PreparationState::Current,
            offline: false,
            shared_cache_coordinated: true,
            shared_cache_wait_ms: 5,
            shared_cache_mode: Some(SharedCacheMode::Exclusive),
            shared_cache_rotation: Some(SharedCacheRotation {
                key: "0123456789ab".into(),
                budget_bytes: 8,
                bytes_before: None,
                observed_bytes_lower_bound: 3,
                bytes_after: 0,
                removed: true,
                inventory_complete: false,
                rotation_reason: SharedCacheRotationReason::InventoryEntryLimit,
            }),
            shared_cache_operations: vec![
                cache_activity::PreparationCacheOperationSummary {
                    operation: cache_activity::PreparationCacheOperation::BudgetInventory,
                    detail: None,
                    elapsed_ms: 9_000,
                    items_done: 100_001,
                    bytes_observed: Some(9_000_000_000),
                    outcome: Some("over_budget"),
                },
                cache_activity::PreparationCacheOperationSummary {
                    operation: cache_activity::PreparationCacheOperation::RotationDrain,
                    detail: None,
                    elapsed_ms: 208_000,
                    items_done: 141_558,
                    bytes_observed: None,
                    outcome: None,
                },
            ],
            shared_cache_background_measurement: Some(
                cache_measurement::SharedCacheBackgroundMeasurementReport {
                    decided_by: None,
                    queued: Some("inconclusive_time_limit".into()),
                },
            ),
            steps: Vec::new(),
            cache_outcome: PreparationCacheOutcome::hit(),
            package_store: None,
            install_slot: None,
            next_action: "continue".into(),
        };
        let details = report.metric_details();
        assert_eq!(
            details["preparation"]["shared_cache_background_measurement"]["queued"],
            "inconclusive_time_limit"
        );
        let preparation = &details["preparation"];
        assert_eq!(preparation["shared_cache_mode"], "exclusive");
        assert_eq!(
            preparation["shared_cache_rotation"]["rotation_reason"],
            "inventory_entry_limit"
        );
        assert_eq!(
            preparation["shared_cache_operations"][1]["operation"],
            "rotation_drain"
        );
        assert_eq!(
            preparation["shared_cache_operations"][1]["elapsed_ms"],
            208_000
        );
        assert_eq!(
            preparation["shared_cache_operations"][1]["items_done"],
            141_558
        );
        assert_eq!(
            preparation["shared_cache_operations"][0]["outcome"],
            "over_budget"
        );

        let quiet = PreparationReport {
            shared_cache_rotation: None,
            shared_cache_operations: Vec::new(),
            shared_cache_background_measurement: None,
            ..report
        };
        assert!(
            quiet
                .metric_details()
                .get("preparation")
                .and_then(|preparation| preparation.get("shared_cache_background_measurement"))
                .is_none()
        );
        let details = quiet.metric_details();
        assert!(
            details["preparation"]
                .get("shared_cache_rotation")
                .is_none()
        );
        assert!(
            details["preparation"]
                .get("shared_cache_operations")
                .is_none()
        );
    }

    #[test]
    fn only_the_next_due_inventory_retries_a_full_timeout_with_a_shorter_limit() {
        let due = 1 + SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS;
        let matching = Some("root:store:128:1");
        let limit = |stamp, timeout: Option<&str>, now| {
            retry_scan_limits("root:store:128", stamp, now, |expected| {
                timeout == Some(expected)
            })
            .max_elapsed
        };
        assert_eq!(limit(Some("1"), matching, due), Duration::from_secs(10));
        for (stamp, timeout, now) in [
            (None, matching, due),
            (Some("invalid"), matching, due),
            (Some("1"), None, due),
            (Some("1"), Some("root:other:128:1"), due),
            (Some("1"), Some("root:store:64:1"), due),
            (Some("1"), matching, due - 1),
            (
                Some("1"),
                matching,
                1 + SHARED_CACHE_BUDGET_CHECK_OVERDUE_MS,
            ),
            // A second timeout on the short retry does not renew the hint.
            (Some("2"), matching, due + 1),
        ] {
            assert_eq!(limit(stamp, timeout, now), SHARED_CACHE_SCAN_MAX_ELAPSED);
        }
    }

    #[test]
    fn repeated_inconclusive_budget_checks_become_status_advice_and_reset() {
        let tmp = tempfile::tempdir().unwrap();
        let run_git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(tmp.path())
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&["init", "-q", "-b", "main"]);
        std::fs::write(tmp.path().join("README.md"), "fixture\n").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-qm", "fixture"]);
        let mut broker = Broker::open(tmp.path()).unwrap();
        let inventory = |outcome: &'static str| cache_activity::PreparationCacheOperationSummary {
            operation: cache_activity::PreparationCacheOperation::BudgetInventory,
            detail: None,
            elapsed_ms: 30_000,
            items_done: 420_000,
            bytes_observed: Some(3_000_000_000),
            outcome: Some(outcome),
        };
        for _ in 1..SHARED_CACHE_INVENTORY_INCONCLUSIVE_ADVICE_AFTER {
            broker.record_shared_cache_inventory_outcome(&inventory("inconclusive_time_limit"));
            assert!(broker.shared_cache_inventory_inconclusive().is_none());
        }
        broker.record_shared_cache_inventory_outcome(&inventory("inconclusive_time_limit"));
        let record = broker
            .shared_cache_inventory_inconclusive()
            .expect("repeated inconclusive checks are surfaced");
        assert_eq!(
            record.consecutive,
            SHARED_CACHE_INVENTORY_INCONCLUSIVE_ADVICE_AFTER
        );
        assert_eq!(record.entries_seen, 420_000);
        let advice = broker.status(now_ms()).unwrap().advice;
        assert!(
            advice
                .iter()
                .any(|row| row.id == "preparation.shared-cache-budget-inconclusive"),
            "{advice:?}"
        );

        broker.record_shared_cache_inventory_outcome(&inventory("within_budget"));
        assert!(broker.shared_cache_inventory_inconclusive().is_none());
    }
}
