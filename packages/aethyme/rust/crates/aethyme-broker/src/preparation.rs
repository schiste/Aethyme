//! Repository-declared, explicit dependency preparation for broker worktrees.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::ffi::{CStr, CString};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::ffi::OsStrExt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::fs::MetadataExt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Broker, BrokerOpError, HostResourceCoordinator, HostResourceKind, HostResourceRequest,
    HostResourceRequirement,
};

#[path = "preparation_cache_activity.rs"]
pub(crate) mod cache_activity;
#[path = "preparation_cache_measurement.rs"]
pub(crate) mod cache_measurement;
#[path = "preparation_install_cap.rs"]
pub(crate) mod install_cap;
#[path = "preparation_install_history.rs"]
mod install_history;
#[path = "preparation_lease_keeper.rs"]
mod lease_keeper;
#[path = "preparation_outcome_recovery.rs"]
mod outcome_recovery;
#[path = "preparation_output_share.rs"]
pub(crate) mod output_share;
#[path = "preparation_package_store.rs"]
pub(crate) mod package_store;
#[path = "preparation_recovery_state.rs"]
pub(crate) mod recovery_state;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "preparation_rotation_debt.rs"]
pub(crate) mod rotation_debt;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[path = "preparation_rotation_debt_unsupported.rs"]
pub(crate) mod rotation_debt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "preparation_rotation_journal.rs"]
pub(crate) mod rotation_journal;
#[path = "preparation_step_output.rs"]
pub(crate) mod step_output;
#[path = "preparation_step_snapshot.rs"]
pub(crate) mod step_snapshot;

pub const PREPARATION_CONFIG_RELPATH: &str = ".aethyme/prepare.toml";
pub const PREPARATION_SCHEMA_VERSION: u32 = 1;
pub const PREPARATION_REPORT_SCHEMA_VERSION: u32 = 2;
/// Long enough that two renewals may be lost to a locked host database. A
/// holder that died is reclaimed by its process id, not by this expiry.
const PREPARATION_LEASE_TTL_SECONDS: u64 = 120;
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

/// The cache lease is already ticking while a preparation waits for a slot.
/// Match the step heartbeat cadence using the lease's actual expiration,
/// including time spent setting up the package store before joining the queue.
fn renew_cache_for_install_slot(
    coordinator: Option<&mut HostResourceCoordinator>,
    grant: Option<&mut crate::HostResourceGrant>,
    now: i64,
) -> Result<(), crate::HostResourceError> {
    let Some(grant) = grant else { return Ok(()) };
    let remaining_ms = grant.lease.expires_at.saturating_sub(now);
    let renewal_floor_ms = (PREPARATION_LEASE_TTL_SECONDS * 2 / 3 * 1000) as i64;
    if remaining_ms > renewal_floor_ms {
        return Ok(());
    }
    let _span = crate::phase_telemetry::span("install_slot_cache_renewal");
    let coordinator = coordinator.ok_or_else(|| {
        crate::HostResourceError::InvalidRequest(
            "cache coordinator unavailable during install slot admission".into(),
        )
    })?;
    match coordinator.renew(
        &grant.lease.lease_id,
        grant.lease.generation,
        &grant.ownership_token,
        PREPARATION_LEASE_TTL_SECONDS,
    ) {
        Ok(lease) => grant.lease = lease,
        // The lease is still ours; the next check renews it.
        Err(error) if error.is_busy() && remaining_ms > 0 => {
            crate::phase_telemetry::add("install_slot_cache_renewal_busy", Duration::ZERO);
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

/// Keep the recovery reserve observable while a preparation command is running.
/// This is cooperative pressure detection, not a byte quota: a filesystem call
/// may stall and a writer may consume space between observations.
struct PreparationHeartbeat {
    next_storage_check: Instant,
    next_renewal: Instant,
}

impl PreparationHeartbeat {
    fn new(now: Instant) -> Self {
        Self {
            next_storage_check: now,
            next_renewal: now + Duration::from_secs(PREPARATION_LEASE_TTL_SECONDS / 3),
        }
    }

    fn tick(
        &mut self,
        now: Instant,
        storage: impl FnOnce() -> Result<(), PreparationError>,
        renew: impl FnOnce() -> Result<(), PreparationError>,
    ) -> Result<(), BrokerOpError> {
        if now >= self.next_storage_check {
            storage()?;
            self.next_storage_check = now + PREPARATION_STORAGE_CHECK_INTERVAL;
        }
        if now >= self.next_renewal {
            renew()?;
            self.next_renewal = now + Duration::from_secs(PREPARATION_LEASE_TTL_SECONDS / 3);
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PreparationError {
    #[error("preparation configuration at {path} is invalid: {reason}")]
    InvalidConfig { path: String, reason: String },
    #[error("preparation input {path:?} is missing or is not a regular file")]
    InvalidInput { path: String },
    #[error(
        "preparation output {path:?} is a symlink; cross-worktree dependency links are forbidden"
    )]
    SymlinkOutput { path: String },
    #[error("managed preparation storage path {path:?} contains a symlink component")]
    ManagedStorageSymlink { path: PathBuf },
    #[error(
        "managed preparation storage declares {paths} path(s) across {steps} step(s), but reservation and root adoption are not wired yet; no preparation command was started. Retry after managed-storage enforcement is available"
    )]
    ManagedStorageNotReady { paths: usize, steps: usize },
    #[error(
        "runtime executable for {name:?} is unavailable; install the declared tool, then retry `aethyme broker submit prepare --session {session_id}`"
    )]
    RuntimeProbe { name: String, session_id: i64 },
    #[error(
        "offline preparation requires step {step:?}, but it has no offline_command and the prepared state is not current"
    )]
    OfflineUnavailable { step: String },
    #[error(
        "preparation step {step:?} failed with exit {exit_code:?}; inspect its output{output_log}, then retry `aethyme broker submit prepare --session {session_id}`"
    )]
    StepFailed {
        step: String,
        exit_code: Option<i32>,
        session_id: i64,
        /// ` (last lines: <path>)` naming the step output log, or empty.
        output_log: String,
    },
    #[error(
        "preparation command supervision is unavailable: {reason}; no repository command was started"
    )]
    SupervisorUnavailable { reason: String },
    #[error(
        "preparation command result for session {session_id} could not be confirmed after dispatch: {reason}; process cleanup was verified, but command effects may have occurred. Inspect the worktree before retrying"
    )]
    CommandOutcomeUnknown { session_id: i64, reason: String },
    #[error(
        "preparation for session {session_id} could not verify process cleanup: {reason}; its state remains in progress and any shared-cache lease was not released"
    )]
    CleanupUnknown { session_id: i64, reason: String },
    #[error(
        "preparation for session {session_id} is already in progress or has unresolved cleanup; inspect its preparation status and host lease before retrying"
    )]
    PriorPreparationIncomplete { session_id: i64 },
    #[error(
        "preparation step {step:?} did not produce declared outputs: {paths}; retry after fixing the repository command"
    )]
    MissingOutputs { step: String, paths: String },
    #[error("preparation state i/o at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("preparation state at {path} is invalid: {reason}")]
    InvalidState { path: String, reason: String },
    #[error("preparation cache liveness deadline elapsed")]
    LivenessDeadlineElapsed,
    #[error("preparation cache liveness could not be verified: {reason}")]
    LivenessIncomplete { reason: String },
    #[error("dependency preparation storage at {path} is unavailable: {reason}")]
    StorageUnavailable { path: PathBuf, reason: String },
    #[error("shared package-cache directory {path:?} is unsafe: {reason}")]
    SharedPackageCachePathInvalid { path: PathBuf, reason: String },
    #[error(
        "no host install slot for session {session_id}: {holders} of {limit} preparation install(s) are running and none finished within {waited_ms} ms ({reason}); {next_action}"
    )]
    InstallSlotUnavailable {
        session_id: i64,
        limit: u32,
        holders: usize,
        waited_ms: u64,
        timed_out: bool,
        reason: String,
        next_action: String,
    },
    #[error(transparent)]
    HostResource(#[from] crate::HostResourceError),
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PreparationConfig {
    pub schema_version: u32,
    #[serde(default)]
    pub runtimes: Vec<RuntimeProbe>,
    pub steps: Vec<PreparationStep>,
    /// Budget for the repository-shared store. Shared steps receive an 8 GiB
    /// rotation threshold when this section is absent or sets zero.
    #[serde(default)]
    pub shared_cache: Option<SharedCacheBudget>,
    /// Opt-in declared growth bounds for managed preparation outputs. The
    /// profile is intentionally separate from `shared_cache.max_bytes`, which
    /// remains a rotation threshold rather than a write quota.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_storage: Option<ManagedPreparationStorageProfile>,
}

/// Explicit per-step growth declarations for worktree outputs and the
/// repository-shared preparation cache. Each configured output must match one
/// output already declared by its preparation step.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManagedPreparationStorageProfile {
    pub steps: BTreeMap<String, ManagedPreparationStepStorage>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManagedPreparationStepStorage {
    /// Maximum declared growth for each exact path in `PreparationStep.outputs`.
    #[serde(default)]
    pub output_growth_bytes: BTreeMap<String, u64>,
    /// Maximum growth in the digest-specific shared cache for this step.
    /// Required exactly when the step uses `repository_shared`.
    #[serde(default)]
    pub shared_cache_growth_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ManagedPreparationStoragePlan {
    worktree_root: PathBuf,
    steps: Vec<ManagedPreparationStepStoragePlan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ManagedPreparationStepStoragePlan {
    name: String,
    outputs: Vec<ManagedPreparationOutputPlan>,
    shared_cache: Option<ManagedPreparationCachePlan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ManagedPreparationOutputPlan {
    relative_path: PathBuf,
    absolute_path: PathBuf,
    growth_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ManagedPreparationCachePlan {
    path: PathBuf,
    growth_bytes: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeProbe {
    pub name: String,
    pub command: Vec<String>,
}

/// How a step reuses the outputs an earlier session's identical preparation
/// left in the repository's package store (see `preparation_step_snapshot`).
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreparationRestore {
    /// Every session runs the step. The default.
    #[default]
    None,
    /// Clone the outputs from a snapshot and skip the command. For outputs
    /// that are complete and relocatable.
    Clone,
    /// Clone the outputs from a snapshot, then still run the command over
    /// them. For outputs that embed their own path, which the command's own
    /// frozen install repairs.
    Seed,
}

impl PreparationRestore {
    fn is_none(&self) -> bool {
        *self == Self::None
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreparationCachePolicy {
    WorktreeLocal,
    RepositoryShared,
}

/// A package-manager content or download cache that a preparation command may
/// explicitly route into the repository-shared preparation cache.
///
/// These names only expose broker-owned paths through `AETHYME_PREPARE_*`
/// variables. They do not set package-manager environment variables or rewrite
/// commands; the repository's command remains responsible for selecting the
/// path so caller settings keep their normal precedence.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum PreparationPackageCache {
    Pnpm,
    Npm,
    Uv,
    Pip,
}

impl PreparationPackageCache {
    /// Every manager, in declaration order.
    const ALL: [Self; 4] = [Self::Pnpm, Self::Npm, Self::Uv, Self::Pip];

    fn directory_name(self) -> &'static str {
        match self {
            Self::Pnpm => "pnpm-store",
            Self::Npm => "npm-cache",
            Self::Uv => "uv-cache",
            Self::Pip => "pip-cache",
        }
    }

    fn environment_variable(self) -> &'static str {
        match self {
            Self::Pnpm => "AETHYME_PREPARE_PNPM_STORE_DIR",
            Self::Npm => "AETHYME_PREPARE_NPM_CACHE_DIR",
            Self::Uv => "AETHYME_PREPARE_UV_CACHE_DIR",
            Self::Pip => "AETHYME_PREPARE_PIP_CACHE_DIR",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharedCacheRoot {
    /// The default: the host cache root when it shares the checkout's
    /// volume, otherwise the worktree-volume root, so package managers can
    /// clone or hard-link from the store instead of copying across volumes.
    /// An explicit operator root always wins.
    #[default]
    Auto,
    Host,
    WorktreeVolume,
}

/// `auto` serializes as `host`. The preparation digest hashes the parsed
/// configuration and has never keyed the cache location (an operator root
/// override moves it as well); omitting `root` used to serialize `host`, and
/// must keep every existing digest unchanged.
fn serialize_shared_cache_root<S: serde::Serializer>(
    root: &SharedCacheRoot,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match root {
        SharedCacheRoot::Auto => SharedCacheRoot::Host.serialize(serializer),
        other => other.serialize(serializer),
    }
}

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
const SHARED_CACHE_USER_UNITS: u32 = 60;

/// How long a completed budget check stands before a sharing preparation
/// takes the cache alone to repeat it, if the cache happens to be free.
const SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS: i64 = 60 * 60 * 1000;

/// Past this age every sharing preparation waits for the cache alone, so a
/// host that is never idle still measures its cache once a day.
const SHARED_CACHE_BUDGET_CHECK_OVERDUE_MS: i64 = 24 * 60 * 60 * 1000;

/// Bounds for the unfinished-rotation probe a sharing preparation runs once
/// it holds its share of the cache.
const SHARED_CACHE_ROTATION_PROBE_BUDGET: Duration = Duration::from_secs(2);
const SHARED_CACHE_ROTATION_PROBE_MAX_ENTRIES: usize = 4096;

/// When a cache root's last budget check completed, in the repository's
/// broker metadata; the suffix is a digest of the cache root.
const SHARED_CACHE_BUDGET_CHECKED_KEY_PREFIX: &str =
    "preparation.shared_cache_budget_checked_at_ms.";

fn default_shared_cache_max_concurrent() -> u32 {
    1
}

fn is_default_shared_cache_max_concurrent(value: &u32) -> bool {
    *value == default_shared_cache_max_concurrent()
}

/// How a preparation holds the repository's shared cache.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharedCacheMode {
    /// Alone: no other preparation, sweep or rotation runs meanwhile.
    Exclusive,
    /// Alongside other preparations, per `[shared_cache] max_concurrent`.
    Shared,
}

impl SharedCacheMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exclusive => "exclusive",
            Self::Shared => "shared",
        }
    }
}

/// Why a preparation that could share the cache holds it alone instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExclusiveNeed {
    /// A rotation is unfinished or its state is unknown: nothing may run
    /// against the store until it is recovered.
    Recovery,
    /// The budget check is due and the cache was free.
    BudgetCheckDue,
    /// The budget check is a day late; this preparation waited for it.
    BudgetCheckOverdue,
}

impl ExclusiveNeed {
    fn phase(self) -> &'static str {
        match self {
            Self::Recovery => "shared_cache_exclusive_for_recovery",
            Self::BudgetCheckDue => "shared_cache_exclusive_for_budget_check",
            Self::BudgetCheckOverdue => "shared_cache_exclusive_for_overdue_budget_check",
        }
    }
}

fn budget_check_need(last_checked_ms: Option<i64>, now_ms: i64) -> Option<ExclusiveNeed> {
    let age = match last_checked_ms {
        Some(checked) => now_ms.saturating_sub(checked),
        // Never checked by a sharing-aware broker: measure at the first
        // free moment rather than making this preparation wait.
        None => SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS,
    };
    if age >= SHARED_CACHE_BUDGET_CHECK_OVERDUE_MS {
        Some(ExclusiveNeed::BudgetCheckOverdue)
    } else if age >= SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS {
        Some(ExclusiveNeed::BudgetCheckDue)
    } else {
        None
    }
}

fn shared_cache_budget_checked_key(cache_root: &Path) -> String {
    let digest = hash_text(&cache_root.to_string_lossy());
    format!("{SHARED_CACHE_BUDGET_CHECKED_KEY_PREFIX}{}", &digest[..12])
}

fn is_resource_contention(error: &crate::HostResourceError) -> bool {
    matches!(
        error,
        crate::HostResourceError::Conflict { code, .. } if code == "resource_contention"
    )
}

/// Name the remedy when ordinary contention outlasted the `--wait` budget.
///
/// The bare conflict ("exclusive key is held by lease ...") reads like a fault
/// and left callers guessing whether to retry. The code and conflicts are kept
/// so the exit class stays "resource contention"; a dead holder or a policy
/// mismatch already carries its own remedy and passes through unchanged.
fn shared_cache_wait_exhausted(
    error: crate::HostResourceError,
    wait: Duration,
) -> PreparationError {
    match error {
        crate::HostResourceError::Conflict {
            code,
            message,
            conflicts,
        } if code == "resource_contention" => {
            crate::phase_telemetry::add("shared_cache_wait_exhausted", wait);
            crate::HostResourceError::Conflict {
                code,
                message: format!(
                    "{message}; the shared preparation cache stayed busy for the whole {}s \
                     --wait budget and nothing was prepared: rerun the same prepare command \
                     to keep waiting, or pass a longer --wait",
                    wait.as_secs()
                ),
                conflicts,
            }
            .into()
        }
        error => error.into(),
    }
}

/// Take the repository's shared cache for one preparation.
///
/// `sharing` is the repository's opt-in. Without it, and whenever the cache
/// has work that must not overlap a running step, the preparation holds the
/// cache alone. `rotation_unsettled` runs only while a share is held: nothing
/// can publish a rotation meanwhile, so "no debt" stays true until release.
/// `holder_activity` says what the current holder reports doing, for the
/// waiting notice.
fn acquire_preparation_cache(
    coordinator: &mut HostResourceCoordinator,
    request_for: &dyn Fn(SharedCacheMode) -> Result<HostResourceRequest, PreparationError>,
    sharing: bool,
    budget_check: Option<ExclusiveNeed>,
    wait: Duration,
    rotation_unsettled: &mut dyn FnMut() -> bool,
    holder_activity: &dyn Fn() -> Option<String>,
) -> Result<
    (
        crate::HostResourceGrant,
        SharedCacheMode,
        Option<ExclusiveNeed>,
    ),
    PreparationError,
> {
    let deadline = Instant::now() + wait;
    let mut reclaims = 0;
    loop {
        // The first attempt gets the caller's budget unchanged, so the wait
        // it announces is the one that was asked for; a retry after a reclaim
        // gets what is left of it.
        let remaining = if reclaims == 0 {
            wait
        } else {
            deadline.saturating_duration_since(Instant::now())
        };
        let attempt = acquire_preparation_cache_once(
            coordinator,
            request_for,
            sharing,
            budget_check,
            remaining,
            &mut *rotation_unsettled,
            holder_activity,
        );
        match attempt {
            Err(PreparationError::HostResource(error))
                if reclaims < DEAD_HOLDER_RECLAIMS_PER_PREPARATION
                    && reclaim_dead_cache_holders(coordinator, &error) =>
            {
                reclaims += 1;
            }
            attempt => return attempt,
        }
    }
}

/// [`acquire_preparation_cache`], waiting past `--wait` for as long as the
/// holder is another session making progress (its live activity record,
/// `holder`), bounded by [`outcome_recovery::SHARED_CACHE_FOLLOW_MAX`].
///
/// One session's 30-minute install used to fail every other session's
/// prepare after 60 s, and their agents retried in a loop (one polled
/// `prepare status` 31 times). Waiting for the fill and then taking the
/// cache reuses what the holder just stored. When it does give up, the
/// refusal carries a structured `retry_prepare` action with
/// `retry_after_seconds`.
#[allow(clippy::too_many_arguments)]
fn acquire_preparation_cache_following_holder(
    coordinator: &mut HostResourceCoordinator,
    request_for: &dyn Fn(SharedCacheMode) -> Result<HostResourceRequest, PreparationError>,
    sharing: bool,
    budget_check: Option<ExclusiveNeed>,
    wait: Duration,
    rotation_unsettled: &mut dyn FnMut() -> bool,
    holder_activity: &dyn Fn() -> Option<String>,
    holder: &dyn Fn() -> Option<cache_activity::PreparationCacheActivity>,
    session_id: i64,
) -> Result<
    (
        crate::HostResourceGrant,
        SharedCacheMode,
        Option<ExclusiveNeed>,
    ),
    PreparationError,
> {
    let started = Instant::now();
    let mut followed = false;
    loop {
        let attempt = acquire_preparation_cache(
            coordinator,
            request_for,
            sharing,
            budget_check,
            wait,
            &mut *rotation_unsettled,
            holder_activity,
        );
        let contended = matches!(
            &attempt,
            Err(PreparationError::HostResource(error)) if is_resource_contention(error)
        );
        if !contended {
            if followed {
                crate::phase_telemetry::add("shared_cache_waited_for_fill", started.elapsed());
            }
            return attempt;
        }
        let current = holder();
        match outcome_recovery::follow_holder_decision(
            wait,
            started.elapsed(),
            current.as_ref(),
            now_ms(),
        ) {
            outcome_recovery::FollowDecision::Follow { line } => {
                followed = true;
                crate::phase_telemetry::add("shared_cache_followed_holder", Duration::ZERO);
                eprintln!("{line}");
            }
            outcome_recovery::FollowDecision::GiveUp => {
                if followed {
                    crate::phase_telemetry::add(
                        "shared_cache_waited_for_fill_gave_up",
                        started.elapsed(),
                    );
                }
                crate::session_auto_close::set_refusal_action(
                    outcome_recovery::busy_cache_retry_action(session_id, current.as_ref()),
                );
                return attempt;
            }
        }
    }
}

/// A preparation reclaims at most this many dead holders before it reports
/// the conflict. One is the expected case; the bound only stops a loop.
const DEAD_HOLDER_RECLAIMS_PER_PREPARATION: u32 = 3;

/// Release the preparation-cache leases this conflict names whose holder
/// process is gone, and say whether any was released.
///
/// A preparation that was killed (a closed agent tab, a timeout, a crash)
/// never releases its lease, and waiting cannot. Until 2026-11-12 every later
/// preparation in the repository then refused and asked for `resources
/// reconcile`, which adds no information: the broker had already proven the
/// holder gone. Only a lease that holds nothing but this cache is released
/// here; gate build caches and every other resource keep the reviewed path.
fn reclaim_dead_cache_holders(
    coordinator: &mut HostResourceCoordinator,
    error: &crate::HostResourceError,
) -> bool {
    let crate::HostResourceError::Conflict { conflicts, .. } = error else {
        return false;
    };
    let named = conflicts
        .iter()
        .filter(|conflict| conflict.code == "orphaned_holder" && conflict.kind == "exclusive_key")
        .filter_map(|conflict| conflict.owning_lease.as_deref());
    let Ok(leases) = coordinator.list(false) else {
        return false;
    };
    let mut reclaimed = false;
    for lease_id in named {
        let Some(lease) = leases.iter().find(|lease| lease.lease_id == lease_id) else {
            continue;
        };
        let only_this_cache = !lease.allocations.is_empty()
            && lease.allocations.iter().all(|allocation| {
                matches!(
                    allocation.key.as_str(),
                    "preparation_cache" | "preparation_cache_users"
                )
            });
        if !only_this_cache {
            continue;
        }
        if let Ok(Some(released)) = coordinator.reconcile_dead_holder(lease_id, lease.generation) {
            crate::phase_telemetry::add("shared_cache_dead_holder_reclaimed", Duration::ZERO);
            eprintln!(
                "reclaimed the shared preparation cache from lease {} (generation {}): its \
                 holder process {} is gone",
                released.lease_id,
                released.generation,
                released
                    .holder_pid
                    .map_or_else(|| "unknown".to_string(), |pid| pid.to_string()),
            );
            reclaimed = true;
        }
    }
    reclaimed
}

/// One attempt of [`acquire_preparation_cache`].
fn acquire_preparation_cache_once(
    coordinator: &mut HostResourceCoordinator,
    request_for: &dyn Fn(SharedCacheMode) -> Result<HostResourceRequest, PreparationError>,
    sharing: bool,
    budget_check: Option<ExclusiveNeed>,
    wait: Duration,
    rotation_unsettled: &mut dyn FnMut() -> bool,
    holder_activity: &dyn Fn() -> Option<String>,
) -> Result<
    (
        crate::HostResourceGrant,
        SharedCacheMode,
        Option<ExclusiveNeed>,
    ),
    PreparationError,
> {
    let _span = crate::phase_telemetry::span("shared_cache_acquire");
    let deadline = Instant::now() + wait;
    let mut next_notice = Instant::now();
    let mut notice = |message: &str| {
        // Keeps this waiter's own record fresh for `prepare status`.
        cache_activity::tick();
        let now = Instant::now();
        if now >= next_notice {
            eprintln!(
                "{}",
                shared_cache_wait_notice(wait, message, holder_activity())
            );
            next_notice = now + SHARED_CACHE_WAIT_NOTICE_INTERVAL;
        }
    };
    let alone = |coordinator: &mut HostResourceCoordinator,
                 notice: &mut dyn FnMut(&str)|
     -> Result<crate::HostResourceGrant, PreparationError> {
        let request = request_for(SharedCacheMode::Exclusive)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        coordinator
            .acquire_with_wait(&request, remaining, notice)
            .map_err(|error| shared_cache_wait_exhausted(error, wait))
    };
    if !sharing {
        return Ok((
            alone(coordinator, &mut notice)?,
            SharedCacheMode::Exclusive,
            None,
        ));
    }
    match budget_check {
        Some(need @ ExclusiveNeed::BudgetCheckOverdue) => {
            return Ok((
                alone(coordinator, &mut notice)?,
                SharedCacheMode::Exclusive,
                Some(need),
            ));
        }
        Some(need) => {
            // Only if nothing else is using the cache right now: the check
            // can wait for a quieter moment, this preparation should not.
            match coordinator.acquire(&request_for(SharedCacheMode::Exclusive)?) {
                Ok(grant) => return Ok((grant, SharedCacheMode::Exclusive, Some(need))),
                Err(error) if is_resource_contention(&error) => {}
                Err(error) => return Err(error.into()),
            }
        }
        None => {}
    }
    let request = request_for(SharedCacheMode::Shared)?;
    let grant = coordinator
        .acquire_with_wait(&request, wait, &mut notice)
        .map_err(|error| shared_cache_wait_exhausted(error, wait))?;
    let unsettled = {
        let _span = crate::phase_telemetry::span("shared_cache_rotation_probe");
        rotation_unsettled()
    };
    if !unsettled {
        return Ok((grant, SharedCacheMode::Shared, None));
    }
    coordinator.release(
        &grant.lease.lease_id,
        grant.lease.generation,
        &grant.ownership_token,
    )?;
    Ok((
        alone(coordinator, &mut notice)?,
        SharedCacheMode::Exclusive,
        Some(ExclusiveNeed::Recovery),
    ))
}

/// Trade a preparation's exclusive hold of a sharing repository's cache for
/// a share, once the work that needed it alone (recovery, the budget check, a
/// rotation) is done and before any step runs.
///
/// Until 2026-11-23 a preparation that took the cache alone for the hourly
/// budget check kept it alone through its own install steps, which are what
/// every sharing preparation runs anyway. On the busiest repository those
/// steps were 85-90% of each exclusive hold (40-270 s), and every preparation
/// that arrived meanwhile waited for them.
///
/// The coordinator has no atomic downgrade, so the exclusive grant is
/// released and a share requested like any sharing preparation's: through
/// the wait queue (reclaiming dead holders as the first acquisition does),
/// then the unfinished-rotation probe under the share. Nothing has linked
/// from or written to the store yet, so the gap between the two grants is
/// harmless. If the probe cannot rule out a rotation another holder left
/// unfinished in that gap, the share is traded back for the cache alone,
/// exactly as a sharing preparation's first acquisition does, and the caller
/// recovers before any step runs.
///
/// Each acquisition here waits at least [`SHARED_CACHE_DOWNGRADE_WAIT_FLOOR`],
/// whatever is left of the caller's `--wait`: the preparation already did
/// the work that needed the cache alone, and failing it because another
/// holder slipped into the gap (with `--wait 0s`, any holder) would waste
/// that work. Whatever grant is held when this returns, success or error,
/// is in `grant`, for the caller to release. Returns the wait spent and the
/// mode held.
fn downgrade_preparation_cache(
    coordinator: &mut HostResourceCoordinator,
    grant: &mut Option<crate::HostResourceGrant>,
    request_for: &dyn Fn(SharedCacheMode) -> Result<HostResourceRequest, PreparationError>,
    wait: Duration,
    rotation_unsettled: &mut dyn FnMut() -> bool,
    holder_activity: &dyn Fn() -> Option<String>,
) -> Result<(Duration, SharedCacheMode), PreparationError> {
    let _span = crate::phase_telemetry::span("shared_cache_downgrade");
    let started = Instant::now();
    let wait = wait.max(SHARED_CACHE_DOWNGRADE_WAIT_FLOOR);
    if wait == SHARED_CACHE_DOWNGRADE_WAIT_FLOOR {
        crate::phase_telemetry::add("shared_cache_downgrade_wait_floor", Duration::ZERO);
    }
    let deadline = started + wait;
    release_held_grant(coordinator, grant)?;
    let mut next_notice = Instant::now();
    let mut notice = |message: &str| {
        cache_activity::tick();
        let now = Instant::now();
        if now >= next_notice {
            eprintln!(
                "{}",
                shared_cache_wait_notice(wait, message, holder_activity())
            );
            next_notice = now + SHARED_CACHE_WAIT_NOTICE_INTERVAL;
        }
    };
    *grant = Some(acquire_reclaiming_dead_holders(
        coordinator,
        &request_for(SharedCacheMode::Shared)?,
        deadline,
        wait,
        &mut notice,
    )?);
    let unsettled = {
        let _span = crate::phase_telemetry::span("shared_cache_rotation_probe");
        rotation_unsettled()
    };
    if !unsettled {
        crate::phase_telemetry::add("shared_cache_downgraded_to_shared", Duration::ZERO);
        return Ok((started.elapsed(), SharedCacheMode::Shared));
    }
    crate::phase_telemetry::add("shared_cache_downgrade_found_rotation", Duration::ZERO);
    release_held_grant(coordinator, grant)?;
    *grant = Some(acquire_reclaiming_dead_holders(
        coordinator,
        &request_for(SharedCacheMode::Exclusive)?,
        deadline,
        wait,
        &mut notice,
    )?);
    Ok((started.elapsed(), SharedCacheMode::Exclusive))
}

/// The least a downgrade's acquisitions wait, not counted against `--wait`.
const SHARED_CACHE_DOWNGRADE_WAIT_FLOOR: Duration = Duration::from_secs(10);

/// Release the grant `grant` holds, if any. On failure the grant stays in
/// `grant`, so the caller's best-effort release still sees it.
fn release_held_grant(
    coordinator: &mut HostResourceCoordinator,
    grant: &mut Option<crate::HostResourceGrant>,
) -> Result<(), PreparationError> {
    if let Some(held) = grant.as_ref() {
        coordinator.release(
            &held.lease.lease_id,
            held.lease.generation,
            &held.ownership_token,
        )?;
        grant.take();
    }
    Ok(())
}

/// Acquire `request` by `deadline`, releasing dead holders of this cache
/// on the way, as [`acquire_preparation_cache`] does.
fn acquire_reclaiming_dead_holders(
    coordinator: &mut HostResourceCoordinator,
    request: &HostResourceRequest,
    deadline: Instant,
    announced_wait: Duration,
    notice: &mut dyn FnMut(&str),
) -> Result<crate::HostResourceGrant, PreparationError> {
    let _span = crate::phase_telemetry::span("shared_cache_downgrade_wait");
    let mut reclaims = 0;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match coordinator.acquire_with_wait(request, remaining, &mut *notice) {
            Ok(grant) => return Ok(grant),
            Err(error)
                if reclaims < DEAD_HOLDER_RECLAIMS_PER_PREPARATION
                    && reclaim_dead_cache_holders(coordinator, &error) =>
            {
                reclaims += 1;
            }
            Err(error) => return Err(shared_cache_wait_exhausted(error, announced_wait)),
        }
    }
}

/// The line a waiting prepare repeats: what it waits for and, when the
/// holder reports it, what the holder is doing.
fn shared_cache_wait_notice(wait: Duration, conflict: &str, holder: Option<String>) -> String {
    let holder = holder.unwrap_or_else(|| {
        "the holder has not reported its current work: it may be an older broker or a \
         cache sweep, or it has been inside one filesystem call for more than 90 s"
            .into()
    });
    format!(
        "waiting up to {}s for the shared preparation cache ({conflict}); {holder}; \
         `--wait 0s` fails fast instead",
        wait.as_secs()
    )
}

fn default_shared_cache_max_bytes() -> u64 {
    8 * 1024 * 1024 * 1024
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

fn default_cache_policy() -> PreparationCachePolicy {
    PreparationCachePolicy::WorktreeLocal
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PreparationStep {
    pub name: String,
    pub command: Vec<String>,
    #[serde(default)]
    pub offline_command: Option<Vec<String>>,
    #[serde(default)]
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    #[serde(default = "default_cache_policy")]
    pub cache: PreparationCachePolicy,
    /// Explicit package-manager cache paths made available to this step.
    /// Commands must opt in by using the corresponding `AETHYME_PREPARE_*`
    /// variable; package-manager environment variables are never overridden.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_package_caches: Vec<PreparationPackageCache>,
    /// Reuse another session's identical outputs by clone. Needs
    /// `cache = "repository_shared"` and outputs that are whole directories
    /// (a trailing `/`). Omitted from the serialized configuration when
    /// unset, which keeps existing preparation digests.
    #[serde(default, skip_serializing_if = "PreparationRestore::is_none")]
    pub restore: PreparationRestore,
    #[serde(default)]
    pub required_for_hooks: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreparationState {
    NotConfigured,
    Required,
    Current,
    Stale,
    InProgress,
    /// A record still says `in_progress`, but the host lease its preparer
    /// held for the whole run has been released: nobody is preparing. Like
    /// `failed`, it may be retried.
    Interrupted,
    Failed,
    Invalid,
}

impl PreparationState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotConfigured => "not_configured",
            Self::Required => "required",
            Self::Current => "current",
            Self::Stale => "stale",
            Self::InProgress => "in_progress",
            Self::Interrupted => "interrupted",
            Self::Failed => "failed",
            Self::Invalid => "invalid",
        }
    }
}

/// What an automatic close asks about a session's preparation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreparationActivity {
    /// No record, or one that says the last preparation ended.
    Idle,
    InProgress,
    /// The declaration cannot be read or does not validate.
    Invalid,
}

#[cfg(test)]
thread_local! {
    /// Preparation keys computed on this thread (each hashes every input).
    pub(crate) static SOURCE_DIGESTS_COMPUTED: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

#[derive(Debug, Clone, Serialize)]
pub struct PreparationStatus {
    pub schema_version: u32,
    pub session_id: i64,
    pub state: PreparationState,
    pub expected_digest: Option<String>,
    pub recorded_digest: Option<String>,
    pub source_digest: Option<String>,
    pub recorded_source_digest: Option<String>,
    pub missing_outputs: Vec<String>,
    pub hook_required: bool,
    pub reason: String,
    pub next_action: Option<String>,
    /// Whether `next_action` is `aethyme broker submit prepare` and the
    /// repository's `[authorization] prepare_session_worktrees` grants it, so
    /// an agent may run it without asking. False when there is no action, or
    /// the action is anything else.
    pub authorized_by_policy: bool,
    /// What a running preparation of this session is doing while it holds
    /// the shared cache, from its live activity record; absent when nothing
    /// is running or the holder stopped reporting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_operation: Option<cache_activity::PreparationCacheActivity>,
    /// While this session waits for the shared cache: the holder's session
    /// and what it reports doing; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<PreparationCacheWaitingOn>,
    /// The repository's background measurement of its shared cache: a
    /// pending request and the last conclusive result, which the next budget
    /// check decides from while it is fresh. Absent when none was queued.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_cache_background_measurement:
        Option<cache_measurement::SharedCacheMeasurementStatus>,
    /// What this session's last recorded preparation used for package
    /// storage: the store path and key components, the runtimes the digest
    /// keyed on, the import the volume supports and the free-space change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_store: Option<package_store::PackageStoreReport>,
    /// The runtime identities and probe outputs this session's last recorded
    /// preparation was keyed on.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub runtimes: Vec<package_store::RuntimeIdentity>,
    /// While a preparation runs or waits for another session's: when to
    /// read this status again, so an agent schedules one read instead of
    /// polling. Absent when nothing is running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreparationStepResult {
    pub name: String,
    pub exit_code: Option<i32>,
    pub succeeded: bool,
    /// Elapsed wall time for this step, including execution supervision.
    pub duration_ms: u64,
    /// Best effort: the worktree volume's free-space drop during this step.
    /// Other writers on the volume add to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_bytes_allocated: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreparationReport {
    pub schema_version: u32,
    pub session_id: i64,
    pub digest: String,
    pub state: PreparationState,
    pub offline: bool,
    pub shared_cache_coordinated: bool,
    /// Wall time spent acquiring the shared cache grant.
    pub shared_cache_wait_ms: u64,
    /// How the shared cache was held; absent when no step shares it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_cache_mode: Option<SharedCacheMode>,
    /// Set when a complete over-budget measurement or a bounded inventory
    /// limit triggers a completed shared-store rotation.
    /// Additive and `None` in the overwhelmingly common case.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_cache_rotation: Option<SharedCacheRotation>,
    /// Each operation run while the shared cache was held (recovery, budget
    /// inventory, rotation drain, steps), with its wall time and item count.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shared_cache_operations: Vec<cache_activity::PreparationCacheOperationSummary>,
    /// Set when this prepare's budget decision came from a background
    /// measurement, or when it queued one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_cache_background_measurement:
        Option<cache_measurement::SharedCacheBackgroundMeasurementReport>,
    pub steps: Vec<PreparationStepResult>,
    /// Whether the checkout was already prepared for the current key (a
    /// hit, no command ran) and, on a miss, why the key did not match.
    pub cache_outcome: PreparationCacheOutcome,
    /// The package store this preparation used, its key, the import the
    /// volume supports, and the volume's free-space change; absent when no
    /// step shares the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_store: Option<package_store::PackageStoreReport>,
    /// The host install slot the steps ran under: the host limit, where it
    /// came from, the wait and the other installs running. Absent when no
    /// step ran or the host resource database is unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_slot: Option<install_cap::InstallSlotReport>,
    pub next_action: String,
}

impl PreparationReport {
    /// The command metric's `preparation` object. It carries what ran while
    /// the shared cache was held, so a long hold is attributed in the metric
    /// row itself: the rotation and its reason, and each operation's time.
    pub(crate) fn metric_details(&self) -> serde_json::Value {
        let mut preparation = serde_json::json!({
            "shared_cache_coordinated": self.shared_cache_coordinated,
            "shared_cache_wait_ms": self.shared_cache_wait_ms,
            "shared_cache_mode": self.shared_cache_mode.map(|mode| mode.as_str()),
            "steps": self.steps,
            "cache_outcome": self.cache_outcome,
        });
        if let Some(slot) = &self.install_slot {
            preparation["install_slot"] = serde_json::json!(slot);
        }
        if let Some(rotation) = &self.shared_cache_rotation {
            preparation["shared_cache_rotation"] = serde_json::json!(rotation);
        }
        if !self.shared_cache_operations.is_empty() {
            preparation["shared_cache_operations"] =
                serde_json::json!(self.shared_cache_operations);
        }
        if let Some(background) = &self.shared_cache_background_measurement {
            preparation["shared_cache_background_measurement"] = serde_json::json!(background);
        }
        if let Some(store) = &self.package_store {
            preparation["package_store"] = serde_json::json!(store);
        }
        serde_json::json!({ "preparation": preparation })
    }
}

/// Whether a preparation found its checkout current for the key it computed.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PreparationCacheOutcome {
    pub hit: bool,
    /// On a miss: the preparation state before this run and why; a runtime
    /// whose probe output or executable changed is named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miss_reason: Option<String>,
}

impl PreparationCacheOutcome {
    fn hit() -> Self {
        Self {
            hit: true,
            miss_reason: None,
        }
    }

    fn miss(status: &PreparationStatus) -> Self {
        Self {
            hit: false,
            miss_reason: Some(format!("{}: {}", status.state.as_str(), status.reason)),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct PreparationRecord {
    schema_version: u32,
    session_id: i64,
    state: PreparationState,
    digest: String,
    source_digest: String,
    started_at: i64,
    completed_at: Option<i64>,
    failed_step: Option<String>,
    exit_code: Option<i32>,
    host_lease_id: Option<String>,
    host_lease_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    package_store: Option<package_store::PackageStoreReport>,
    /// The runtime probes this preparation ran, with their executables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runtimes: Vec<package_store::RuntimeIdentity>,
    /// Each configured step's wall time and how it ended, in configuration
    /// order; steps after a failure are `skipped`. Absent in records written
    /// before it existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steps: Vec<PreparationStepTiming>,
}

/// One configured step's timing, for the command metric's
/// `preparation_steps` attachment and the preparation record. Plain strings,
/// every field defaulted, so a record written by a newer binary with another
/// outcome still reads.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
struct PreparationStepTiming {
    /// The step's 0-based position in `.aethyme/prepare.toml` `[[steps]]`.
    index: usize,
    name: String,
    /// `repository_shared` or `worktree_local`.
    cache: String,
    /// `online` or `offline`: which configured command the step used;
    /// `skipped` when the step was not reached. For `error` and `unknown` it
    /// names the command the step would run, not proof that it spawned.
    mode: String,
    duration_ms: u64,
    /// `ok`, `failed` or `timed_out`: how the step's command ended, judged by
    /// its exit alone (the ownership audit's verdict is reported by the
    /// guarded exec, not here; a step whose command succeeded but whose
    /// outputs are missing is `ok` and the record's `failed_step` names it).
    /// `error`: the broker failed the step without a command result.
    /// `unknown`: the command's outcome or cleanup could not be established.
    /// `skipped`: the step was not reached.
    outcome: String,
}

impl PreparationStepTiming {
    fn ran(
        index: usize,
        step: &PreparationStep,
        offline: bool,
        elapsed: Duration,
        outcome: &'static str,
    ) -> Self {
        Self {
            index,
            name: step.name.clone(),
            cache: preparation_cache_kind(step.cache).into(),
            mode: if offline { "offline" } else { "online" }.into(),
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            outcome: outcome.into(),
        }
    }

    fn skipped(index: usize, step: &PreparationStep) -> Self {
        Self {
            index,
            name: step.name.clone(),
            cache: preparation_cache_kind(step.cache).into(),
            mode: "skipped".into(),
            duration_ms: 0,
            outcome: "skipped".into(),
        }
    }
}

fn preparation_cache_kind(policy: PreparationCachePolicy) -> &'static str {
    match policy {
        PreparationCachePolicy::WorktreeLocal => "worktree_local",
        PreparationCachePolicy::RepositoryShared => "repository_shared",
    }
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

/// Whether a step's command succeeded: its own exit, not the ownership
/// audit folded into `report.ok`.
///
/// The audit attributes to the step every tracked path that changed in the
/// checkout while the step ran. A preparation runs in a session worktree its
/// agent keeps editing, and on a loaded volume one step ran for minutes, so
/// the agent's own edits were charged to the install: on the busiest
/// repository on 2026-12-12, 26 preparations whose command exited 0 were
/// recorded as `step ... failed with exit Some(0)`, each a guarded-exec
/// out-of-lease write of the agent's source files, and each threw its whole
/// install away and ran it again. What a step must produce is checked by its
/// declared outputs; the audit's findings are reported, not fatal.
fn preparation_step_succeeded(report: &crate::GuardedExecReport) -> bool {
    report.command_success && !report.command_timed_out
}

/// Say that the checkout changed outside the step's declared outputs while
/// it ran, without failing it (see [`preparation_step_succeeded`]).
fn warn_preparation_step_ownership(session_id: i64, step: &str, report: &crate::GuardedExecReport) {
    crate::phase_telemetry::add("prepare_step_ownership_audit_ignored", Duration::ZERO);
    let mut paths: Vec<&str> = report
        .outside_lease_paths
        .iter()
        .chain(report.foreign_paths.iter())
        .map(String::as_str)
        .collect();
    paths.sort_unstable();
    paths.dedup();
    let shown = paths.iter().take(5).copied().collect::<Vec<_>>().join(", ");
    let more = paths.len().saturating_sub(5);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    eprintln!(
        "warning: session {session_id}'s preparation step {step:?} succeeded, and tracked paths \
         changed in the checkout while it ran ({shown}{more}); they are kept as they are and \
         the step is not failed for them: check they are your own edits"
    );
}

/// The outcome of a step whose command returned a report: the command's own
/// exit, not the ownership audit folded into `report.ok`.
fn preparation_step_outcome(report: &crate::GuardedExecReport) -> &'static str {
    if report.command_timed_out {
        "timed_out"
    } else if report.command_success {
        "ok"
    } else {
        "failed"
    }
}

/// The outcome of a step whose execution returned a broker error instead of
/// a command result.
fn preparation_step_error_outcome(error: &BrokerOpError) -> &'static str {
    if matches!(
        error,
        BrokerOpError::Preparation(
            PreparationError::CommandOutcomeUnknown { .. }
                | PreparationError::CleanupUnknown { .. }
        )
    ) {
        "unknown"
    } else {
        "error"
    }
}

/// Every configured step: those in `ran` (a prefix, in order), then the rest
/// as `skipped`.
fn preparation_step_timings(
    steps: &[PreparationStep],
    ran: &[PreparationStepTiming],
) -> Vec<PreparationStepTiming> {
    ran.iter()
        .cloned()
        .chain(
            steps
                .iter()
                .enumerate()
                .skip(ran.len())
                .map(|(index, step)| PreparationStepTiming::skipped(index, step)),
        )
        .collect()
}

/// Attach `timings` to the command metric as `preparation_steps`, replacing
/// any earlier list, so whichever path the preparation leaves by reports
/// every step.
fn attach_preparation_steps(timings: &[PreparationStepTiming]) {
    crate::phase_telemetry::attach("preparation_steps", serde_json::json!(timings));
}

impl Broker {
    /// Persist a recovery generation without launching the worker. A caller
    /// holding the shared preparation lease must release it before launch.
    fn persist_storage_refusal(&mut self, error: &BrokerOpError) -> bool {
        if !is_storage_unavailable(error) {
            return false;
        }
        self.persist_storage_recovery_request()
    }

    fn persist_storage_recovery_request(&mut self) -> bool {
        match self.persist_artifact_sweep_recovery_request() {
            Ok(()) => true,
            Err(recovery_error) => {
                warn_preparation_cleanup_failure("persist cache recovery request", &recovery_error);
                false
            }
        }
    }

    fn start_storage_recovery_worker(&mut self) {
        if let Err(recovery_error) = self.start_artifact_sweep_recovery_worker() {
            warn_preparation_cleanup_failure("start cache recovery worker", &recovery_error);
        }
    }

    fn release_grant_after_error<T>(
        &mut self,
        result: Result<T, PreparationError>,
        coordinator: &mut Option<HostResourceCoordinator>,
        grant: &mut Option<crate::HostResourceGrant>,
        recheck: impl FnOnce() -> Result<(), PreparationError>,
    ) -> Result<T, PreparationError> {
        let error = match result {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let storage_refused = match &error {
            PreparationError::StorageUnavailable { .. } => true,
            _ => matches!(recheck(), Err(PreparationError::StorageUnavailable { .. })),
        };
        let recovery_persisted = storage_refused && self.persist_storage_recovery_request();
        let lease_released = release_grant_best_effort(coordinator, grant);
        if recovery_persisted && lease_released {
            self.start_storage_recovery_worker();
        }
        Err(error)
    }

    /// A package-manager command may fill its volume after preflight and then
    /// fail with an ordinary exit status. Recheck only the already-known write
    /// volumes on failure; this is an admission signal for later recovery, not
    /// a quota or a way to interrupt the command while it runs.
    fn recover_storage_pressure_after_command_failure(
        &mut self,
        error: &BrokerOpError,
        recheck: impl FnOnce() -> Result<(), PreparationError>,
    ) -> bool {
        if is_storage_unavailable(error) {
            return self.persist_storage_refusal(error);
        }
        if let Err(pressure @ PreparationError::StorageUnavailable { .. }) = recheck() {
            return self.persist_storage_refusal(&pressure.into());
        }
        false
    }

    /// Where a session's preparation outcome is journaled when its record in
    /// the repository cannot be written: the session's scratch directory, on
    /// the worktree's volume, retired with the session.
    fn preparation_outcome_fallback_path(&self, session_id: i64) -> Option<PathBuf> {
        self.session_scratch_dir(session_id)
            .map(|scratch| outcome_recovery::fallback_outcome_path(&scratch))
    }

    /// Write a preparation record. When the repository's record cannot be
    /// written (its disk is full, its directory unwritable), journal it in
    /// the session's scratch directory instead and succeed: the next status
    /// read reconciles it. A finished install is never discarded for want of
    /// a few KB of bookkeeping on another disk.
    fn write_preparation_outcome(
        &self,
        session_id: i64,
        state_path: &Path,
        record: &PreparationRecord,
    ) -> Result<(), PreparationError> {
        let error = match write_record(state_path, record) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        let Some(fallback) = self.preparation_outcome_fallback_path(session_id) else {
            return Err(error);
        };
        match write_record(&fallback, record) {
            Ok(()) => {
                crate::phase_telemetry::add("prepare_outcome_fallback_written", Duration::ZERO);
                eprintln!(
                    "warning: could not write the preparation record ({error}); journaled it at \
                     {} instead, to be reconciled on the next read",
                    fallback.display()
                );
                Ok(())
            }
            Err(_) => Err(error),
        }
    }

    /// A session's preparation record, reconciled with its fallback journal:
    /// a journaled outcome newer than the repository's record (or one that
    /// ends the run that record still calls in progress) replaces it, and the
    /// journal is removed once the record is written.
    fn read_preparation_record(
        &self,
        session_id: i64,
    ) -> Result<Option<PreparationRecord>, PreparationError> {
        let state_path = record_path(self.main_root(), session_id);
        let primary = read_record(&state_path);
        let Some(fallback_path) = self
            .preparation_outcome_fallback_path(session_id)
            .filter(|path| path.is_file())
        else {
            return primary;
        };
        let fallback = match read_record(&fallback_path) {
            Ok(Some(fallback)) if fallback.session_id == session_id => fallback,
            _ => return primary,
        };
        let primary = primary.ok().flatten();
        match outcome_recovery::reconcile_choice(primary.as_ref(), &fallback) {
            outcome_recovery::ReconciledRecord::Primary => {
                // Superseded by a later run's record.
                crate::warn_unrecorded(
                    "remove a superseded preparation outcome journal",
                    fs::remove_file(&fallback_path),
                );
                Ok(primary)
            }
            outcome_recovery::ReconciledRecord::Fallback => {
                if write_record(&state_path, &fallback).is_ok() {
                    crate::warn_unrecorded(
                        "remove a reconciled preparation outcome journal",
                        fs::remove_file(&fallback_path),
                    );
                    crate::phase_telemetry::add(
                        "prepare_outcome_fallback_reconciled",
                        Duration::ZERO,
                    );
                } else {
                    crate::phase_telemetry::add("prepare_outcome_fallback_read", Duration::ZERO);
                }
                Ok(Some(fallback))
            }
        }
    }

    /// Git-ignored top-level directories that exist in the primary checkout but
    /// not in this worktree.
    ///
    /// These are *observations*, not requirements: without a declared
    /// preparation config the broker cannot know what a gate needs. Naming what
    /// visibly differs is enough to turn "nothing to do here" into a concrete
    /// starting point, without inventing a contract the repository never stated.
    fn dependency_paths_absent_from_worktree(&self, worktree: &Path) -> Vec<String> {
        let main = self.main_root();
        if main == worktree {
            return Vec::new();
        }
        let Ok(entries) = fs::read_dir(main) else {
            return Vec::new();
        };
        let mut absent = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') || worktree.join(name).exists() {
                continue;
            }
            // Only ignored directories: a tracked directory missing here would
            // be a checkout problem, not a preparation gap.
            if crate::GitRepo::discover(main)
                .ok()
                .is_some_and(|repo| repo.path_is_ignored(name))
            {
                absent.push(name.to_string());
            }
            if absent.len() >= 5 {
                break;
            }
        }
        absent.sort();
        absent
    }

    /// Whether a preparation of `session` is running, from its declaration
    /// and its record alone: no declared input is hashed, no output is
    /// looked up and no runtime is resolved. Nothing here says the prepared
    /// state is usable; [`Self::preparation_status`] answers that.
    ///
    /// The caller holds the session's operation claim exclusively, so no
    /// guarded `aethyme` CLI command is preparing it. That claim does not
    /// cover a library caller, an older binary, or a child that outlived its
    /// broker; the record does, and fails closed: a declaration that cannot
    /// be read or validated is `Invalid`, and a record that cannot be read,
    /// names another session or holds a state no preparation writes is an
    /// error.
    ///
    /// The record is read even without a declaration, which may have been
    /// removed while a preparation ran. Such a record, when it names no host
    /// lease, has no lease that could prove its end. It counts as ended once
    /// it was started before the current boot, by the margin guarded-exec's
    /// fallback uses for receipts without a boot id
    /// ([`crate::host_boot::PRE_BOOT_MARGIN_MS`]); a record kept in progress
    /// because command cleanup was unverified counts as ended then too. A
    /// `started_at` of zero or less (an unreadable clock) proves nothing.
    /// Limits: a clock stepped forward past the margin since the boot, and a
    /// preparer on another host, VM or container sharing this repository's
    /// state, are not told apart. A record with a declaration keeps the full
    /// status's rule.
    pub(crate) fn preparation_activity(
        &self,
        session: &crate::Session,
    ) -> Result<PreparationActivity, PreparationError> {
        let _span = crate::phase_telemetry::span("preparation_record_check");
        let Ok(config) = load_config(Path::new(&session.worktree_path)) else {
            return Ok(PreparationActivity::Invalid);
        };
        let path = record_path(self.main_root(), session.id);
        let Some(record) = read_record(&path)? else {
            return Ok(PreparationActivity::Idle);
        };
        let invalid = |reason: String| PreparationError::InvalidState {
            path: path.to_string_lossy().into_owned(),
            reason,
        };
        if record.session_id != session.id {
            return Err(invalid("the record names another session".into()));
        }
        match self.in_progress_record_state(&record) {
            Some(PreparationState::Interrupted) => return Ok(PreparationActivity::Idle),
            Some(PreparationState::InProgress) => {
                let pre_boot_without_lease = config.is_none()
                    && record.host_lease_id.is_none()
                    && record.started_at > 0
                    && crate::host_boot::pre_boot_cutoff_ms()
                        .is_some_and(|cutoff| record.started_at < cutoff);
                if !pre_boot_without_lease {
                    return Ok(PreparationActivity::InProgress);
                }
                crate::phase_telemetry::add(
                    "preparation_pre_boot_without_lease",
                    std::time::Duration::ZERO,
                );
                return Ok(PreparationActivity::Idle);
            }
            _ => {}
        }
        match record.state {
            PreparationState::Current | PreparationState::Failed => Ok(PreparationActivity::Idle),
            other => Err(invalid(format!(
                "unexpected recorded state {}",
                other.as_str()
            ))),
        }
    }

    pub fn preparation_status(&self, session_id: i64) -> Result<PreparationStatus, BrokerOpError> {
        let _span = crate::phase_telemetry::span("preparation_status");
        let session = self.store_ref().session(session_id)?;
        let root = Path::new(&session.worktree_path);
        let config = match load_config(root) {
            Ok(None) => {
                // "Not configured" is only benign when nothing depends on the
                // worktree being prepared. When the repository declares gate
                // commands, a fresh worktree may not be able to run them, and
                // reporting a bare `next_action: null` reads as "nothing to do
                // here" right up until the gate fails at push time.
                let gate_count = crate::gates::load_gates(self.main_root())
                    .map(|gates| gates.len())
                    .unwrap_or(0);
                let absent = self.dependency_paths_absent_from_worktree(root);
                let (reason, next_action) = if gate_count == 0 {
                    (
                        "repository declares no dependency preparation".to_string(),
                        None,
                    )
                } else {
                    let mut reason = format!(
                        "repository declares no dependency preparation but declares {gate_count} \
                         gate command(s); this worktree is not guaranteed to satisfy them"
                    );
                    if !absent.is_empty() {
                        reason.push_str(&format!(
                            "; ignored path(s) present in the primary checkout and absent here: {}",
                            absent.join(", ")
                        ));
                    }
                    (
                        reason,
                        Some(
                            "declare preparation in .aethyme/prepare.toml, or run the \
                             repository's own setup in this worktree before gating"
                                .to_string(),
                        ),
                    )
                };
                return Ok(PreparationStatus {
                    schema_version: PREPARATION_SCHEMA_VERSION,
                    session_id,
                    state: PreparationState::NotConfigured,
                    expected_digest: None,
                    recorded_digest: None,
                    source_digest: None,
                    recorded_source_digest: None,
                    missing_outputs: absent,
                    hook_required: false,
                    reason,
                    next_action,
                    authorized_by_policy: false,
                    current_operation: None,
                    waiting_on: None,
                    shared_cache_background_measurement: None,
                    package_store: None,
                    runtimes: Vec::new(),
                    retry_after_seconds: None,
                });
            }
            Ok(Some(config)) => config,
            Err(error) => {
                return Ok(invalid_status_for(session_id, &error));
            }
        };
        self.preparation_status_for_config(session_id, root, &config, None)
    }

    /// `probed` carries runtime probes a preparation has just run and its
    /// nonce for unverified ones; without them (every status read) each
    /// runtime is keyed on the output cached for its exact executable.
    fn preparation_status_for_config(
        &self,
        session_id: i64,
        root: &Path,
        config: &PreparationConfig,
        probed: Option<(&[package_store::RuntimeIdentity], &str)>,
    ) -> Result<PreparationStatus, BrokerOpError> {
        let hook_required = config.steps.iter().any(|step| step.required_for_hooks);
        let digest_span = crate::phase_telemetry::span("preparation_source_digest");
        let digest = match probed {
            Some((probes, nonce)) => preparation_source_digest_with(
                root,
                config,
                session_id,
                None,
                RuntimeKeys::Probed { probes, nonce },
            ),
            None => preparation_source_digest(root, config, session_id),
        };
        drop(digest_span);
        let source_digest = match digest {
            Ok(digest) => digest,
            Err(error) => return Ok(invalid_status_for(session_id, &error)),
        };
        let missing_outputs = {
            let _span = crate::phase_telemetry::span("preparation_missing_outputs");
            missing_outputs(root, config)?
        };
        let record = {
            let _span = crate::phase_telemetry::span("preparation_record_read");
            self.read_preparation_record(session_id)?
        };
        let package_store = record
            .as_ref()
            .and_then(|record| record.package_store.clone());
        let recorded_runtimes = record
            .as_ref()
            .map(|record| record.runtimes.clone())
            .unwrap_or_default();
        let running = record
            .as_ref()
            .and_then(|record| self.in_progress_record_state(record));
        let (state, reason, recorded_digest, recorded_source_digest) = match record {
            None => (
                PreparationState::Required,
                "declared dependencies have not been prepared for this session".into(),
                None,
                None,
            ),
            Some(record) if running == Some(PreparationState::Interrupted) => (
                PreparationState::Interrupted,
                format!(
                    "a prior preparation was interrupted: its host lease {} generation {} \
                     is released, so no preparer holds it; prepare again",
                    record.host_lease_id.as_deref().unwrap_or("none"),
                    record.host_lease_generation.unwrap_or(0)
                ),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if running == Some(PreparationState::InProgress) => (
                PreparationState::InProgress,
                format!(
                    "preparation may still be running under host lease {} generation {}. Wait and recheck status before retrying",
                    record.host_lease_id.as_deref().unwrap_or("none"),
                    record.host_lease_generation.unwrap_or(0)
                ),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if record.state == PreparationState::Failed => (
                PreparationState::Failed,
                format!(
                    "step {:?} failed with exit {:?}",
                    record.failed_step.as_deref().unwrap_or("unknown"),
                    record.exit_code
                ),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if record.source_digest != source_digest => (
                PreparationState::Stale,
                {
                    let observed;
                    let (current, from_probe) = match probed {
                        Some((probes, _)) => (probes, true),
                        None => {
                            let _span =
                                crate::phase_telemetry::span("preparation_runtime_identities");
                            observed = runtime_identities(root, config);
                            (observed.as_slice(), false)
                        }
                    };
                    runtime_stale_reason(&record.runtimes, current, from_probe).unwrap_or_else(
                        || "configuration, inputs, platform, or architecture changed".into(),
                    )
                },
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if !missing_outputs.is_empty() => (
                PreparationState::Stale,
                "one or more declared outputs are missing".into(),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if {
                let _span = crate::phase_telemetry::span("preparation_stripped_since_prepared");
                stripped_since_prepared(self.main_root(), session_id)
            } => (
                PreparationState::Stale,
                "regenerable directories were stripped while the session was idle; prepare again"
                    .into(),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) => {
                // Prepared again: the idle strip's notice has done its job.
                clear_idle_strip_notice(root);
                (
                    PreparationState::Current,
                    "declared dependencies match the prepared-state digest".into(),
                    Some(record.digest),
                    Some(record.source_digest),
                )
            }
        };
        let expected_digest = Some(hash_text(&source_digest));
        let current_operation = (state != PreparationState::Current)
            .then(|| self.preparation_cache_activity(session_id))
            .flatten();
        let waiting_on = current_operation
            .as_ref()
            .and_then(|activity| self.preparation_cache_waiting_on(activity));
        let retry_after_seconds =
            outcome_recovery::status_retry_after_seconds(state, waiting_on.is_some());
        Ok(PreparationStatus {
            schema_version: PREPARATION_SCHEMA_VERSION,
            session_id,
            state,
            expected_digest,
            recorded_digest,
            source_digest: Some(source_digest),
            recorded_source_digest,
            missing_outputs,
            hook_required,
            reason,
            next_action: match state {
                PreparationState::Current => None,
                PreparationState::InProgress => Some(format!(
                    "aethyme broker submit prepare status --session {session_id} --json"
                )),
                _ => Some(format!(
                    "aethyme broker submit prepare --session {session_id}"
                )),
            },
            authorized_by_policy: state != PreparationState::Current
                && crate::session_guidance::standing_authorizations(self.main_root())
                    .prepare_session_worktrees,
            current_operation,
            waiting_on,
            shared_cache_background_measurement: config
                .steps
                .iter()
                .any(|step| step.cache == PreparationCachePolicy::RepositoryShared)
                .then(|| self.shared_cache_measurement_status())
                .flatten(),
            package_store,
            runtimes: recorded_runtimes,
            retry_after_seconds,
        })
    }

    /// What an `in_progress` record means now: `Interrupted` once its host
    /// lease proves the preparer stopped, `InProgress` until then; `None` for
    /// a record in any other state. Each interrupted answer is counted
    /// (`preparation_judged_interrupted`), by the full status and by the
    /// landed lanes' [`Self::preparation_activity`] alike.
    fn in_progress_record_state(&self, record: &PreparationRecord) -> Option<PreparationState> {
        if record.state != PreparationState::InProgress {
            return None;
        }
        if !self.preparation_host_lease_released(record) {
            return Some(PreparationState::InProgress);
        }
        crate::phase_telemetry::add("preparation_judged_interrupted", std::time::Duration::ZERO);
        Some(PreparationState::Interrupted)
    }

    /// Whether an `in_progress` record's preparer provably stopped: the host
    /// lease it names, at its recorded generation, is `released` and the
    /// lease's recorded holder process is gone. (The success path releases
    /// the lease before it writes `current`; the holder check closes that
    /// window. Writing `current` first would instead leave a `current` record
    /// beside a lease whose release failed.)
    ///
    /// The preparer acquires that lease before it writes the record and holds
    /// it for the whole run (`resource_leases.holder_pid`). It releases it
    /// itself on every exit except unverified command cleanup, which
    /// quarantines the lease instead and keeps the record for an operator; the
    /// host reaper releases a dead holder's lease only once it has proved the
    /// holder gone and only when no named allocation remains. A record with
    /// no lease id, a lease the host database does not hold (a record is never
    /// written before its lease exists, so absence is not evidence of an
    /// ended run), a different generation, an active or quarantined lease, or
    /// any read failure stays in progress.
    fn preparation_host_lease_released(&self, record: &PreparationRecord) -> bool {
        let (Some(lease_id), Some(generation)) = (
            record.host_lease_id.as_deref(),
            record.host_lease_generation,
        ) else {
            return false;
        };
        let Some(path) = self.storage_context().host_resource_db_path.clone() else {
            return false;
        };
        lease_released_in(&path, lease_id, generation)
    }

    pub fn prepare_session(
        &mut self,
        session_id: i64,
        offline: bool,
        wait: Duration,
    ) -> Result<PreparationReport, BrokerOpError> {
        let _span = crate::phase_telemetry::span("prepare_session");
        let session = self.store_ref().session(session_id)?;
        let root = PathBuf::from(&session.worktree_path);
        let config = load_config(&root)?.ok_or_else(|| PreparationError::InvalidConfig {
            path: PREPARATION_CONFIG_RELPATH.into(),
            reason: "repository declares no preparation steps".into(),
        })?;
        // Run the declared runtime probes before judging the checkout, so a
        // runtime whose output changed behind an unchanged executable (an
        // interpreter reached through another one) is never reused. Probes are
        // repository commands: they run only under an already trusted policy,
        // read without recording anything; an untrusted policy is refused
        // below as before.
        let early_policy = match crate::gates::load_gates(&root) {
            Ok(gates) => Some(gates),
            Err(crate::gates::GateConfigError::Missing(_)) => Some(Vec::new()),
            Err(_) => None,
        }
        .map(|gates| crate::broker::gate_trust::GatePolicy::from_parts(&gates, Some(&config)));
        let early_probes = early_policy
            .filter(|policy| {
                crate::broker::gate_trust::assess_trusted_for_host_state(
                    self.main_root(),
                    self.storage_context().host_state_dir.as_deref(),
                    policy,
                    Some(self.store_ref()),
                )
                .is_ok()
            })
            // Under storage pressure nothing of the repository's runs, probes
            // included; the refusal itself comes from the checks below.
            .filter(|_| {
                require_preparation_storage(
                    self.main_root(),
                    &[root.clone(), self.main_root().join(".aethyme")],
                )
                .is_ok()
            })
            .map(|_| run_runtime_probes(&root, &config));
        // Status and execution must use the same parsed configuration and
        // fingerprint. Hashing it once avoids re-reading every input on each
        // preparation, including when the checkout is already current.
        let runtime_nonce = unverified_runtime_nonce();
        if let Some(probes) = early_probes.as_deref() {
            let unstable = update_runtime_probe_cache(&root, &config, probes);
            self.record_unstable_runtime_probes(&unstable);
            self.record_unverified_runtime_probes(session_id, probes);
        }
        let status = self.preparation_status_for_config(
            session_id,
            &root,
            &config,
            early_probes
                .as_deref()
                .map(|probes| (probes, runtime_nonce.as_str())),
        )?;
        let source_digest = match status.source_digest.as_ref() {
            Some(digest) => digest.clone(),
            // Preserve the original detailed error for invalid inputs.
            None => preparation_source_digest(&root, &config, session_id)?,
        };
        let digest = hash_text(&source_digest);
        if status.state == PreparationState::Current {
            // The probes matched: record the executables they now come from,
            // so later status reads accept them without probing (a reinstall
            // of the same version).
            if let Some(probes) = early_probes.as_ref() {
                let state_path = record_path(self.main_root(), session_id);
                if let Ok(Some(mut record)) = read_record(&state_path)
                    && record.runtimes != *probes
                {
                    record.runtimes = probes.clone();
                    crate::warn_unrecorded(
                        "record the refreshed runtime probes",
                        write_record(&state_path, &record),
                    );
                }
            }
            // A hit runs no command: every step is reported skipped.
            attach_preparation_steps(&preparation_step_timings(&config.steps, &[]));
            return Ok(PreparationReport {
                schema_version: PREPARATION_REPORT_SCHEMA_VERSION,
                session_id,
                digest,
                state: PreparationState::Current,
                offline,
                shared_cache_coordinated: false,
                shared_cache_wait_ms: 0,
                shared_cache_mode: None,
                shared_cache_rotation: None,
                shared_cache_operations: Vec::new(),
                shared_cache_background_measurement: None,
                steps: Vec::new(),
                cache_outcome: PreparationCacheOutcome::hit(),
                package_store: None,
                install_slot: None,
                next_action: "dependencies are already current".into(),
            });
        }
        ensure_preparation_retry_allowed(session_id, status.state)?;
        let cache_outcome = PreparationCacheOutcome::miss(&status);
        // A prior run interrupted after it recorded finished steps: accept a
        // complete install, or resume after its last finished step, instead
        // of installing again from the start.
        let step_names: Vec<&str> = config.steps.iter().map(|step| step.name.as_str()).collect();
        let prior_record = if status.state == PreparationState::Interrupted {
            self.read_preparation_record(session_id).ok().flatten()
        } else {
            None
        };
        let uncertain_verdict = outcome_recovery::uncertain_outcome_verdict(
            status.state,
            prior_record.as_ref(),
            &source_digest,
            &status.missing_outputs,
            stripped_since_prepared(self.main_root(), session_id),
            &step_names,
        );
        if uncertain_verdict == outcome_recovery::UncertainVerdict::AcceptComplete
            && let Some(mut record) = prior_record
        {
            record.state = PreparationState::Current;
            record.completed_at = Some(now_ms());
            record.failed_step = None;
            record.exit_code = None;
            record.host_lease_id = None;
            record.host_lease_generation = None;
            self.write_preparation_outcome(
                session_id,
                &record_path(self.main_root(), session_id),
                &record,
            )?;
            crate::phase_telemetry::add("prepare_verified_after_uncertain", Duration::ZERO);
            eprintln!(
                "the interrupted preparation of session {session_id} had finished and recorded \
                 every step, and the declared outputs match its digest: accepted without \
                 installing again"
            );
            attach_preparation_steps(&preparation_step_timings(&config.steps, &[]));
            return Ok(PreparationReport {
                schema_version: PREPARATION_REPORT_SCHEMA_VERSION,
                session_id,
                digest,
                state: PreparationState::Current,
                offline,
                shared_cache_coordinated: false,
                shared_cache_wait_ms: 0,
                shared_cache_mode: None,
                shared_cache_rotation: None,
                shared_cache_operations: Vec::new(),
                shared_cache_background_measurement: None,
                steps: Vec::new(),
                cache_outcome: PreparationCacheOutcome::hit(),
                package_store: record.package_store,
                install_slot: None,
                next_action: "dependencies were verified after an interrupted preparation; \
                              continue work in the prepared session"
                    .into(),
            });
        }
        let resumed_steps = match uncertain_verdict {
            outcome_recovery::UncertainVerdict::Resume(steps) => {
                crate::phase_telemetry::add("prepare_resumed_after_uncertain", Duration::ZERO);
                steps
            }
            _ => BTreeSet::new(),
        };
        // Everything below runs the repository's own commands. The policy is
        // this worktree's: its gates and the preparation just loaded.
        let gates = match crate::gates::load_gates(&root) {
            Ok(gates) => gates,
            Err(crate::gates::GateConfigError::Missing(_)) => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let policy = crate::broker::gate_trust::GatePolicy::from_parts(&gates, Some(&config));
        self.require_trusted_policy(&policy, Some(session_id))?;
        if offline
            && let Some(step) = config
                .steps
                .iter()
                .find(|step| step.offline_command.is_none())
        {
            return Err(PreparationError::OfflineUnavailable {
                step: step.name.clone(),
            }
            .into());
        }

        let shared = config
            .steps
            .iter()
            .any(|step| step.cache == PreparationCachePolicy::RepositoryShared);
        // Keep the checkout shared lock from before cache-root initialization
        // through every synchronous write, child step, record update, and
        // existing host-resource settlement. Each dispatched child also gets
        // its own durable marker through the process supervisor, so a child
        // that outlives a crashed broker remains visible after this scope's
        // lock descriptor closes.
        let _artifact_use_scope =
            match crate::file_lock::artifact_use::begin_artifact_use_scope(self.main_root(), &root)
            {
                Ok(crate::file_lock::artifact_use::ArtifactUseScopeAdmission::Admitted(scope)) => {
                    Some(scope)
                }
                Ok(
                    crate::file_lock::artifact_use::ArtifactUseScopeAdmission::ProtocolUnavailable,
                ) => None,
                Err(source) => {
                    return Err(crate::BrokerError::Io {
                        path: root.clone(),
                        source,
                    }
                    .into());
                }
            };
        let mut cache_root_placement = None;
        let cache_root_binding = if shared {
            let configured = config
                .shared_cache
                .as_ref()
                .map_or(SharedCacheRoot::Auto, |cache| cache.root);
            let (binding, resolved, reason) = match configured {
                SharedCacheRoot::Host => (
                    preparation_cache_root_binding_for_broker(self)?,
                    SharedCacheRoot::Host,
                    "configured".to_owned(),
                ),
                SharedCacheRoot::WorktreeVolume
                    if self
                        .storage_context()
                        .preparation_cache_root_override
                        .is_none() =>
                {
                    (
                        self.initialize_worktree_volume_preparation_cache_root(&root)
                            .map_err(|error| PreparationError::StorageUnavailable {
                                path: root.clone(),
                                reason: format!(
                                    "cannot initialize the worktree-volume preparation-cache root: {error}"
                                ),
                            })?,
                        SharedCacheRoot::WorktreeVolume,
                        "configured".to_owned(),
                    )
                }
                SharedCacheRoot::WorktreeVolume => (
                    preparation_cache_root_binding_for_broker(self)?,
                    SharedCacheRoot::Host,
                    OPERATOR_ROOT_WINS.to_owned(),
                ),
                SharedCacheRoot::Auto => self.auto_preparation_cache_root(&root)?,
            };
            crate::phase_telemetry::add(
                match (configured, resolved) {
                    (SharedCacheRoot::Auto, SharedCacheRoot::WorktreeVolume) => {
                        "prepare_cache_root_auto_worktree_volume"
                    }
                    (SharedCacheRoot::Auto, _) => "prepare_cache_root_auto_host",
                    (_, SharedCacheRoot::WorktreeVolume) => {
                        "prepare_cache_root_configured_worktree_volume"
                    }
                    _ => "prepare_cache_root_configured_host",
                },
                Duration::ZERO,
            );
            crate::phase_telemetry::attach(
                "prepare_cache_root",
                serde_json::json!({
                    "configured": configured,
                    "resolved": resolved,
                    "reason": reason,
                }),
            );
            cache_root_placement = Some(package_store::CacheRootPlacement {
                configured,
                resolved,
                reason,
            });
            if config
                .shared_cache
                .as_ref()
                .is_some_and(|cache| cache.root == SharedCacheRoot::WorktreeVolume)
            {
                ensure_preparation_cache_root_on_worktree_volume(&root, &binding)?;
            }
            Some(binding)
        } else {
            None
        };
        let probed_late = early_probes.is_none();
        let probes = match early_probes {
            Some(probes) => probes,
            None => {
                // Nothing of the repository's runs under storage pressure:
                // reclaim the shared package store if no preparation holds
                // it, then refuse exactly as the storage check below would.
                let main_root = self.main_root().to_path_buf();
                let probe_paths = [root.clone(), main_root.join(".aethyme")];
                self.require_storage_or_reclaim(
                    cache_root_binding.as_ref(),
                    session_id,
                    &root,
                    &digest,
                    &|| require_preparation_storage(&main_root, &probe_paths),
                )?;
                run_runtime_probes(&root, &config)
            }
        };
        // Probes that ran only now (the policy was trusted here, not before)
        // key this preparation; the status above could only use the cache.
        let (source_digest, digest) = if probed_late {
            let unstable = update_runtime_probe_cache(&root, &config, &probes);
            self.record_unstable_runtime_probes(&unstable);
            self.record_unverified_runtime_probes(session_id, &probes);
            let source_digest = preparation_source_digest_with(
                &root,
                &config,
                session_id,
                None,
                RuntimeKeys::Probed {
                    probes: &probes,
                    nonce: &runtime_nonce,
                },
            )?;
            let digest = hash_text(&source_digest);
            (source_digest, digest)
        } else {
            (source_digest, digest)
        };
        let managed_shared_cache_path = if config.managed_storage.is_some() && shared {
            cache_root_binding.as_ref().map(|binding| {
                binding
                    .path
                    .join(repository_identity(self))
                    .join(&digest[..12])
            })
        } else {
            None
        };
        let managed_storage_plan =
            managed_preparation_storage_plan(&root, &config, managed_shared_cache_path.as_deref())?;
        require_managed_storage_execution_ready(managed_storage_plan.as_ref())?;
        let cache_dir = cache_root_binding.as_ref().map(|binding| {
            binding
                .path
                .join(repository_identity(self))
                .join(&digest[..12])
        });
        let resource_db_path = if shared {
            Some(
                self.storage_context()
                    .host_resource_db_path
                    .clone()
                    .ok_or_else(|| {
                        invalid_config(
                            "the broker's captured host resource database path is unavailable",
                        )
                    })?,
            )
        } else {
            None
        };
        let mut storage_paths = vec![root.clone(), self.main_root().join(".aethyme")];
        if let Some(cache_dir) = &cache_dir {
            storage_paths.push(cache_dir.clone());
        }
        if let Some(resource_db_path) = &resource_db_path {
            storage_paths.push(resource_db_path.clone());
        }
        // What a running step's heartbeat watches, by what it holds: the
        // install's own volumes need room to finish the install, the
        // broker's state only room to record it.
        let mut install_paths = vec![root.clone()];
        install_paths.extend(cache_dir.iter().cloned());
        let mut bookkeeping_paths = vec![self.main_root().join(".aethyme")];
        bookkeeping_paths.extend(resource_db_path.iter().cloned());
        let main_root = self.main_root().to_path_buf();
        self.require_storage_or_reclaim(
            cache_root_binding.as_ref(),
            session_id,
            &root,
            &digest,
            &|| {
                require_preparation_storage_with_cache_root(
                    &main_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            },
        )?;
        // Resolve the exact trusted helper and complete its readiness handshake
        // before opening the host resource DB, acquiring a grant, rotating a
        // cache, or writing preparation state. A library embedder without the
        // compatible broker executable fails here, before admission effects.
        let mut next_supervisor = Some(self.start_preparation_exec_supervisor()?);
        let mut coordinator = resource_db_path
            .as_deref()
            .map(|path| HostResourceCoordinator::open_waiting(path, wait, || Ok(())))
            .transpose()
            .map_err(PreparationError::from)?;
        let cache_wait_started = std::time::Instant::now();
        let max_concurrent = config
            .shared_cache
            .as_ref()
            .map_or(1, |cache| cache.max_concurrent);
        let budget_checked_key = cache_root_binding
            .as_ref()
            .map(|binding| shared_cache_budget_checked_key(&binding.path));
        let mut cache_mode = SharedCacheMode::Exclusive;
        // The mode the cache was taken in, which the report states; steps of
        // a sharing preparation that took it alone run under a share.
        let mut acquired_mode = SharedCacheMode::Exclusive;
        // Reports what runs while the shared cache is held: stderr progress,
        // the live record other sessions read, and the report's summaries.
        let mut cache_activity_guard = None;
        let mut lease_held_span = None;
        // Open only while the cache is held alone.
        let mut exclusive_section_span = None;
        let sharing = max_concurrent > 1;
        // Whether this preparation measures the store against its budget. A
        // repository that shares the cache measures only when it holds it
        // alone; one that never shares measures at most once an hour, like a
        // sharing one, instead of on every preparation.
        let mut measure_budget = true;
        let mut exclusive_need = None;
        let mut grant = if let Some(coordinator) = coordinator.as_mut() {
            let budget_need = if config
                .shared_cache
                .as_ref()
                .is_some_and(|cache| cache.max_bytes > 0)
                && let Some(key) = budget_checked_key.as_deref()
            {
                let last_checked = self
                    .store_ref()
                    .meta_get(key)?
                    .and_then(|value| value.parse::<i64>().ok());
                budget_check_need(last_checked, now_ms())
            } else {
                None
            };
            let mut budget_check = if sharing { budget_need } else { None };
            if !sharing {
                measure_budget = budget_need.is_some();
            }
            let binding = cache_root_binding
                .as_ref()
                .expect("shared cache has a binding");
            // A due (not overdue) check whose answer a queued or running
            // background measurement will give does not take the cache alone
            // for a foreground inventory: that inventory is the one that
            // stopped at its time limit and queued the measurement (30 s
            // under the exclusive lease on the busiest repository, every
            // hour). The overdue check still waits for the cache alone.
            if matches!(budget_check, Some(ExclusiveNeed::BudgetCheckDue))
                && let Some(cache) = config.shared_cache.as_ref()
            {
                let repository = repository_identity(self);
                if self
                    .fresh_shared_cache_measurement(
                        &repository,
                        &binding.path,
                        cache.max_bytes,
                        now_ms(),
                    )
                    .is_none()
                    && self.shared_cache_measurement_pending(&repository, &binding.path, now_ms())
                {
                    crate::phase_telemetry::add(
                        "shared_cache_budget_check_deferred_to_background",
                        Duration::ZERO,
                    );
                    budget_check = None;
                }
            }
            let probe_db = resource_db_path
                .as_deref()
                .expect("shared cache has a host resource database");
            let repository = repository_identity(self);
            cache_activity_guard = Some(cache_activity::install(
                Some(probe_db),
                &repository,
                session_id,
            ));
            cache_activity::enter(
                cache_activity::PreparationCacheOperation::WaitingForCache,
                None,
                false,
            );
            let (acquired, mode, need) = acquire_preparation_cache_following_holder(
                coordinator,
                &|mode| {
                    preparation_resource_request(
                        self,
                        session_id,
                        &root,
                        &digest,
                        mode,
                        max_concurrent,
                    )
                },
                sharing,
                budget_check,
                wait,
                &mut || {
                    probe_rotation_recovery(
                        &binding.path,
                        binding.identity.as_deref(),
                        probe_db,
                        SHARED_CACHE_ROTATION_PROBE_MAX_ENTRIES,
                        Instant::now() + SHARED_CACHE_ROTATION_PROBE_BUDGET,
                    ) != rotation_debt::DebtProbe::NoDebt
                },
                &|| {
                    let now = now_ms();
                    current_cache_holder(probe_db, &repository, session_id, now)
                        .map(|record| cache_activity::describe_holder(&record, now))
                },
                &|| current_cache_holder(probe_db, &repository, session_id, now_ms()),
                session_id,
            )?;
            cache_activity::lease_acquired();
            cache_activity::leave();
            lease_held_span = Some(crate::phase_telemetry::span("shared_cache_lease_held"));
            if mode == SharedCacheMode::Exclusive {
                exclusive_section_span = Some(crate::phase_telemetry::span(
                    "shared_cache_exclusive_section",
                ));
            }
            cache_mode = mode;
            acquired_mode = mode;
            crate::phase_telemetry::add(
                match mode {
                    SharedCacheMode::Shared => "shared_cache_held_shared",
                    SharedCacheMode::Exclusive => "shared_cache_held_exclusive",
                },
                Duration::ZERO,
            );
            exclusive_need = need;
            if let Some(need) = need {
                crate::phase_telemetry::add(need.phase(), Duration::ZERO);
            }
            Some(acquired)
        } else {
            None
        };
        let mut shared_cache_wait_ms = if shared {
            cache_wait_started.elapsed().as_millis() as u64
        } else {
            0
        };
        // A shared-cache lease may have waited while another process filled
        // either volume. Recheck before rotation, state writes or commands.
        if let Err(error) = require_preparation_storage_with_cache_root(
            self.main_root(),
            &storage_paths,
            cache_root_binding.as_ref(),
        ) {
            let error = BrokerOpError::from(error);
            let recovery_persisted = self.persist_storage_refusal(&error);
            let lease_released = release_grant_best_effort(&mut coordinator, &mut grant);
            if recovery_persisted && lease_released {
                self.start_storage_recovery_worker();
            }
            return Err(error);
        }
        let storage_root = self.main_root().to_path_buf();
        // Enforce the budget while the exclusive lease is held, never after
        // release: rotation removes a store other worktrees may be reading, so
        // it has to be inside the same critical section that granted access.
        // It also runs before this run's directory is created, because it
        // moves the whole repository store away, that directory included.
        let mut next_inventory_renewal = Instant::now();
        // A fresh background measurement of this store, bound to the root's
        // current identity, decides the budget check instead of a foreground
        // inventory (the store's identity is checked under the lease).
        let background_measurement = config
            .shared_cache
            .as_ref()
            .filter(|cache| {
                shared
                    && cache_mode == SharedCacheMode::Exclusive
                    && measure_budget
                    && cache.max_bytes > 0
            })
            .zip(cache_root_binding.as_ref())
            .and_then(|(cache, binding)| {
                self.fresh_shared_cache_measurement(
                    &repository_identity(self),
                    &binding.path,
                    cache.max_bytes,
                    now_ms(),
                )
            });
        // The store a rotation below would remove, named before it is gone.
        let measured_store = cache_root_binding
            .as_ref()
            .filter(|_| shared && cache_mode == SharedCacheMode::Exclusive && measure_budget)
            .map(|binding| {
                let repository = repository_identity(self);
                let store = cache_measurement::identity_digest(&binding.path.join(&repository));
                (
                    repository,
                    cache_measurement::cache_root_key(&binding.path),
                    store,
                )
            });
        // Bind a retry to the store identified under this lease. A missing
        // identity, a changed budget or an unrelated check gets the full scan.
        let scan_key = measured_store.as_ref().and_then(|(_, root_key, store)| {
            let budget = config.shared_cache.as_ref()?.max_bytes;
            Some(format!("{root_key}:{}:{budget}", store.as_ref()?))
        });
        let mut scan_limits = SharedCacheScanLimits::default();
        if exclusive_need == Some(ExclusiveNeed::BudgetCheckDue)
            && let (Some(key), Some(scan_key)) = (&budget_checked_key, &scan_key)
        {
            // Re-read under the lease in case another check finished while
            // this preparation waited. A failed read can only cost time.
            let stamp = self.store_ref().meta_get(key).ok().flatten();
            scan_limits = retry_scan_limits(scan_key, stamp.as_deref(), now_ms(), |expected| {
                self.store_ref()
                    .meta_compare_and_set(FULL_TIMEOUT_KEY, Some(expected), "")
                    .unwrap_or(false)
            });
        }
        // Recovery, measurement and rotation move or remove the whole store,
        // so they run only when this preparation holds the cache alone. A
        // sharing holder has already seen that no rotation is unfinished.
        let rotation_result = if shared && cache_mode == SharedCacheMode::Shared {
            ensure_preparation_cache_root_binding(cache_root_binding.as_ref()).map(|()| None)
        } else if shared {
            let mut progress = |force: bool| -> Result<(), PreparationError> {
                cache_activity::tick();
                if force || Instant::now() >= next_inventory_renewal {
                    require_preparation_storage_with_cache_root(
                        &storage_root,
                        &storage_paths,
                        cache_root_binding.as_ref(),
                    )?;
                    let (Some(coordinator), Some(grant)) = (coordinator.as_mut(), grant.as_mut())
                    else {
                        return Err(PreparationError::LivenessIncomplete {
                            reason: "shared-cache lease is unavailable during inventory".into(),
                        });
                    };
                    grant.lease = coordinator.renew(
                        &grant.lease.lease_id,
                        grant.lease.generation,
                        &grant.ownership_token,
                        PREPARATION_LEASE_TTL_SECONDS,
                    )?;
                    next_inventory_renewal =
                        Instant::now() + Duration::from_secs(PREPARATION_LEASE_TTL_SECONDS / 3);
                }
                Ok(())
            };
            shared_cache_budget(
                config.shared_cache.as_ref().filter(|_| measure_budget),
                &digest,
                self,
                cache_root_binding
                    .as_ref()
                    .expect("shared cache has a binding"),
                background_measurement.as_ref(),
                &mut progress,
                scan_limits,
            )
        } else {
            Ok(None)
        };
        cache_activity::leave();
        let mut rotation =
            self.release_grant_after_error(rotation_result, &mut coordinator, &mut grant, || {
                require_preparation_storage_with_cache_root(
                    &storage_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            })?;
        if rotation.is_some() {
            // The measured store is gone: its result must not outlive it on
            // an inode identity some filesystems reuse.
            self.forget_shared_cache_measurement();
            if let Some((repository, root_key, store)) = &measured_store {
                self.end_deadline_wait(repository, root_key, store.as_deref());
            }
        }
        let checked_at = now_ms();
        if shared
            && cache_mode == SharedCacheMode::Exclusive
            && measure_budget
            && let Some(key) = budget_checked_key.as_deref()
            && let Err(error) = self.store().meta_set(key, &checked_at.to_string())
        {
            // Only the next check's timing depends on this; the check that
            // just ran is unaffected.
            eprintln!("warning: could not record the shared-cache budget check: {error}");
        }
        let mut shared_cache_background_measurement = None;
        if let Some(inventory) = cache_activity::last_operation(
            cache_activity::PreparationCacheOperation::BudgetInventory,
        ) {
            // A short scan never renews the consumed hint, even on timeout.
            if inventory.outcome == Some("inconclusive_time_limit")
                && scan_limits.max_elapsed == SHARED_CACHE_SCAN_MAX_ELAPSED
                && let Some(scan_key) = scan_key
            {
                let written = self
                    .store()
                    .meta_set(FULL_TIMEOUT_KEY, &format!("{scan_key}:{checked_at}"));
                crate::warn_unrecorded("record a shared-cache inventory timeout", written);
            }
            self.record_shared_cache_inventory_outcome(&inventory);
            // An inconclusive check queues a background measurement; a
            // decision taken from one is reported and refreshed.
            if let (Some(binding), Some(cache)) =
                (cache_root_binding.as_ref(), config.shared_cache.as_ref())
            {
                let repository = repository_identity(self);
                shared_cache_background_measurement = self.follow_up_shared_cache_budget_check(
                    inventory.outcome,
                    &repository,
                    &binding.path,
                    cache.max_bytes,
                    background_measurement.as_ref(),
                );
            }
        }
        // The work that needed the cache alone is done: steps run under a
        // share, like every other sharing preparation's, so preparations
        // arriving now wait for none of this one's install.
        if shared
            && sharing
            && cache_mode == SharedCacheMode::Exclusive
            && let (Some(coordinator_ref), Some(binding), Some(probe_db)) = (
                coordinator.as_mut(),
                cache_root_binding.as_ref(),
                resource_db_path.as_deref(),
            )
        {
            let repository = repository_identity(self);
            cache_activity::enter(
                cache_activity::PreparationCacheOperation::WaitingForCache,
                None,
                false,
            );
            let downgraded = downgrade_preparation_cache(
                coordinator_ref,
                &mut grant,
                &|mode| {
                    preparation_resource_request(
                        self,
                        session_id,
                        &root,
                        &digest,
                        mode,
                        max_concurrent,
                    )
                },
                wait.saturating_sub(Duration::from_millis(shared_cache_wait_ms)),
                &mut || {
                    probe_rotation_recovery(
                        &binding.path,
                        binding.identity.as_deref(),
                        probe_db,
                        SHARED_CACHE_ROTATION_PROBE_MAX_ENTRIES,
                        Instant::now() + SHARED_CACHE_ROTATION_PROBE_BUDGET,
                    ) != rotation_debt::DebtProbe::NoDebt
                },
                &|| {
                    let now = now_ms();
                    current_cache_holder(probe_db, &repository, session_id, now)
                        .map(|record| cache_activity::describe_holder(&record, now))
                },
            );
            cache_activity::leave();
            // Whatever grant the downgrade holds on failure is released here.
            let (downgrade_wait, held) =
                self.release_grant_after_error(downgraded, &mut coordinator, &mut grant, || {
                    require_preparation_storage_with_cache_root(
                        &storage_root,
                        &storage_paths,
                        cache_root_binding.as_ref(),
                    )
                })?;
            shared_cache_wait_ms =
                shared_cache_wait_ms.saturating_add(downgrade_wait.as_millis() as u64);
            if held == SharedCacheMode::Shared {
                drop(exclusive_section_span.take());
            } else {
                // Back alone because a rotation may be unfinished: recover it
                // (no budget check, that ran already) before any step runs.
                let mut next_renewal = Instant::now();
                let mut progress = |force: bool| -> Result<(), PreparationError> {
                    cache_activity::tick();
                    if force || Instant::now() >= next_renewal {
                        let (Some(coordinator), Some(grant)) =
                            (coordinator.as_mut(), grant.as_mut())
                        else {
                            return Err(PreparationError::LivenessIncomplete {
                                reason: "shared-cache lease is unavailable during recovery".into(),
                            });
                        };
                        grant.lease = coordinator.renew(
                            &grant.lease.lease_id,
                            grant.lease.generation,
                            &grant.ownership_token,
                            PREPARATION_LEASE_TTL_SECONDS,
                        )?;
                        next_renewal =
                            Instant::now() + Duration::from_secs(PREPARATION_LEASE_TTL_SECONDS / 3);
                    }
                    Ok(())
                };
                let recovered = shared_cache_budget(
                    None,
                    &digest,
                    self,
                    binding,
                    None,
                    &mut progress,
                    SharedCacheScanLimits::default(),
                );
                cache_activity::leave();
                let recovered = self.release_grant_after_error(
                    recovered,
                    &mut coordinator,
                    &mut grant,
                    || {
                        require_preparation_storage_with_cache_root(
                            &storage_root,
                            &storage_paths,
                            cache_root_binding.as_ref(),
                        )
                    },
                )?;
                // The probe could not rule out that the measured store was
                // rotated away in the gap: its result must not outlive it,
                // as on the normal path after a rotation.
                self.forget_shared_cache_measurement();
                if recovered.is_some() {
                    rotation = recovered;
                }
            }
        }
        if let Some(cache_dir) = &cache_dir {
            let create_cache_dir = require_preparation_storage_with_cache_root(
                &storage_root,
                &storage_paths,
                cache_root_binding.as_ref(),
            )
            .and_then(|()| {
                fs::create_dir_all(cache_dir).map_err(|source| PreparationError::Io {
                    path: cache_dir.clone(),
                    source,
                })
            });
            self.release_grant_after_error(create_cache_dir, &mut coordinator, &mut grant, || {
                require_preparation_storage_with_cache_root(
                    &storage_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            })?;
        }
        let package_store_scope = config
            .shared_cache
            .as_ref()
            .map_or_else(Default::default, |cache| cache.package_store);
        let mut package_store_report = cache_dir.as_deref().map(|cache_dir| {
            let mut report = prepare_package_store(
                &root,
                cache_dir,
                package_store_scope,
                &repository_identity(self),
                probes.clone(),
            );
            report.cache_root_placement = cache_root_placement.clone();
            report
        });
        // The directory the manager variables point into: the repository
        // store, an isolated fallback, or (explicit `per_input`) the digest
        // directory itself, which is what `None` selects.
        // Record the configured cap where storage sweeps read it.
        if let (Some(report), Some(cache)) =
            (package_store_report.as_ref(), config.shared_cache.as_ref())
            && report.scope == package_store::PackageStoreScope::Repository
            && let Some(packages_dir) = report.path.parent()
        {
            crate::warn_unrecorded(
                "record the shared package store's cap",
                package_store::write_store_cap(packages_dir, cache.max_bytes),
            );
        }
        let shared_store_root = package_store_report
            .as_ref()
            .filter(|report| cache_dir.as_deref() != Some(report.path.as_path()))
            .map(|report| report.path.clone());

        // One of the host's install slots, in arrival order with every other
        // repository's preparations, for up to the whole `--wait`: with only
        // what the cache wait had left, a preparation that queued for the
        // cache longer than `--wait` failed at once on a busy pool and lost
        // its place in both queues.
        // Taken after the shared-cache lease: a slot holder never waits for a
        // cache lease, so the two cannot deadlock.
        let parent_slot = std::env::var(install_cap::PARENT_SLOT_ENV)
            .ok()
            .filter(|lease| !lease.is_empty());
        let mut slot_renewal_failures = 0_u64;
        let (mut install_slot, mut install_slot_report) = match self
            .storage_context()
            .host_resource_db_path
            .clone()
        {
            Some(resource_db_path) => {
                let host_state = self.storage_context().host_state_dir.clone();
                match install_cap::acquire_install_slot(
                    &resource_db_path,
                    host_state.as_deref(),
                    &repository_identity(self),
                    session_id,
                    &root,
                    wait,
                    // Set when this preparation runs inside another's step.
                    parent_slot.as_deref(),
                    install_history::known_short(self.main_root(), &digest),
                    || renew_cache_for_install_slot(coordinator.as_mut(), grant.as_mut(), now_ms()),
                ) {
                    Ok((slot, report)) => (Some(slot), Some(report)),
                    Err(install_cap::InstallSlotError::Cache(error)) => {
                        release_grant_best_effort(&mut coordinator, &mut grant);
                        return Err(PreparationError::from(error).into());
                    }
                    Err(install_cap::InstallSlotError::Refused(refusal)) => {
                        release_grant_best_effort(&mut coordinator, &mut grant);
                        return Err(PreparationError::InstallSlotUnavailable {
                            session_id,
                            limit: refusal.limit,
                            holders: refusal.holders,
                            waited_ms: refusal.waited_ms,
                            timed_out: refusal.timed_out,
                            next_action: refusal.next_action(session_id),
                            reason: refusal.reason,
                        }
                        .into());
                    }
                }
            }
            None => (None, None),
        };
        // Admission can follow a long final attempt or reuse a parent slot.
        // Neither path necessarily called the conflict callback.
        if let Err(error) =
            renew_cache_for_install_slot(coordinator.as_mut(), grant.as_mut(), now_ms())
        {
            release_grant_best_effort(&mut coordinator, &mut grant);
            drop(install_slot.take());
            return Err(PreparationError::from(error).into());
        }
        // The queue callback has finished updating the grant. Hand it off
        // before even the first storage probe or record write can stall.
        // On early return the keeper joins on drop.
        let mut lease_keeper = match (resource_db_path.as_ref(), grant.as_ref()) {
            (Some(path), Some(held)) => Some(lease_keeper::LeaseKeeper::start(
                path.clone(),
                held.clone(),
                PREPARATION_LEASE_TTL_SECONDS,
            )),
            _ => None,
        };
        // The slot wait may have been long: no install starts below the
        // free-space reserve.
        if let Err(error) = require_preparation_storage_with_cache_root(
            &storage_root,
            &storage_paths,
            cache_root_binding.as_ref(),
        ) {
            let error = BrokerOpError::from(error);
            let recovery_persisted = self.persist_storage_refusal(&error);
            let lease_released = release_grant_best_effort(&mut coordinator, &mut grant);
            drop(install_slot.take());
            if recovery_persisted && lease_released {
                self.start_storage_recovery_worker();
            }
            return Err(error);
        }

        let started_at = now_ms();
        let mut record = PreparationRecord {
            schema_version: PREPARATION_SCHEMA_VERSION,
            session_id,
            state: PreparationState::InProgress,
            digest: digest.clone(),
            source_digest,
            started_at,
            completed_at: None,
            failed_step: None,
            exit_code: None,
            host_lease_id: grant.as_ref().map(|grant| grant.lease.lease_id.clone()),
            host_lease_generation: grant.as_ref().map(|grant| grant.lease.generation),
            package_store: None,
            runtimes: probes.clone(),
            steps: Vec::new(),
        };
        let state_path = record_path(self.main_root(), session_id);
        self.release_grant_after_error(
            write_record(&state_path, &record),
            &mut coordinator,
            &mut grant,
            || {
                require_preparation_storage_with_cache_root(
                    &storage_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            },
        )?;

        let mut results = Vec::new();
        let main_root = self.main_root().to_path_buf();
        let mut heartbeat = PreparationHeartbeat::new(Instant::now());
        let mut step_timings: Vec<PreparationStepTiming> = Vec::new();
        // Set once a renewal finds the lease quarantined: renewing again
        // would fail the same way, and the quarantined lease still excludes
        // other holders while this process runs.
        let mut lease_quarantined_during_step = false;
        let step_log_path = step_output::log_path(
            self.session_scratch_dir(session_id).as_deref(),
            self.main_root(),
            session_id,
        );
        let mut step_log = String::new();
        let mut restored_without_command = false;
        for (index, step) in config.steps.iter().enumerate() {
            if resumed_steps.contains(&step.name) {
                step_timings.push(PreparationStepTiming::ran(
                    index,
                    step,
                    offline,
                    Duration::ZERO,
                    "ok",
                ));
                record.steps = preparation_step_timings(&config.steps, &step_timings);
                crate::phase_telemetry::add("prepare_step_resumed_after_uncertain", Duration::ZERO);
                eprintln!(
                    "preparation step {:?} finished before the interrupted run stopped and its \
                     outputs verify: not run again",
                    step.name
                );
                continue;
            }
            // A step that opted in reuses an earlier session's identical
            // outputs by clone: `clone` skips the command, `seed` still runs
            // it over the cloned tree.
            let restore_started = Instant::now();
            let mut snapshot_key: Option<String> = None;
            let mut outputs_preexisted = true;
            if step.restore != PreparationRestore::None
                && let Some(report) = package_store_report.as_ref()
            {
                let store = report.path.clone();
                let import_method = report.import_method;
                outputs_preexisted = step.outputs.iter().any(|output| {
                    fs::symlink_metadata(root.join(output.trim_end_matches(['/', '\\']))).is_ok()
                });
                renew_cache_lease_best_effort(&mut coordinator, &mut grant);
                let attempt = if import_method != package_store::PackageImportMethod::Clone {
                    Err(step_snapshot::MissReason::CloneUnsupported)
                } else {
                    step_snapshot::step_key(&root, step, &probes).map(|key| {
                        let _span = crate::phase_telemetry::span("prepare_step_restore");
                        let outcome = step_snapshot::restore(&store, &key, step, &root);
                        (key, outcome)
                    })
                };
                let mut entry = serde_json::json!({
                    "step": step.name,
                    "mode": step.restore,
                });
                match attempt {
                    Ok((key, step_snapshot::RestoreOutcome::Restored { elapsed })) => {
                        crate::phase_telemetry::add("prepare_step_restore_hit", Duration::ZERO);
                        crate::phase_telemetry::add("prepare_step_restore_clone", elapsed);
                        entry["outcome"] = "hit".into();
                        entry["key"] = serde_json::json!(&key[..12]);
                        entry["clone_ms"] = u64::try_from(elapsed.as_millis())
                            .unwrap_or(u64::MAX)
                            .into();
                        outputs_preexisted = true;
                        if step.restore == PreparationRestore::Clone {
                            restored_without_command = true;
                        }
                        snapshot_key = Some(key);
                    }
                    Ok((key, step_snapshot::RestoreOutcome::Miss(reason))) => {
                        entry["outcome"] = "miss".into();
                        entry["reason"] = reason.as_str().into();
                        entry["key"] = serde_json::json!(&key[..12]);
                        crate::phase_telemetry::add("prepare_step_restore_miss", Duration::ZERO);
                        crate::phase_telemetry::add_keyed(
                            "prepare_step_restore_miss_reason",
                            reason.as_str(),
                            Duration::ZERO,
                        );
                        snapshot_key = Some(key);
                    }
                    Err(reason) => {
                        entry["outcome"] = "miss".into();
                        entry["reason"] = reason.as_str().into();
                        crate::phase_telemetry::add("prepare_step_restore_miss", Duration::ZERO);
                        crate::phase_telemetry::add_keyed(
                            "prepare_step_restore_miss_reason",
                            reason.as_str(),
                            Duration::ZERO,
                        );
                    }
                }
                crate::phase_telemetry::attach_bounded_sample("prepare_step_restores", entry, 8);
                renew_cache_lease_best_effort(&mut coordinator, &mut grant);
            }
            if restored_without_command {
                restored_without_command = false;
                let restored_in = restore_started.elapsed();
                step_timings.push(PreparationStepTiming::ran(
                    index,
                    step,
                    offline,
                    restored_in,
                    "restored",
                ));
                record.steps = preparation_step_timings(&config.steps, &step_timings);
                attach_preparation_steps(&record.steps);
                results.push(PreparationStepResult {
                    name: step.name.clone(),
                    exit_code: Some(0),
                    succeeded: true,
                    duration_ms: u64::try_from(restored_in.as_millis()).unwrap_or(u64::MAX),
                    volume_bytes_allocated: None,
                });
                match missing_step_outputs(&root, step) {
                    Ok(absent) if absent.is_empty() => {}
                    _ => {
                        record.state = PreparationState::Failed;
                        record.failed_step = Some(step.name.clone());
                        record.completed_at = Some(now_ms());
                        best_effort_failed_preparation_cleanup(
                            || write_record(&state_path, &record),
                            || release_grant(&mut coordinator, &mut grant),
                        );
                        return Err(PreparationError::MissingOutputs {
                            step: step.name.clone(),
                            paths: step.outputs.join(", "),
                        }
                        .into());
                    }
                }
                if let Err(error) = self.write_preparation_outcome(session_id, &state_path, &record)
                {
                    crate::warn_unrecorded(
                        "record a finished preparation step",
                        Err::<(), _>(error),
                    );
                }
                eprintln!(
                    "preparation step {:?} restored from a shared snapshot: command not run",
                    step.name
                );
                continue;
            }
            #[cfg(test)]
            before_step_test_hook::run();
            // Unattended bulk deleters on this volume yield the disk while
            // the step runs.
            let _foreground_io =
                crate::foreground_io::ForegroundIoMark::enter("preparation", &root);
            let step_started = Instant::now();
            let step_free_before = package_store::volume_free_bytes(&root);
            let _step_span = crate::phase_telemetry::span("preparation_step");
            cache_activity::enter(
                cache_activity::PreparationCacheOperation::PreparationStep,
                Some(step.name.clone()),
                false,
            );
            let command = if offline {
                step.offline_command
                    .as_ref()
                    .expect("validated offline command")
            } else {
                &step.command
            };
            let mut step_capture = None;
            let step_result = require_preparation_storage_with_cache_root(
                &main_root,
                &storage_paths,
                cache_root_binding.as_ref(),
            )
            .inspect_err(|_| {
                crate::phase_telemetry::add(
                    "prepare_storage_refused_before_dispatch",
                    Duration::ZERO,
                );
            })
            .map_err(BrokerOpError::from)
            .and_then(|()| {
                let mut environment = preparation_step_environment_with_store(
                    cache_dir.as_deref(),
                    shared_store_root.as_deref(),
                    step,
                )
                .map_err(BrokerOpError::from)?;
                // A preparation started by this step runs under this slot,
                // or under the parent slot this preparation itself reused.
                if let Some(lease) = install_slot
                    .as_ref()
                    .and_then(install_cap::InstallSlot::lease_id)
                    .map(str::to_owned)
                    .or_else(|| parent_slot.clone())
                {
                    environment.push((install_cap::PARENT_SLOT_ENV.into(), lease));
                }
                let (supervisor, capture) = match next_supervisor.take() {
                    Some(supervisor) => supervisor,
                    None => self.start_preparation_exec_supervisor()?,
                };
                step_capture = capture;
                self.guarded_preparation_exec_with_supervisor(
                    session_id,
                    command,
                    &environment,
                    supervisor,
                    || {
                        cache_activity::tick();
                        heartbeat.tick(
                            Instant::now(),
                            || {
                                // The build reserve was checked before the
                                // step was dispatched; a running step needs
                                // room to finish and to record its outcome.
                                require_running_step_storage(
                                    &main_root,
                                    &install_paths,
                                    &bookkeeping_paths,
                                    cache_root_binding.as_ref(),
                                )
                            },
                            || {
                                if !lease_quarantined_during_step
                                    && let (Some(coordinator), Some(grant)) =
                                        (coordinator.as_mut(), grant.as_mut())
                                {
                                    match coordinator.renew(
                                        &grant.lease.lease_id,
                                        grant.lease.generation,
                                        &grant.ownership_token,
                                        PREPARATION_LEASE_TTL_SECONDS,
                                    ) {
                                        Ok(lease) => grant.lease = lease,
                                        Err(error)
                                            if !outcome_recovery::renewal_failure_stops_step(
                                                &error,
                                            ) =>
                                        {
                                            lease_quarantined_during_step = true;
                                            crate::phase_telemetry::add(
                                                "prepare_lease_quarantined_step_continued",
                                                Duration::ZERO,
                                            );
                                            eprintln!(
                                                "warning: session {session_id}'s preparation \
                                                 lease passed its {PREPARATION_LEASE_TTL_SECONDS}s \
                                                 expiry while a step ran and was quarantined; it \
                                                 still excludes other holders while this process \
                                                 runs, so the step continues"
                                            );
                                        }
                                        Err(error) => return Err(PreparationError::from(error)),
                                    }
                                }
                                // Never stops a running install; see
                                // `InstallSlot::renew_best_effort`.
                                if let Some(slot) = install_slot.as_mut()
                                    && !slot.renew_best_effort()
                                {
                                    slot_renewal_failures += 1;
                                }
                                Ok(())
                            },
                        )
                    },
                )
            });
            let output_log = match step_capture.take() {
                Some(capture) => {
                    let output = capture.finish();
                    let outcome = match &step_result {
                        Ok(report) => preparation_step_outcome(report),
                        Err(error) => preparation_step_error_outcome(error),
                    };
                    step_log = step_output::bounded_log(
                        &step_log,
                        &step_output::render_section(&step.name, outcome, &output),
                        step_output::LOG_MAX_BYTES,
                    );
                    match step_output::write_log(&step_log_path, &step_log) {
                        Ok(()) => format!(" (last lines: {})", step_log_path.display()),
                        Err(error) => {
                            crate::warn_unrecorded(
                                "write the preparation step output log",
                                Err::<(), _>(error),
                            );
                            String::new()
                        }
                    }
                }
                None => String::new(),
            };
            let report = match step_result {
                Ok(report) => report,
                Err(error) => {
                    if !output_log.is_empty() {
                        eprintln!("preparation step {:?} output{output_log}", step.name);
                    }
                    if matches!(
                        &error,
                        BrokerOpError::Preparation(PreparationError::CommandOutcomeUnknown { .. })
                    ) {
                        crate::session_auto_close::set_refusal_action(
                            outcome_recovery::uncertain_outcome_retry_action(session_id),
                        );
                    }
                    step_timings.push(PreparationStepTiming::ran(
                        index,
                        step,
                        offline,
                        step_started.elapsed(),
                        preparation_step_error_outcome(&error),
                    ));
                    record.steps = preparation_step_timings(&config.steps, &step_timings);
                    attach_preparation_steps(&record.steps);
                    let restart_storage_worker = route_preparation_command_failure(
                        &error,
                        PreparationCommandFailureContext {
                            step: &step.name,
                            state_path: &state_path,
                            record: &mut record,
                            coordinator: &mut coordinator,
                            grant: &mut grant,
                            exit_code: None,
                            write_exit_code: false,
                        },
                        |error| {
                            self.recover_storage_pressure_after_command_failure(error, || {
                                require_preparation_storage_with_cache_root(
                                    &main_root,
                                    &storage_paths,
                                    cache_root_binding.as_ref(),
                                )
                            })
                        },
                    );
                    if restart_storage_worker {
                        self.start_storage_recovery_worker();
                    }
                    return Err(error);
                }
            };
            let step_elapsed = step_started.elapsed();
            let step_succeeded = preparation_step_succeeded(&report);
            if step_succeeded && !report.ownership_ok {
                warn_preparation_step_ownership(session_id, &step.name, &report);
            }
            step_timings.push(PreparationStepTiming::ran(
                index,
                step,
                offline,
                step_elapsed,
                preparation_step_outcome(&report),
            ));
            record.steps = preparation_step_timings(&config.steps, &step_timings);
            attach_preparation_steps(&record.steps);
            results.push(PreparationStepResult {
                name: step.name.clone(),
                exit_code: report.exit_code,
                succeeded: step_succeeded,
                duration_ms: u64::try_from(step_elapsed.as_millis()).unwrap_or(u64::MAX),
                volume_bytes_allocated: package_store::allocated_between(
                    step_free_before,
                    package_store::volume_free_bytes(&root),
                ),
            });
            if !step_succeeded {
                let error = PreparationError::StepFailed {
                    step: step.name.clone(),
                    exit_code: report.exit_code,
                    session_id,
                    output_log: output_log.clone(),
                };
                let error = BrokerOpError::from(error);
                let restart_storage_worker = route_preparation_command_failure(
                    &error,
                    PreparationCommandFailureContext {
                        step: &step.name,
                        state_path: &state_path,
                        record: &mut record,
                        coordinator: &mut coordinator,
                        grant: &mut grant,
                        exit_code: report.exit_code,
                        write_exit_code: true,
                    },
                    |error| {
                        self.recover_storage_pressure_after_command_failure(error, || {
                            require_preparation_storage_with_cache_root(
                                &main_root,
                                &storage_paths,
                                cache_root_binding.as_ref(),
                            )
                        })
                    },
                );
                if restart_storage_worker {
                    self.start_storage_recovery_worker();
                }
                return Err(error);
            }
            if let Err(cache_error) =
                ensure_preparation_cache_root_binding(cache_root_binding.as_ref())
            {
                let error = BrokerOpError::from(cache_error);
                let recovery_persisted =
                    self.recover_storage_pressure_after_command_failure(&error, || {
                        require_preparation_storage_with_cache_root(
                            &main_root,
                            &storage_paths,
                            cache_root_binding.as_ref(),
                        )
                    });
                record.state = PreparationState::Failed;
                record.failed_step = Some(step.name.clone());
                record.exit_code = report.exit_code;
                record.completed_at = Some(now_ms());
                let lease_released = best_effort_failed_preparation_cleanup(
                    || write_record(&state_path, &record),
                    || release_grant(&mut coordinator, &mut grant),
                );
                if recovery_persisted && lease_released {
                    self.start_storage_recovery_worker();
                }
                return Err(error);
            }
            let absent = match missing_step_outputs(&root, step) {
                Ok(absent) => absent,
                Err(error) => {
                    record.state = PreparationState::Failed;
                    record.failed_step = Some(step.name.clone());
                    record.completed_at = Some(now_ms());
                    best_effort_failed_preparation_cleanup(
                        || write_record(&state_path, &record),
                        || release_grant(&mut coordinator, &mut grant),
                    );
                    return Err(error.into());
                }
            };
            if !absent.is_empty() {
                record.state = PreparationState::Failed;
                record.failed_step = Some(step.name.clone());
                record.completed_at = Some(now_ms());
                best_effort_failed_preparation_cleanup(
                    || write_record(&state_path, &record),
                    || release_grant(&mut coordinator, &mut grant),
                );
                return Err(PreparationError::MissingOutputs {
                    step: step.name.clone(),
                    paths: absent.join(", "),
                }
                .into());
            }
            // Leave a snapshot for the next session with the same inputs,
            // only from a run that started with no outputs: a command run
            // over stale outputs may have left more than it produces.
            if let (Some(key), Some(report)) =
                (snapshot_key.as_ref(), package_store_report.as_ref())
                && !outputs_preexisted
            {
                renew_cache_lease_best_effort(&mut coordinator, &mut grant);
                let _span = crate::phase_telemetry::span("prepare_step_snapshot_write");
                let written = step_snapshot::write(&report.path, key, step, &root);
                renew_cache_lease_best_effort(&mut coordinator, &mut grant);
                match written {
                    Ok(step_snapshot::WriteOutcome::Written { elapsed, pruned }) => {
                        crate::phase_telemetry::add("prepare_step_snapshot_written", elapsed);
                        if pruned > 0 {
                            crate::phase_telemetry::add(
                                "prepare_step_snapshot_pruned",
                                Duration::ZERO,
                            );
                        }
                    }
                    Ok(step_snapshot::WriteOutcome::AlreadyPresent) => {
                        crate::phase_telemetry::add(
                            "prepare_step_snapshot_already_present",
                            Duration::ZERO,
                        );
                    }
                    Err(error) => {
                        crate::phase_telemetry::add(
                            "prepare_step_snapshot_write_failed",
                            Duration::ZERO,
                        );
                        eprintln!(
                            "warning: aethyme could not snapshot step {:?} for other sessions; they install it themselves: {error}",
                            step.name
                        );
                    }
                }
            }
            // Record the finished step: a run interrupted from here on
            // resumes after it (or, after the last step, is accepted)
            // instead of installing again. Best effort.
            if let Err(error) = self.write_preparation_outcome(session_id, &state_path, &record) {
                crate::warn_unrecorded("record a finished preparation step", Err::<(), _>(error));
            }
        }
        if let Some(slot) = install_slot.take() {
            slot.release();
        }
        if let Some(report) = install_slot_report.as_mut() {
            report.renewal_failures = slot_renewal_failures;
        }
        // Share the outputs' bytes through the pool in the package store
        // while the cache lease still protects the store from rotation.
        if let Some(report) = package_store_report.as_mut() {
            let share = {
                let _span = crate::phase_telemetry::span("prepare_output_share");
                let roots = prepared_output_roots(&root, &config);
                output_share::share_outputs(
                    &output_share::OutputShareRequest {
                        worktree: &root,
                        roots,
                        store: &report.path,
                        import_method: report.import_method,
                        budget: output_share::OUTPUT_SHARE_BUDGET,
                    },
                    &mut || {
                        let (Some(coordinator), Some(grant)) =
                            (coordinator.as_mut(), grant.as_mut())
                        else {
                            return true;
                        };
                        match coordinator.renew(
                            &grant.lease.lease_id,
                            grant.lease.generation,
                            &grant.ownership_token,
                            PREPARATION_LEASE_TTL_SECONDS,
                        ) {
                            Ok(lease) => {
                                grant.lease = lease;
                                true
                            }
                            Err(_) => false,
                        }
                    },
                )
            };
            crate::phase_telemetry::attach(
                "prepare_dependency_sharing",
                share.metric(report.import_method),
            );
            report.output_share = Some(share);
        }
        if let Some(keeper) = lease_keeper.take() {
            let kept = keeper.stop();
            if kept.renewals > 0 {
                crate::phase_telemetry::attach(
                    "prepare_lease_keeper",
                    serde_json::json!({
                        "renewals": kept.renewals,
                        "failures": kept.failures,
                        "stopped_inactive": kept.stopped_inactive,
                    }),
                );
            }
        }
        release_grant(&mut coordinator, &mut grant)?;
        drop(exclusive_section_span);
        drop(lease_held_span);
        let shared_cache_operations = cache_activity_guard
            .take()
            .map(cache_activity::ActivityGuard::finish)
            .unwrap_or_default();
        if let Some(report) = package_store_report.as_mut() {
            report.volume_free_bytes_after = package_store::volume_free_bytes(&root);
            report.volume_bytes_allocated = package_store::allocated_between(
                report.volume_free_bytes_before,
                report.volume_free_bytes_after,
            );
        }
        self.record_package_store_volume(package_store_report.as_ref());
        record.state = PreparationState::Current;
        record.completed_at = Some(now_ms());
        record.host_lease_id = None;
        record.host_lease_generation = None;
        record.package_store = package_store_report.clone();
        record.runtimes = probes;
        self.release_grant_after_error(
            self.write_preparation_outcome(session_id, &state_path, &record),
            &mut coordinator,
            &mut grant,
            || {
                require_preparation_storage_with_cache_root(
                    &storage_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            },
        )?;
        // The lease is released: the measurement holds none, but it should
        // not compete with this prepare's own steps either.
        if shared_cache_background_measurement
            .as_ref()
            .is_some_and(|report| report.queued.is_some())
        {
            self.start_preparation_cache_measurement_worker();
        }
        Ok(PreparationReport {
            schema_version: PREPARATION_REPORT_SCHEMA_VERSION,
            session_id,
            digest,
            state: PreparationState::Current,
            offline,
            shared_cache_coordinated: shared,
            shared_cache_wait_ms,
            shared_cache_mode: shared.then_some(acquired_mode),
            shared_cache_rotation: rotation,
            shared_cache_operations,
            shared_cache_background_measurement,
            steps: results,
            cache_outcome,
            package_store: package_store_report,
            install_slot: install_slot_report,
            next_action: "continue work in the prepared session".into(),
        })
    }
}

pub(crate) fn load_config(root: &Path) -> Result<Option<PreparationConfig>, PreparationError> {
    // `.aethyme/prepare.toml`, `.yaml` or `.yml` (#1223), as TOML text.
    match aethyme_config::read_config_toml(&root.join(aethyme_config::CONFIG_DIR), "prepare") {
        Ok(Some((_, text))) => parse_config(&text).map(Some),
        Ok(None) => Ok(None),
        Err(error) => Err(config_source_error(error)),
    }
}

fn config_source_error(error: aethyme_config::ConfigSourceError) -> PreparationError {
    PreparationError::InvalidConfig {
        path: error.path().map_or_else(
            || PREPARATION_CONFIG_RELPATH.into(),
            |path| path.display().to_string(),
        ),
        reason: error.to_string(),
    }
}

/// Parse and validate preparation configuration already read from an exact
/// source, a checkout file or a committed blob alike.
pub(crate) fn parse_config(text: &str) -> Result<PreparationConfig, PreparationError> {
    let mut config: PreparationConfig =
        toml::from_str(text).map_err(|error| PreparationError::InvalidConfig {
            path: PREPARATION_CONFIG_RELPATH.into(),
            reason: error.to_string(),
        })?;
    for step in &mut config.steps {
        step.shared_package_caches.sort_unstable();
    }
    if config.shared_cache.is_none()
        && config
            .steps
            .iter()
            .any(|step| step.cache == PreparationCachePolicy::RepositoryShared)
    {
        config.shared_cache = Some(SharedCacheBudget::default());
    }
    // Zero no longer means "unbounded": the repository store holds the shared
    // package store, which must stay reclaimable. It means the default cap.
    if let Some(cache) = config.shared_cache.as_mut()
        && cache.max_bytes == 0
    {
        cache.max_bytes = default_shared_cache_max_bytes();
    }
    validate_config(&config)?;
    Ok(config)
}

fn validate_config(config: &PreparationConfig) -> Result<(), PreparationError> {
    if config.schema_version != PREPARATION_SCHEMA_VERSION {
        return Err(invalid_config(format!(
            "unsupported schema {}; expected {PREPARATION_SCHEMA_VERSION}",
            config.schema_version
        )));
    }
    if config.steps.is_empty() {
        return Err(invalid_config("steps must not be empty"));
    }
    // A budget on a store that is never shared is a configuration mistake
    // rather than a harmless no-op: it reads as a disk bound that is not being
    // applied, which is the belief the field exists to remove.
    if config.shared_cache.is_some()
        && !config
            .steps
            .iter()
            .any(|step| step.cache == PreparationCachePolicy::RepositoryShared)
    {
        return Err(invalid_config(
            "shared_cache requires at least one step with cache = \"repository_shared\"",
        ));
    }
    if let Some(cache) = &config.shared_cache
        && !(1..=SHARED_CACHE_MAX_CONCURRENT).contains(&cache.max_concurrent)
    {
        return Err(invalid_config(format!(
            "shared_cache.max_concurrent must be 1..={SHARED_CACHE_MAX_CONCURRENT}"
        )));
    }
    // The managed-storage owner is granted the cache key alone and accounts
    // for growth as the only writer; it has no rule for a second writer.
    if config.managed_storage.is_some()
        && config
            .shared_cache
            .as_ref()
            .is_some_and(|cache| cache.max_concurrent > 1)
    {
        return Err(invalid_config(
            "shared_cache.max_concurrent above 1 cannot be combined with managed_storage",
        ));
    }
    let mut runtime_names = BTreeSet::new();
    for runtime in &config.runtimes {
        validate_name_and_command("runtime", &runtime.name, &runtime.command)?;
        if !runtime_names.insert(runtime.name.as_str()) {
            return Err(invalid_config(format!(
                "duplicate runtime {:?}",
                runtime.name
            )));
        }
    }
    let mut names = BTreeSet::new();
    for step in &config.steps {
        validate_name_and_command("step", &step.name, &step.command)?;
        if !names.insert(step.name.as_str()) {
            return Err(invalid_config(format!("duplicate step {:?}", step.name)));
        }
        if !step.shared_package_caches.is_empty()
            && step.cache != PreparationCachePolicy::RepositoryShared
        {
            return Err(invalid_config(format!(
                "step {:?} shared_package_caches requires cache = \"repository_shared\"",
                step.name
            )));
        }
        let mut package_caches = BTreeSet::new();
        for package_cache in &step.shared_package_caches {
            if !package_caches.insert(*package_cache) {
                return Err(invalid_config(format!(
                    "step {:?} declares duplicate shared package cache {:?}",
                    step.name, package_cache
                )));
            }
        }
        if step.outputs.is_empty() {
            return Err(invalid_config(format!(
                "step {:?} must declare at least one output",
                step.name
            )));
        }
        if step.restore != PreparationRestore::None {
            if step.cache != PreparationCachePolicy::RepositoryShared {
                return Err(invalid_config(format!(
                    "step {:?} restore requires cache = \"repository_shared\"",
                    step.name
                )));
            }
            if let Some(output) = step
                .outputs
                .iter()
                .find(|output| !output.ends_with(['/', '\\']))
            {
                return Err(invalid_config(format!(
                    "step {:?} restore needs every output to be a directory with a trailing \"/\"; {output:?} is not",
                    step.name
                )));
            }
        }
        if let Some(command) = &step.offline_command {
            validate_name_and_command("offline step", &step.name, command)?;
        }
        for path in step.inputs.iter().chain(&step.outputs) {
            validate_relative_path(path)?;
        }
    }
    if let Some(profile) = &config.managed_storage {
        validate_managed_storage_profile(config, profile)?;
    }
    Ok(())
}

#[cfg(test)]
fn preparation_step_environment(
    cache_dir: Option<&Path>,
    step: &PreparationStep,
) -> Result<Vec<(String, String)>, PreparationError> {
    preparation_step_environment_with_store(cache_dir, None, step)
}

/// The step's `AETHYME_PREPARE_*` variables. Manager stores live under
/// `store_root` when one is given (the repository-wide store) and under the
/// digest directory `cache_dir` otherwise (`per_input` isolation).
fn preparation_step_environment_with_store(
    cache_dir: Option<&Path>,
    store_root: Option<&Path>,
    step: &PreparationStep,
) -> Result<Vec<(String, String)>, PreparationError> {
    let Some(cache_dir) = cache_dir else {
        return Ok(Vec::new());
    };
    let package_root = store_root.unwrap_or(cache_dir);
    let mut environment = vec![(
        "AETHYME_PREPARE_CACHE_DIR".into(),
        cache_dir.to_string_lossy().into_owned(),
    )];
    for package_cache in &step.shared_package_caches {
        // A digest directory from before the shared store holds a real
        // directory under this name: keep using it, so the variable and the
        // `$AETHYME_PREPARE_CACHE_DIR/<name>` spelling name the same store.
        let legacy = fs::symlink_metadata(cache_dir.join(package_cache.directory_name()))
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
        let root = if legacy { cache_dir } else { package_root };
        let path = ensure_shared_package_cache_directory(root, package_cache.directory_name())?;
        environment.push((
            package_cache.environment_variable().into(),
            path.to_string_lossy().into_owned(),
        ));
    }
    Ok(environment)
}

/// Why an explicit operator preparation-cache root was used instead of the
/// configured or automatic placement.
const OPERATOR_ROOT_WINS: &str = "an explicit preparation-cache root takes precedence";

impl Broker {
    /// Resolve `[shared_cache] root = "auto"`: the host root when it shares
    /// `worktree`'s volume (or the volumes cannot be compared), otherwise the
    /// worktree-volume root, falling back to the host root when that root
    /// cannot be initialized there. Nothing is moved or removed: a store left
    /// under the other root keeps serving nothing and ages out through the
    /// storage sweep like any unused digest.
    fn auto_preparation_cache_root(
        &self,
        worktree: &Path,
    ) -> Result<
        (
            crate::broker::PreparationCacheRootBinding,
            SharedCacheRoot,
            String,
        ),
        PreparationError,
    > {
        let host = preparation_cache_root_binding_for_broker(self)?;
        if self
            .storage_context()
            .preparation_cache_root_override
            .is_some()
        {
            return Ok((host, SharedCacheRoot::Host, OPERATOR_ROOT_WINS.into()));
        }
        // The host root may not exist yet: compare its nearest existing
        // ancestor, which is on the volume the root will be created on.
        let host_volume_probe = host
            .path
            .ancestors()
            .find(|ancestor| ancestor.exists())
            .map(Path::to_path_buf);
        match host_volume_probe
            .as_deref()
            .and_then(|probe| package_store::same_volume(probe, worktree))
        {
            Some(true) => {
                return Ok((
                    host,
                    SharedCacheRoot::Host,
                    "the host cache root shares the checkout's volume".into(),
                ));
            }
            None => {
                return Ok((
                    host,
                    SharedCacheRoot::Host,
                    "the host cache root's volume could not be compared with the checkout's".into(),
                ));
            }
            Some(false) => {}
        }
        match self.initialize_worktree_volume_preparation_cache_root(worktree) {
            Ok(binding) if package_store::same_volume(&binding.path, worktree) == Some(true) => {
                Ok((
                    binding,
                    SharedCacheRoot::WorktreeVolume,
                    "the host cache root is on another volume than the checkout".into(),
                ))
            }
            Ok(_) => Ok((
                host,
                SharedCacheRoot::Host,
                "the worktree-volume cache root is not on the checkout's volume".into(),
            )),
            Err(error) => Ok((
                host,
                SharedCacheRoot::Host,
                format!("the worktree-volume cache root is unavailable: {error}"),
            )),
        }
    }
}

/// The outermost Git-ignored directories holding the declared outputs of
/// every step, relative to the checkout (see [`output_share::output_roots`]).
fn prepared_output_roots(root: &Path, config: &PreparationConfig) -> Vec<String> {
    let repository = crate::git::GitRepo::discover(root).ok();
    output_share::output_roots(
        root,
        config
            .steps
            .iter()
            .flat_map(|step| step.outputs.iter().map(String::as_str)),
        |candidate| {
            repository
                .as_ref()
                .is_some_and(|repository| repository.path_is_ignored(candidate))
        },
    )
}

/// Where a preparation whose repository store is unusable keeps its own
/// manager stores, inside its digest directory.
const ISOLATED_PACKAGE_STORES_DIR: &str = "isolated-package-stores";

/// Set up the package store for one preparation and describe it. A store
/// that cannot be created falls back to the digest directory (the earlier
/// layout) with a warning; a compatibility link that cannot be created is
/// only warned about. Neither fails the preparation.
fn prepare_package_store(
    worktree: &Path,
    cache_dir: &Path,
    scope: package_store::PackageStoreScope,
    repository: &str,
    runtimes: Vec<package_store::RuntimeIdentity>,
) -> package_store::PackageStoreReport {
    let names = PreparationPackageCache::ALL.map(PreparationPackageCache::directory_name);
    let volume_free_bytes_before = package_store::volume_free_bytes(worktree);
    let (path, scope, compatibility_links) = match scope {
        package_store::PackageStoreScope::Repository => {
            match package_store::ensure_shared_store(cache_dir, &names) {
                Ok(store_root) => {
                    let linked = package_store::link_digest_directory(cache_dir, &names)
                        .unwrap_or_else(|error| {
                            eprintln!(
                                "warning: aethyme could not link {} to the repository package store; commands using $AETHYME_PREPARE_CACHE_DIR/<store> keep a digest-specific store: {error}",
                                cache_dir.display()
                            );
                            Vec::new()
                        });
                    (store_root, scope, linked)
                }
                Err(error) => {
                    // The digest directory may already hold links to the
                    // unusable store; isolate this run's stores beside them.
                    let isolated = cache_dir.join(ISOLATED_PACKAGE_STORES_DIR);
                    eprintln!(
                        "warning: aethyme could not create the repository package store; this preparation uses isolated stores under {}: {error}",
                        isolated.display()
                    );
                    let path = match package_store::ensure_real_directory(&isolated) {
                        Ok(()) => isolated,
                        Err(_) => cache_dir.to_path_buf(),
                    };
                    (path, package_store::PackageStoreScope::PerInput, Vec::new())
                }
            }
        }
        package_store::PackageStoreScope::PerInput => (cache_dir.to_path_buf(), scope, Vec::new()),
    };
    let same_volume = package_store::same_volume(&path, worktree);
    let import_method = package_store::probe_import_method(&path, same_volume);
    package_store::PackageStoreReport {
        path,
        scope,
        key: package_store::PackageStoreKey {
            repository: repository.to_owned(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
        },
        runtimes,
        same_volume,
        import_method,
        compatibility_links,
        volume_free_bytes_before,
        volume_free_bytes_after: None,
        volume_bytes_allocated: None,
        cache_root_placement: None,
        output_share: None,
    }
}

/// Each declared runtime's executable, resolved as the preparation digest
/// resolves it (canonical path) with its size and modification time. Cheap:
/// no probe runs, so status reads can use it.
fn runtime_identities(
    root: &Path,
    config: &PreparationConfig,
) -> Vec<package_store::RuntimeIdentity> {
    config
        .runtimes
        .iter()
        .map(|runtime| {
            let executable = resolve_runtime_executable_before(root, &runtime.command[0], None)
                .ok()
                .flatten()
                .and_then(|path| path.canonicalize().ok());
            let metadata = executable.as_ref().and_then(|path| fs::metadata(path).ok());
            package_store::RuntimeIdentity {
                name: runtime.name.clone(),
                size: metadata.as_ref().map(fs::Metadata::len),
                modified_ns: metadata
                    .as_ref()
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|elapsed| u64::try_from(elapsed.as_nanos()).ok()),
                executable,
                runtime_identity: None,
                probe_sha256: None,
                probe_summary: None,
                unverified_reason: None,
            }
        })
        .collect()
}

/// Resolve every declared runtime and run its probe (bounded by
/// [`package_store::RUNTIME_PROBE_TIMEOUT`]) on exactly the resolved file,
/// in the checkout, with the environment the preparation steps inherit. A
/// probe that cannot start, fails or times out is `unverified`, with why.
fn run_runtime_probes(
    root: &Path,
    config: &PreparationConfig,
) -> Vec<package_store::RuntimeIdentity> {
    let mut identities = runtime_identities(root, config);
    for (identity, runtime) in identities.iter_mut().zip(&config.runtimes) {
        let started = Instant::now();
        let result = match identity.executable.as_deref() {
            Some(executable) => package_store::run_runtime_probe(
                root,
                executable,
                &runtime.command,
                package_store::RUNTIME_PROBE_TIMEOUT,
            ),
            None => Err("the runtime executable could not be resolved".into()),
        };
        let elapsed = started.elapsed();
        crate::phase_telemetry::add("runtime_probe", elapsed);
        match result {
            Ok(output) => {
                if elapsed >= package_store::RUNTIME_PROBE_SLOW {
                    crate::phase_telemetry::add("runtime_probe_slow", elapsed);
                }
                identity.runtime_identity = Some(package_store::RuntimeIdentityState::Verified);
                identity.probe_sha256 = Some(output.sha256);
                identity.probe_summary = output.summary;
            }
            Err(reason) => {
                crate::phase_telemetry::add("runtime_probe_unverified", Duration::ZERO);
                eprintln!(
                    "warning: aethyme runtime probe {:?} is unverified: {reason}; this preparation is keyed so no other run reuses it, and the next one probes again",
                    runtime.name
                );
                identity.runtime_identity = Some(package_store::RuntimeIdentityState::Unverified);
                identity.unverified_reason = Some(reason);
            }
        }
    }
    identities
}

/// How a preparation digest learns each runtime's probe output.
enum RuntimeKeys<'a> {
    /// Fresh probes a preparation just ran. An unverified probe is keyed on
    /// its executable plus `nonce`, so no other run computes the same key.
    Probed {
        probes: &'a [package_store::RuntimeIdentity],
        nonce: &'a str,
    },
    /// Status reads and storage sweeps: the output a preparation cached for
    /// exactly this executable and command, or an unverified key no
    /// preparation record can match.
    Cached,
}

/// A per-run nonce for unverified runtime keys.
fn unverified_runtime_nonce() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    hash_text(&format!("{}-{nanos}", std::process::id()))
}

/// The checkout's cached probe outputs, read within `deadline`; anything
/// missing or unreadable is an empty cache.
fn read_runtime_probe_cache(
    root: &Path,
    deadline: Option<Instant>,
) -> BTreeMap<String, package_store::CachedProbe> {
    let Some(path) = package_store::probe_cache_path(root) else {
        return BTreeMap::new();
    };
    let deadline = deadline.unwrap_or_else(|| Instant::now() + Duration::from_secs(5));
    match read_bounded_regular_file_for_liveness(&path, 1024 * 1024, deadline) {
        Ok(Some(bytes)) => package_store::parse_probe_cache(&bytes),
        _ => BTreeMap::new(),
    }
}

/// Record verified probe outputs in the checkout's cache. Returns the names
/// of runtimes whose output changed while their executable did not: an
/// unstable probe.
fn update_runtime_probe_cache(
    root: &Path,
    config: &PreparationConfig,
    probes: &[package_store::RuntimeIdentity],
) -> Vec<String> {
    let Some(path) = package_store::probe_cache_path(root) else {
        return Vec::new();
    };
    let mut cache = read_runtime_probe_cache(root, None);
    let mut unstable = Vec::new();
    for (probe, runtime) in probes.iter().zip(&config.runtimes) {
        let (true, Some(sha256)) = (probe.verified(), probe.probe_sha256.clone()) else {
            continue;
        };
        let key = package_store::probe_cache_key(&runtime.name, &runtime.command, probe);
        if cache
            .get(&key)
            .is_some_and(|previous| previous.sha256 != sha256)
        {
            unstable.push(runtime.name.clone());
        }
        cache.insert(
            key,
            package_store::CachedProbe {
                sha256,
                summary: probe.probe_summary.clone(),
                recorded_at_ms: now_ms(),
            },
        );
    }
    crate::warn_unrecorded(
        "record runtime probe outputs",
        package_store::write_probe_cache(&path, &cache),
    );
    unstable
}

/// Why a stale checkout's runtimes no longer match, for its status reason.
fn runtime_stale_reason(
    recorded: &[package_store::RuntimeIdentity],
    current: &[package_store::RuntimeIdentity],
    from_probe: bool,
) -> Option<String> {
    let mut changed = Vec::new();
    for previous in recorded {
        if previous.runtime_identity == Some(package_store::RuntimeIdentityState::Unverified) {
            changed.push(format!(
                "{} (unverified: {})",
                previous.name,
                previous
                    .unverified_reason
                    .as_deref()
                    .unwrap_or("probe failed")
            ));
        }
    }
    for runtime in current {
        let Some(previous) = recorded
            .iter()
            .find(|previous| previous.name == runtime.name)
        else {
            changed.push(format!("{} (not probed yet)", runtime.name));
            continue;
        };
        if !previous.verified() {
            continue;
        }
        if from_probe {
            if previous.probe_sha256 != runtime.probe_sha256 {
                changed.push(format!(
                    "{} (probe output now {:?})",
                    runtime.name,
                    runtime.probe_summary.as_deref().unwrap_or("")
                ));
            }
        } else if !previous.same_executable(runtime) {
            changed.push(format!(
                "{} (executable changed since its probe)",
                runtime.name
            ));
        }
    }
    (!changed.is_empty()).then(|| {
        format!(
            "runtime changed: {}; prepare runs the probes again",
            changed.join(", ")
        )
    })
}

fn ensure_shared_package_cache_directory(
    cache_root: &Path,
    directory_name: &str,
) -> Result<PathBuf, PreparationError> {
    let invalid = |path: &Path, reason: &str| PreparationError::SharedPackageCachePathInvalid {
        path: path.to_path_buf(),
        reason: reason.to_owned(),
    };
    let root_metadata =
        fs::symlink_metadata(cache_root).map_err(|source| PreparationError::Io {
            path: cache_root.to_path_buf(),
            source,
        })?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(invalid(
            cache_root,
            "the bound cache root is not a real directory",
        ));
    }
    let canonical_root = fs::canonicalize(cache_root).map_err(|source| PreparationError::Io {
        path: cache_root.to_path_buf(),
        source,
    })?;
    let path = cache_root.join(directory_name);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(invalid(&path, "symlinks are refused"));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(invalid(&path, "the existing path is not a directory"));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(source) => {
                return Err(PreparationError::Io {
                    path: path.clone(),
                    source,
                });
            }
        },
        Err(source) => return Err(PreparationError::Io { path, source }),
    }
    let metadata = fs::symlink_metadata(&path).map_err(|source| PreparationError::Io {
        path: path.clone(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(invalid(&path, "the selected path is not a real directory"));
    }
    let canonical_path = fs::canonicalize(&path).map_err(|source| PreparationError::Io {
        path: path.clone(),
        source,
    })?;
    if canonical_path.parent() != Some(canonical_root.as_path())
        || canonical_path.file_name().and_then(|name| name.to_str()) != Some(directory_name)
    {
        return Err(invalid(
            &path,
            "the selected directory resolves outside the bound cache root",
        ));
    }
    Ok(path)
}

fn validate_managed_storage_profile(
    config: &PreparationConfig,
    profile: &ManagedPreparationStorageProfile,
) -> Result<(), PreparationError> {
    let configured_steps = config
        .steps
        .iter()
        .map(|step| step.name.as_str())
        .collect::<BTreeSet<_>>();
    for name in profile.steps.keys() {
        if !configured_steps.contains(name.as_str()) {
            return Err(invalid_config(format!(
                "managed_storage.steps contains unknown preparation step {name:?}"
            )));
        }
    }

    let mut declared_output_roots = Vec::<(PathBuf, String, String)>::new();
    let mut total_growth_bytes = 0_u64;
    for step in &config.steps {
        let storage = profile.steps.get(&step.name).ok_or_else(|| {
            invalid_config(format!(
                "managed_storage.steps is missing preparation step {:?}",
                step.name
            ))
        })?;
        if step.outputs.iter().collect::<BTreeSet<_>>().len() != step.outputs.len() {
            return Err(invalid_config(format!(
                "managed_storage step {:?} cannot bound duplicate declared output paths",
                step.name
            )));
        }
        let declared_outputs = step.outputs.iter().collect::<BTreeSet<_>>();
        let bounded_outputs = storage.output_growth_bytes.keys().collect::<BTreeSet<_>>();
        if declared_outputs != bounded_outputs {
            return Err(invalid_config(format!(
                "managed_storage.steps.{:?}.output_growth_bytes must cover exactly the step's declared outputs",
                step.name
            )));
        }

        for (output, growth_bytes) in &storage.output_growth_bytes {
            if *growth_bytes == 0 {
                return Err(invalid_config(format!(
                    "managed growth for output {output:?} in step {:?} must be positive",
                    step.name
                )));
            }
            let relative_path = normalized_managed_output_path(output)?;
            if let Some((_, other_step, other_output)) = declared_output_roots
                .iter()
                .find(|(existing, _, _)| paths_overlap(existing, &relative_path))
            {
                return Err(invalid_config(format!(
                    "managed output roots {other_output:?} in step {other_step:?} and {output:?} in step {:?} overlap",
                    step.name
                )));
            }
            declared_output_roots.push((relative_path, step.name.clone(), output.clone()));
            total_growth_bytes =
                total_growth_bytes
                    .checked_add(*growth_bytes)
                    .ok_or_else(|| {
                        invalid_config(
                            "managed output growth total exceeds the supported u64 range",
                        )
                    })?;
        }

        match (step.cache, storage.shared_cache_growth_bytes) {
            (PreparationCachePolicy::RepositoryShared, Some(growth_bytes)) if growth_bytes > 0 => {
                total_growth_bytes =
                    total_growth_bytes
                        .checked_add(growth_bytes)
                        .ok_or_else(|| {
                            invalid_config(
                                "managed shared-cache growth total exceeds the supported u64 range",
                            )
                        })?;
            }
            (PreparationCachePolicy::RepositoryShared, Some(_)) => {
                return Err(invalid_config(format!(
                    "managed shared-cache growth for step {:?} must be positive",
                    step.name
                )));
            }
            (PreparationCachePolicy::RepositoryShared, None) => {
                return Err(invalid_config(format!(
                    "managed_storage.steps.{:?}.shared_cache_growth_bytes is required for cache = \"repository_shared\"",
                    step.name
                )));
            }
            (PreparationCachePolicy::WorktreeLocal, Some(_)) => {
                return Err(invalid_config(format!(
                    "managed_storage.steps.{:?}.shared_cache_growth_bytes requires cache = \"repository_shared\"",
                    step.name
                )));
            }
            (PreparationCachePolicy::WorktreeLocal, None) => {}
        }
    }
    if total_growth_bytes == 0 {
        return Err(invalid_config(
            "managed_storage must declare at least one positive output or shared-cache growth bound",
        ));
    }
    Ok(())
}

fn normalized_managed_output_path(path: &str) -> Result<PathBuf, PreparationError> {
    validate_relative_path(path)?;
    let mut normalized = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(segment) => normalized.push(segment),
            _ => {
                return Err(invalid_config(format!(
                    "managed output path {path:?} must contain only normal relative components"
                )));
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(invalid_config(format!(
            "managed output path {path:?} must name a path below the worktree root"
        )));
    }
    Ok(normalized)
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn managed_preparation_storage_plan(
    worktree_root: &Path,
    config: &PreparationConfig,
    shared_cache_path: Option<&Path>,
) -> Result<Option<ManagedPreparationStoragePlan>, PreparationError> {
    let Some(profile) = &config.managed_storage else {
        return Ok(None);
    };
    validate_config(config)?;

    if !worktree_root.is_absolute() {
        return Err(invalid_config(
            "the broker-captured preparation worktree root must be absolute",
        ));
    }
    refuse_managed_storage_symlink_components(worktree_root)?;
    let root_metadata =
        fs::symlink_metadata(worktree_root).map_err(|source| PreparationError::Io {
            path: worktree_root.to_path_buf(),
            source,
        })?;
    if !root_metadata.is_dir() {
        return Err(invalid_config(
            "the broker-captured preparation worktree root is not a directory",
        ));
    }

    let needs_shared_cache = config.steps.iter().any(|step| {
        profile
            .steps
            .get(&step.name)
            .is_some_and(|storage| storage.shared_cache_growth_bytes.is_some())
    });
    match (needs_shared_cache, shared_cache_path) {
        (true, None) => {
            return Err(invalid_config(
                "managed shared-cache growth has no digest-specific cache path from captured broker storage context",
            ));
        }
        (false, Some(_)) => {
            return Err(invalid_config(
                "a managed shared-cache path was supplied without a shared-cache growth declaration",
            ));
        }
        _ => {}
    }
    if let Some(path) = shared_cache_path {
        if !path.is_absolute() {
            return Err(invalid_config(
                "the broker-captured managed shared-cache path must be absolute",
            ));
        }
        refuse_managed_storage_symlink_components(path)?;
    }

    let mut steps = Vec::with_capacity(config.steps.len());
    for step in &config.steps {
        let storage = profile.steps.get(&step.name).ok_or_else(|| {
            invalid_config(format!(
                "managed_storage.steps is missing preparation step {:?}",
                step.name
            ))
        })?;
        let mut outputs = Vec::with_capacity(step.outputs.len());
        for output in &step.outputs {
            let relative_path = normalized_managed_output_path(output)?;
            let absolute_path = worktree_root.join(&relative_path);
            refuse_managed_storage_symlink_components(&absolute_path)?;
            if let Some(cache_path) = shared_cache_path
                && paths_overlap(&absolute_path, cache_path)
            {
                return Err(invalid_config(format!(
                    "managed output {output:?} overlaps the digest-specific shared-cache path"
                )));
            }
            let growth_bytes = *storage.output_growth_bytes.get(output).ok_or_else(|| {
                invalid_config(format!(
                    "managed output {output:?} in step {:?} has no growth declaration",
                    step.name
                ))
            })?;
            outputs.push(ManagedPreparationOutputPlan {
                relative_path,
                absolute_path,
                growth_bytes,
            });
        }
        let shared_cache = if let Some(growth_bytes) = storage.shared_cache_growth_bytes {
            let path = shared_cache_path.ok_or_else(|| {
                invalid_config(
                    "managed shared-cache growth has no digest-specific cache path from captured broker storage context",
                )
            })?;
            Some(ManagedPreparationCachePlan {
                path: path.to_path_buf(),
                growth_bytes,
            })
        } else {
            None
        };
        steps.push(ManagedPreparationStepStoragePlan {
            name: step.name.clone(),
            outputs,
            shared_cache,
        });
    }

    Ok(Some(ManagedPreparationStoragePlan {
        worktree_root: worktree_root.to_path_buf(),
        steps,
    }))
}

fn refuse_managed_storage_symlink_components(path: &Path) -> Result<(), PreparationError> {
    let components = path.components().collect::<Vec<_>>();
    let mut candidate = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(_) | Component::RootDir => candidate.push(component.as_os_str()),
            Component::Normal(part) => candidate.push(part),
            Component::CurDir => continue,
            Component::ParentDir => {
                return Err(invalid_config(format!(
                    "managed storage path {path:?} contains parent traversal"
                )));
            }
        }
        match fs::symlink_metadata(&candidate) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(PreparationError::ManagedStorageSymlink {
                    path: path.to_path_buf(),
                });
            }
            Ok(metadata) if index + 1 < components.len() && !metadata.is_dir() => {
                return Err(invalid_config(format!(
                    "managed storage path {path:?} has a non-directory component"
                )));
            }
            Ok(_) => {}
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(PreparationError::Io {
                    path: candidate,
                    source,
                });
            }
        }
    }
    Ok(())
}

fn require_managed_storage_execution_ready(
    plan: Option<&ManagedPreparationStoragePlan>,
) -> Result<(), PreparationError> {
    let Some(plan) = plan else {
        return Ok(());
    };
    let mut path_count = 0_usize;
    for step in &plan.steps {
        if step.name.is_empty() {
            return Err(invalid_config(
                "managed storage plan contains an unnamed step",
            ));
        }
        for output in &step.outputs {
            if output.relative_path.is_absolute()
                || !output.absolute_path.starts_with(&plan.worktree_root)
                || output.growth_bytes == 0
            {
                return Err(invalid_config(
                    "managed storage plan contains an invalid output reservation",
                ));
            }
            path_count = path_count.saturating_add(1);
        }
        if let Some(cache) = &step.shared_cache {
            if !cache.path.is_absolute() || cache.growth_bytes == 0 {
                return Err(invalid_config(
                    "managed storage plan contains an invalid shared-cache reservation",
                ));
            }
            path_count = path_count.saturating_add(1);
        }
    }
    Err(PreparationError::ManagedStorageNotReady {
        paths: path_count,
        steps: plan.steps.len(),
    })
}

fn validate_name_and_command(
    kind: &str,
    name: &str,
    command: &[String],
) -> Result<(), PreparationError> {
    if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        return Err(invalid_config(format!(
            "{kind} name must be 1..=128 printable bytes"
        )));
    }
    if command.is_empty() || command[0].is_empty() {
        return Err(invalid_config(format!(
            "{kind} {name:?} command must not be empty"
        )));
    }
    Ok(())
}

fn validate_relative_path(path: &str) -> Result<(), PreparationError> {
    let parsed = Path::new(path);
    if path.trim_end_matches(['/', '\\']).is_empty()
        || parsed.is_absolute()
        || parsed.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(invalid_config(format!(
            "path {path:?} must be repository-relative without parent traversal"
        )));
    }
    Ok(())
}

#[cfg(test)]
fn preparation_digest(
    root: &Path,
    config: &PreparationConfig,
    session_id: i64,
) -> Result<String, PreparationError> {
    Ok(hash_text(&preparation_source_digest(
        root, config, session_id,
    )?))
}

fn preparation_source_digest(
    root: &Path,
    config: &PreparationConfig,
    session_id: i64,
) -> Result<String, PreparationError> {
    preparation_source_digest_before(root, config, session_id, None)
}

fn preparation_source_digest_before(
    root: &Path,
    config: &PreparationConfig,
    session_id: i64,
    deadline: Option<Instant>,
) -> Result<String, PreparationError> {
    preparation_source_digest_with(root, config, session_id, deadline, RuntimeKeys::Cached)
}

/// The preparation key: schema, platform, configuration, declared input
/// contents, and each runtime's probe output (see [`RuntimeKeys`]).
fn preparation_source_digest_with(
    root: &Path,
    config: &PreparationConfig,
    session_id: i64,
    deadline: Option<Instant>,
    runtime_keys: RuntimeKeys<'_>,
) -> Result<String, PreparationError> {
    #[cfg(test)]
    SOURCE_DIGESTS_COMPUTED.with(|count| count.set(count.get() + 1));
    check_liveness_deadline(deadline)?;
    let mut hasher = Sha256::new();
    hasher.update(PREPARATION_SCHEMA_VERSION.to_le_bytes());
    hasher.update(std::env::consts::OS.as_bytes());
    hasher.update([0]);
    hasher.update(std::env::consts::ARCH.as_bytes());
    let config_bytes =
        serde_json::to_vec(config).map_err(|error| invalid_config(error.to_string()))?;
    check_liveness_deadline(deadline)?;
    hasher.update(config_bytes);
    let mut inputs = config
        .steps
        .iter()
        .flat_map(|step| step.inputs.iter())
        .collect::<Vec<_>>();
    inputs.sort();
    inputs.dedup();
    for relative in inputs {
        check_liveness_deadline(deadline)?;
        let path = root.join(relative);
        let (length, digest) = preparation_input_digest(&path, relative, deadline)?;
        hasher.update(relative.as_bytes());
        hasher.update(length.to_le_bytes());
        hasher.update(digest);
    }
    let mut probe_cache: Option<BTreeMap<String, package_store::CachedProbe>> = None;
    for runtime in &config.runtimes {
        check_liveness_deadline(deadline)?;
        let executable = resolve_runtime_executable_before(root, &runtime.command[0], deadline)?
            .ok_or_else(|| PreparationError::RuntimeProbe {
                name: runtime.name.clone(),
                session_id,
            })?;
        let canonical = executable
            .canonicalize()
            .map_err(|_| PreparationError::RuntimeProbe {
                name: runtime.name.clone(),
                session_id,
            })?;
        check_liveness_deadline(deadline)?;
        let metadata = fs::metadata(&canonical).map_err(|_| PreparationError::RuntimeProbe {
            name: runtime.name.clone(),
            session_id,
        })?;
        check_liveness_deadline(deadline)?;
        if !metadata.is_file() {
            return Err(PreparationError::RuntimeProbe {
                name: runtime.name.clone(),
                session_id,
            });
        }
        // The key holds the probe's output, not the executable's size and
        // modification time: a reinstall of the same version does not rekey,
        // and a runtime reached through another one (a Python probe run by
        // Node) rekeys when its output changes. A probe that is unverified
        // keys on the executable plus a per-run nonce (a fresh preparation)
        // or on the executable alone (a status read or sweep), which no
        // preparation record matches.
        hasher.update(runtime.name.as_bytes());
        hasher.update([0]);
        let identity = package_store::RuntimeIdentity {
            name: runtime.name.clone(),
            executable: Some(canonical.clone()),
            size: Some(metadata.len()),
            modified_ns: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|elapsed| u64::try_from(elapsed.as_nanos()).ok()),
            runtime_identity: None,
            probe_sha256: None,
            probe_summary: None,
            unverified_reason: None,
        };
        let verified_output = match &runtime_keys {
            RuntimeKeys::Probed { probes, .. } => probes
                .iter()
                .find(|probe| probe.name == runtime.name && probe.verified())
                .and_then(|probe| probe.probe_sha256.clone()),
            RuntimeKeys::Cached => {
                if probe_cache.is_none() {
                    probe_cache = Some(read_runtime_probe_cache(root, deadline));
                }
                probe_cache
                    .as_ref()
                    .and_then(|cache| {
                        cache.get(&package_store::probe_cache_key(
                            &runtime.name,
                            &runtime.command,
                            &identity,
                        ))
                    })
                    .map(|cached| cached.sha256.clone())
            }
        };
        match verified_output {
            Some(output) => {
                hasher.update(b"probe:");
                hasher.update(output.as_bytes());
            }
            None => {
                hasher.update(b"unverified:");
                hasher.update(canonical.to_string_lossy().as_bytes());
                hasher.update(identity.size.unwrap_or(0).to_le_bytes());
                hasher.update(identity.modified_ns.unwrap_or(0).to_le_bytes());
                if let RuntimeKeys::Probed { nonce, .. } = &runtime_keys {
                    hasher.update(nonce.as_bytes());
                }
            }
        }
        check_liveness_deadline(deadline)?;
    }
    check_liveness_deadline(deadline)?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Renew the shared-cache lease around a clone that can take many seconds
/// (its lifetime is 30 s and no heartbeat runs outside a step's command). A
/// failure changes nothing: the lease is then judged where it always was.
fn renew_cache_lease_best_effort(
    coordinator: &mut Option<HostResourceCoordinator>,
    grant: &mut Option<crate::HostResourceGrant>,
) {
    if let (Some(coordinator), Some(grant)) = (coordinator.as_mut(), grant.as_mut())
        && let Ok(lease) = coordinator.renew(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
            PREPARATION_LEASE_TTL_SECONDS,
        )
    {
        grant.lease = lease;
    }
}

fn check_liveness_deadline(deadline: Option<Instant>) -> Result<(), PreparationError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(PreparationError::LivenessDeadlineElapsed);
    }
    Ok(())
}

fn open_liveness_file(path: &Path) -> Result<std::fs::File, std::io::Error> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options.open(path)
}

fn same_regular_file_version(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    if !left.is_file()
        || !right.is_file()
        || left.len() != right.len()
        || left.modified().ok() != right.modified().ok()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if left.dev() != right.dev()
            || left.ino() != right.ino()
            || left.ctime() != right.ctime()
            || left.ctime_nsec() != right.ctime_nsec()
        {
            return false;
        }
    }
    true
}

fn preparation_input_digest(
    path: &Path,
    relative: &str,
    deadline: Option<Instant>,
) -> Result<(u64, [u8; 32]), PreparationError> {
    check_liveness_deadline(deadline)?;
    let before = fs::symlink_metadata(path).map_err(|_| PreparationError::InvalidInput {
        path: relative.to_owned(),
    })?;
    check_liveness_deadline(deadline)?;
    if before.file_type().is_symlink() || !before.is_file() {
        return Err(PreparationError::InvalidInput {
            path: relative.to_owned(),
        });
    }
    check_liveness_deadline(deadline)?;
    let mut file = open_liveness_file(path).map_err(|source| PreparationError::Io {
        path: relative.into(),
        source,
    })?;
    check_liveness_deadline(deadline)?;
    let opened = file.metadata().map_err(|source| PreparationError::Io {
        path: relative.into(),
        source,
    })?;
    check_liveness_deadline(deadline)?;
    if !same_regular_file_version(&before, &opened) {
        return Err(PreparationError::InvalidInput {
            path: relative.to_owned(),
        });
    }

    let expected_len = opened.len();
    let mut length = 0_u64;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; PREPARATION_CACHE_HASH_BUFFER_BYTES];
    loop {
        check_liveness_deadline(deadline)?;
        let read = match file.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(source) => {
                return Err(PreparationError::Io {
                    path: relative.into(),
                    source,
                });
            }
        };
        check_liveness_deadline(deadline)?;
        if read == 0 {
            break;
        }
        length = length
            .checked_add(read as u64)
            .ok_or_else(|| PreparationError::InvalidInput {
                path: relative.to_owned(),
            })?;
        if length > expected_len {
            return Err(PreparationError::InvalidInput {
                path: relative.to_owned(),
            });
        }
        digest.update(&buffer[..read]);
    }
    if length != expected_len {
        return Err(PreparationError::InvalidInput {
            path: relative.to_owned(),
        });
    }
    check_liveness_deadline(deadline)?;
    let after_open = file.metadata().map_err(|source| PreparationError::Io {
        path: relative.into(),
        source,
    })?;
    check_liveness_deadline(deadline)?;
    let after_path = fs::symlink_metadata(path).map_err(|_| PreparationError::InvalidInput {
        path: relative.to_owned(),
    })?;
    check_liveness_deadline(deadline)?;
    if after_path.file_type().is_symlink()
        || !same_regular_file_version(&opened, &after_open)
        || !same_regular_file_version(&opened, &after_path)
    {
        return Err(PreparationError::InvalidInput {
            path: relative.to_owned(),
        });
    }
    check_liveness_deadline(deadline)?;
    Ok((length, digest.finalize().into()))
}

fn load_config_for_cache_liveness(
    root: &Path,
    deadline: Instant,
) -> Result<Option<PreparationConfig>, PreparationError> {
    check_liveness_deadline(Some(deadline))?;
    let root_metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            check_liveness_deadline(Some(deadline))?;
            return Ok(None);
        }
        Err(source) => {
            return Err(PreparationError::Io {
                path: root.to_path_buf(),
                source,
            });
        }
    };
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(PreparationError::LivenessIncomplete {
            reason: "checkout root is not a real directory".into(),
        });
    }
    check_liveness_deadline(Some(deadline))?;
    let config_dir = root.join(".aethyme");
    let config_dir_metadata = match fs::symlink_metadata(&config_dir) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            check_liveness_deadline(Some(deadline))?;
            return Ok(None);
        }
        Err(source) => {
            return Err(PreparationError::Io {
                path: config_dir,
                source,
            });
        }
    };
    if config_dir_metadata.file_type().is_symlink() || !config_dir_metadata.is_dir() {
        return Err(PreparationError::LivenessIncomplete {
            reason: ".aethyme is not a real directory".into(),
        });
    }
    check_liveness_deadline(Some(deadline))?;
    let path = match aethyme_config::resolve_config_path(
        &root.join(aethyme_config::CONFIG_DIR),
        "prepare",
    ) {
        Ok(Some(path)) => path,
        Ok(None) => root.join(PREPARATION_CONFIG_RELPATH),
        Err(error) => return Err(config_source_error(error)),
    };
    let Some(bytes) = read_bounded_regular_file_for_liveness(
        &path,
        PREPARATION_CACHE_CONFIG_MAX_BYTES,
        deadline,
    )?
    else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes).map_err(|error| invalid_config(error.to_string()))?;
    let format = aethyme_config::ConfigFormat::from_path(&path)
        .unwrap_or(aethyme_config::ConfigFormat::Toml);
    let text = aethyme_config::ConfigText { path, format, text };
    let config = parse_config(&text.toml_text().map_err(config_source_error)?)?;
    check_liveness_deadline(Some(deadline))?;
    Ok(Some(config))
}

pub(crate) fn read_bounded_regular_file_for_liveness(
    path: &Path,
    maximum_bytes: u64,
    deadline: Instant,
) -> Result<Option<Vec<u8>>, PreparationError> {
    check_liveness_deadline(Some(deadline))?;
    let before = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            check_liveness_deadline(Some(deadline))?;
            return Ok(None);
        }
        Err(source) => {
            return Err(PreparationError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    check_liveness_deadline(Some(deadline))?;
    if before.file_type().is_symlink() || !before.is_file() {
        return Err(PreparationError::LivenessIncomplete {
            reason: format!("{} is not a regular file", path.display()),
        });
    }
    if before.len() > maximum_bytes {
        return Err(PreparationError::LivenessIncomplete {
            reason: format!("{} exceeds its bounded read size", path.display()),
        });
    }
    let mut file = open_liveness_file(path).map_err(|source| PreparationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    check_liveness_deadline(Some(deadline))?;
    let opened = file.metadata().map_err(|source| PreparationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    check_liveness_deadline(Some(deadline))?;
    if !same_regular_file_version(&before, &opened) {
        return Err(PreparationError::LivenessIncomplete {
            reason: format!("{} changed during bounded read", path.display()),
        });
    }
    let mut bytes = Vec::with_capacity(usize::try_from(opened.len()).unwrap_or(0));
    let mut buffer = [0_u8; PREPARATION_CACHE_HASH_BUFFER_BYTES];
    loop {
        check_liveness_deadline(Some(deadline))?;
        let read = match file.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(source) => {
                return Err(PreparationError::Io {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        check_liveness_deadline(Some(deadline))?;
        if read == 0 {
            break;
        }
        if bytes.len().saturating_add(read) as u64 > maximum_bytes {
            return Err(PreparationError::LivenessIncomplete {
                reason: format!("{} grew beyond its bounded read size", path.display()),
            });
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    check_liveness_deadline(Some(deadline))?;
    let after_open = file.metadata().map_err(|source| PreparationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    check_liveness_deadline(Some(deadline))?;
    let after_path = fs::symlink_metadata(path).map_err(|source| PreparationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    check_liveness_deadline(Some(deadline))?;
    if after_path.file_type().is_symlink()
        || !same_regular_file_version(&opened, &after_open)
        || !same_regular_file_version(&opened, &after_path)
        || bytes.len() as u64 != opened.len()
    {
        return Err(PreparationError::LivenessIncomplete {
            reason: format!("{} changed during bounded read", path.display()),
        });
    }
    Ok(Some(bytes))
}

fn resolve_runtime_executable_before(
    root: &Path,
    program: &str,
    deadline: Option<Instant>,
) -> Result<Option<PathBuf>, PreparationError> {
    let path = Path::new(program);
    if path.components().count() > 1 {
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        check_liveness_deadline(deadline)?;
        let is_file = candidate.is_file();
        check_liveness_deadline(deadline)?;
        return Ok(is_file.then_some(candidate));
    }
    let Some(search_path) = std::env::var_os("PATH") else {
        return Ok(None);
    };
    for directory in std::env::split_paths(&search_path) {
        check_liveness_deadline(deadline)?;
        let candidate = directory.join(program);
        let is_file = candidate.is_file();
        check_liveness_deadline(deadline)?;
        if is_file {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn missing_outputs(
    root: &Path,
    config: &PreparationConfig,
) -> Result<Vec<String>, PreparationError> {
    let mut missing = Vec::new();
    for step in &config.steps {
        missing.extend(missing_step_outputs(root, step)?);
    }
    missing.sort();
    missing.dedup();
    Ok(missing)
}

fn missing_step_outputs(
    root: &Path,
    step: &PreparationStep,
) -> Result<Vec<String>, PreparationError> {
    let mut missing = Vec::new();
    for relative in &step.outputs {
        let path = root.join(relative.trim_end_matches(['/', '\\']));
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(PreparationError::SymlinkOutput {
                    path: relative.clone(),
                });
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(relative.clone())
            }
            Err(source) => return Err(PreparationError::Io { path, source }),
        }
    }
    Ok(missing)
}

/// Where the idle strip records that it removed regenerable directories
/// from a session's checkout (the relative paths, one per line).
fn stripped_marker_path(main_root: &Path, session_id: i64) -> PathBuf {
    main_root
        .join(".aethyme/run/preparation")
        .join(format!("session-{session_id}.stripped"))
}

/// The first line of the notice the idle strip leaves in a checkout.
pub(crate) const IDLE_STRIP_NOTICE_HEADER: &str = "<!-- aethyme: idle-strip notice -->";

/// The one command that prepares `session_id` again.
pub(crate) fn prepare_command(session_id: i64) -> String {
    format!("aethyme broker submit prepare --session {session_id}")
}

/// Whether `path` is the idle strip's notice (its first line).
pub(crate) fn is_idle_strip_notice(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|text| text.starts_with(IDLE_STRIP_NOTICE_HEADER))
}

/// Remove the idle strip's notice from `worktree` (never another notice).
fn clear_idle_strip_notice(worktree: &Path) {
    let notice = worktree.join(crate::merge::ACTION_REQUIRED_RELPATH);
    if is_idle_strip_notice(&notice) {
        crate::warn_unrecorded(
            "clear a satisfied idle strip notice",
            fs::remove_file(&notice),
        );
    }
}

/// Record that the idle strip removed `relatives` from `session_id`'s
/// checkout: its preparation reads stale until it is prepared again.
pub(crate) fn mark_stripped(
    main_root: &Path,
    session_id: i64,
    relatives: &[String],
) -> std::io::Result<()> {
    let path = stripped_marker_path(main_root, session_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, relatives.join("\n"))
}

/// When the session's last completed, current preparation ran (epoch ms:
/// start, completion). `None` when there is no such record. A file a step
/// writes only while it creates something (a Python environment's
/// `pyvenv.cfg`) dated inside this window was created by that preparation.
pub(crate) fn completed_preparation_window(
    main_root: &Path,
    session_id: i64,
) -> Option<(i64, i64)> {
    let record = read_record(&record_path(main_root, session_id)).ok()??;
    // A start of zero or less (an unreadable clock) proves nothing.
    (record.state == PreparationState::Current && record.started_at > 0)
        .then(|| record.completed_at.map(|done| (record.started_at, done)))
        .flatten()
}

/// Whether the idle strip removed directories after the session's last
/// preparation record was written (a later preparation rewrites the record
/// and so reads current again).
pub(crate) fn stripped_since_prepared(main_root: &Path, session_id: i64) -> bool {
    let modified = |path: PathBuf| fs::metadata(path).and_then(|metadata| metadata.modified());
    match (
        modified(stripped_marker_path(main_root, session_id)),
        modified(record_path(main_root, session_id)),
    ) {
        (Ok(stripped), Ok(prepared)) => stripped >= prepared,
        (Ok(_), Err(_)) => true,
        _ => false,
    }
}

fn record_path(main_root: &Path, session_id: i64) -> PathBuf {
    main_root
        .join(".aethyme/run/preparation")
        .join(format!("session-{session_id}.json"))
}

fn read_record(path: &Path) -> Result<Option<PreparationRecord>, PreparationError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(PreparationError::Io {
                path: path.into(),
                source,
            });
        }
    };
    let record: PreparationRecord =
        serde_json::from_slice(&bytes).map_err(|error| PreparationError::InvalidState {
            path: path.to_string_lossy().into_owned(),
            reason: error.to_string(),
        })?;
    if record.schema_version != PREPARATION_SCHEMA_VERSION {
        return Err(PreparationError::InvalidState {
            path: path.to_string_lossy().into_owned(),
            reason: format!(
                "unsupported schema {}; expected {PREPARATION_SCHEMA_VERSION}",
                record.schema_version
            ),
        });
    }
    Ok(Some(record))
}

fn write_record(path: &Path, record: &PreparationRecord) -> Result<(), PreparationError> {
    let parent = path.parent().expect("preparation state has parent");
    fs::create_dir_all(parent).map_err(|source| PreparationError::Io {
        path: parent.into(),
        source,
    })?;
    let temp = parent.join(format!(
        ".session-{}.{}.tmp",
        record.session_id,
        std::process::id()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|source| PreparationError::Io {
            path: temp.clone(),
            source,
        })?;
    let mut bytes =
        serde_json::to_vec_pretty(record).map_err(|error| PreparationError::InvalidState {
            path: path.to_string_lossy().into_owned(),
            reason: error.to_string(),
        })?;
    bytes.push(b'\n');
    file.write_all(&bytes)
        .map_err(|source| PreparationError::Io {
            path: temp.clone(),
            source,
        })?;
    file.sync_all().map_err(|source| PreparationError::Io {
        path: temp.clone(),
        source,
    })?;
    fs::rename(&temp, path).map_err(|source| PreparationError::Io {
        path: path.into(),
        source,
    })?;
    Ok(())
}

fn preparation_resource_request(
    broker: &Broker,
    session_id: i64,
    root: &Path,
    digest: &str,
    mode: SharedCacheMode,
    max_concurrent: u32,
) -> Result<HostResourceRequest, PreparationError> {
    let repository = repository_identity(broker);
    let worktree_fingerprint = hash_text(&root.to_string_lossy());
    let run_id = format!("prepare-s{session_id}-{}", &digest[..12]);
    // One preparation can ask more than once (alone, then sharing); each
    // attempt is its own request.
    static NEXT_ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let attempt = NEXT_ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: format!("{run_id}-{}-{}-{attempt}", std::process::id(), now_ms()),
        repository: repository.clone(),
        worktree_fingerprint,
        run_id,
        ttl_seconds: PREPARATION_LEASE_TTL_SECONDS,
        holder_pid: Some(std::process::id()),
        resources: match mode {
            SharedCacheMode::Exclusive => preparation_cache_exclusive_resources(&repository),
            SharedCacheMode::Shared => vec![preparation_cache_users(
                &repository,
                SHARED_CACHE_USER_UNITS / max_concurrent.clamp(1, SHARED_CACHE_MAX_CONCURRENT),
            )],
        },
    })
}

pub(crate) fn preparation_cache_lease_name(repository: &str) -> String {
    format!("aethyme-prepare-cache:{repository}")
}

fn preparation_cache_users(repository: &str, units: u32) -> HostResourceRequirement {
    HostResourceRequirement {
        key: "preparation_cache_users".into(),
        resource: HostResourceKind::Capacity {
            pool: format!("aethyme-prepare-cache-users:{repository}"),
            units,
            limit: SHARED_CACHE_USER_UNITS,
            pressure: None,
        },
    }
}

/// What a holder that needs a repository's shared cache alone must be
/// granted: the cache key, which excludes every other such holder, and the
/// whole user pool, which excludes every preparation sharing the cache.
pub(crate) fn preparation_cache_exclusive_resources(
    repository: &str,
) -> Vec<HostResourceRequirement> {
    vec![
        HostResourceRequirement {
            key: "preparation_cache".into(),
            resource: HostResourceKind::ExclusiveKey {
                name: preparation_cache_lease_name(repository),
            },
        },
        preparation_cache_users(repository, SHARED_CACHE_USER_UNITS),
    ]
}

/// The shared-cache key this checkout would ask for right now, if it declares
/// a shared step at all.
///
/// This is what makes evicting the shared cache a decision rather than a
/// guess. The key is a content hash of the declared inputs, the config and the
/// platform, so an entry is live exactly when some current checkout would
/// recompute its name -- a question with an answer, unlike "has this been
/// touched recently".
///
/// `session_id` reaches the digest only through error messages, so any value
/// produces the same key; zero is passed because no session is asking.
#[cfg(test)]
pub(crate) fn current_cache_key(root: &Path) -> Result<Option<String>, PreparationError> {
    current_cache_key_before(root, None)
}

pub(crate) fn current_cache_key_before(
    root: &Path,
    deadline: Option<Instant>,
) -> Result<Option<String>, PreparationError> {
    let config = match deadline {
        Some(deadline) => load_config_for_cache_liveness(root, deadline)?,
        None => load_config(root)?,
    };
    let Some(config) = config else {
        return Ok(None);
    };
    check_liveness_deadline(deadline)?;
    if !config
        .steps
        .iter()
        .any(|step| step.cache == PreparationCachePolicy::RepositoryShared)
    {
        check_liveness_deadline(deadline)?;
        return Ok(None);
    }
    let source_digest = preparation_source_digest_before(root, &config, 0, deadline)?;
    check_liveness_deadline(deadline)?;
    let digest = hash_text(&source_digest);
    Ok(Some(digest[..12.min(digest.len())].to_string()))
}

/// Rotate the shared store when it exceeds its declared budget or the bounded
/// size inventory reaches its time or entry limit.
///
/// Rotation is whole-store rather than per-entry because the budget exists to
/// bound a *rate* of growth, and evicting the oldest entries is a policy the
/// package managers inside the store already own. It is reported rather than
/// silent, because a customer watching a cache reset mid-day deserves to know
/// which command did it. An incomplete inventory is reported with no exact
/// pre-rotation byte count and an explicit reason.
///
/// Recovers any prior rotation before applying the optional budget. A missing
/// budget still avoids a size measurement, but cannot leave a published
/// rotation half-finished while allowing a new preparation command to start.
fn shared_cache_budget(
    budget: Option<&SharedCacheBudget>,
    digest: &str,
    broker: &Broker,
    cache_root_binding: &crate::broker::PreparationCacheRootBinding,
    background: Option<&cache_measurement::SharedCacheMeasurement>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    scan_limits: SharedCacheScanLimits,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    let cache_root = cache_root_binding.path.clone();
    let resource_db_path = broker
        .storage_context()
        .host_resource_db_path
        .as_deref()
        .ok_or_else(|| PreparationError::StorageUnavailable {
            path: cache_root.clone(),
            reason: "the broker's captured host resource database path is unavailable".into(),
        })?;
    let repository = repository_identity(broker);
    shared_cache_budget_with_background(
        SharedCacheBudgetRequest {
            budget,
            cache_root: &cache_root,
            resource_db_path,
            repository: &repository,
            digest,
            expected_root_identity: cache_root_binding.identity.as_deref(),
            root_binding: Some(cache_root_binding),
        },
        background,
        progress,
        scan_limits,
    )
}

fn ensure_preparation_cache_root_on_worktree_volume(
    worktree: &Path,
    binding: &crate::broker::PreparationCacheRootBinding,
) -> Result<(), PreparationError> {
    binding
        .validate()
        .map_err(|error| PreparationError::StorageUnavailable {
            path: binding.path.clone(),
            reason: format!("captured preparation-cache root changed: {error}"),
        })?;
    let worktree_identity =
        rotation_debt::DirectoryIdentity::capture(worktree).map_err(|error| {
            PreparationError::StorageUnavailable {
                path: worktree.to_path_buf(),
                reason: format!("cannot verify worktree filesystem: {error}"),
            }
        })?;
    let cache_identity =
        rotation_debt::DirectoryIdentity::capture(&binding.path).map_err(|error| {
            PreparationError::StorageUnavailable {
                path: binding.path.clone(),
                reason: format!("cannot verify preparation-cache filesystem: {error}"),
            }
        })?;
    if !worktree_identity.same_filesystem(&cache_identity) {
        return Err(PreparationError::StorageUnavailable {
            path: binding.path.clone(),
            reason:
                "selected preparation-cache root is on a different filesystem from the worktree"
                    .into(),
        });
    }
    Ok(())
}

/// Rotation against an explicit cache root and repository identity.
///
/// Split from [`shared_cache_budget`] so the decision is testable without a
/// broker, a host state directory, or a real package-manager store on disk.
/// The caller holds the exclusive lease while this function recovers existing
/// debt and applies any newly declared budget.
#[cfg(test)]
fn shared_cache_budget_at(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    repository: &str,
    digest: &str,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    let resource_db_path = cache_root
        .parent()
        .unwrap_or(cache_root)
        .join(".aethyme-test-host-resources.sqlite3");
    shared_cache_budget_at_with_resource_db(
        budget,
        cache_root,
        &resource_db_path,
        repository,
        digest,
    )
}

#[cfg(test)]
fn shared_cache_budget_at_with_resource_db(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    resource_db_path: &Path,
    repository: &str,
    digest: &str,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_at_with_resource_db_and_identity(
        budget,
        cache_root,
        resource_db_path,
        repository,
        digest,
        None,
    )
}

#[cfg(test)]
fn shared_cache_budget_at_with_resource_db_and_identity(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    resource_db_path: &Path,
    repository: &str,
    digest: &str,
    expected_root_identity: Option<&[u8]>,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_at_with_resource_db_and_identity_and_binding(
        budget,
        cache_root,
        resource_db_path,
        repository,
        digest,
        expected_root_identity,
        None,
    )
}

#[cfg(test)]
fn shared_cache_budget_at_with_resource_db_and_identity_and_binding(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    resource_db_path: &Path,
    repository: &str,
    digest: &str,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_at_with_guard(
        budget,
        cache_root,
        resource_db_path,
        repository,
        digest,
        expected_root_identity,
        root_binding,
        &mut |_| Ok(()),
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn shared_cache_budget_at_with_guard(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    resource_db_path: &Path,
    repository: &str,
    digest: &str,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_at_with_scan_limits(
        SharedCacheBudgetRequest {
            budget,
            cache_root,
            resource_db_path,
            repository,
            digest,
            expected_root_identity,
            root_binding,
        },
        progress,
        SharedCacheScanLimits::default(),
    )
}

struct SharedCacheBudgetRequest<'a> {
    budget: Option<&'a SharedCacheBudget>,
    cache_root: &'a Path,
    resource_db_path: &'a Path,
    repository: &'a str,
    digest: &'a str,
    expected_root_identity: Option<&'a [u8]>,
    root_binding: Option<&'a crate::broker::PreparationCacheRootBinding>,
}

#[cfg(test)]
fn shared_cache_budget_at_with_scan_limits(
    request: SharedCacheBudgetRequest<'_>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    scan_limits: SharedCacheScanLimits,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_with_background(request, None, progress, scan_limits)
}

/// Recover any unfinished rotation, then apply the budget: from
/// `background` when that measurement still describes the store (see
/// `cache_measurement::inventory_for_current_store`), otherwise from a
/// bounded foreground inventory.
fn shared_cache_budget_with_background(
    request: SharedCacheBudgetRequest<'_>,
    background: Option<&cache_measurement::SharedCacheMeasurement>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    scan_limits: SharedCacheScanLimits,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    let SharedCacheBudgetRequest {
        budget,
        cache_root,
        resource_db_path,
        repository,
        digest,
        expected_root_identity,
        root_binding,
    } = request;
    progress(true)?;
    ensure_preparation_cache_root_binding(root_binding)?;
    ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let _span = crate::phase_telemetry::span("shared_cache_rotation_recovery");
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::RotationRecovery,
            None,
            false,
        );
        recover_rotation_debt(
            resource_db_path,
            cache_root,
            repository,
            expected_root_identity,
            root_binding,
            &mut *progress,
        )?;
    }
    progress(true)?;

    let Some(budget) = budget.filter(|budget| budget.max_bytes > 0) else {
        return Ok(None);
    };
    let store = cache_root.join(repository);
    // Checked here, with the lease held and after recovery, so a store that
    // was rotated or replaced since the background walk is not judged by it.
    let from_background = background.and_then(|measurement| {
        cache_measurement::inventory_for_current_store(measurement, &store, budget.max_bytes)
            .map(|inventory| (measurement, inventory))
    });
    let inventory = if let Some((measurement, inventory)) = from_background {
        // No walk under the lease: the summary carries what the background
        // measurement counted.
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::BudgetInventory,
            None,
            false,
        );
        cache_activity::observe(measurement.entries, Some(measurement.bytes));
        inventory
    } else {
        let _span = crate::phase_telemetry::span("shared_cache_inventory");
        if scan_limits.max_elapsed == SHARED_CACHE_RETRY_ELAPSED {
            crate::phase_telemetry::add("shared_cache_inventory_short_retry", Duration::ZERO);
        }
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::BudgetInventory,
            None,
            true,
        );
        // Stop as soon as the running total passes the budget: the store is
        // over budget whatever the rest of it holds.
        directory_inventory_with_budget(&store, scan_limits, Some(budget.max_bytes), progress)?
    };
    record_shared_cache_inventory(inventory, budget.max_bytes, from_background.is_some());
    progress(true)?;
    // An inventory that stopped at its time or entry limit with the bytes it
    // saw still within budget is inconclusive, and the store is kept: a store
    // is no longer rotated just for being too large to measure in one check.
    // Runaway growth is left to the storage-pressure guard, and repeated
    // inconclusive checks surface in `broker status` advice.
    let (bytes_before, observed_bytes_lower_bound, inventory_complete, rotation_reason) =
        match inventory {
            SharedCacheInventory::Absent => return Ok(None),
            SharedCacheInventory::Complete { bytes } if bytes <= budget.max_bytes => {
                return Ok(None);
            }
            SharedCacheInventory::Complete { bytes } => (
                Some(bytes),
                bytes,
                true,
                SharedCacheRotationReason::BudgetExceeded,
            ),
            SharedCacheInventory::OverBudget {
                observed_bytes_lower_bound,
            } => (
                None,
                observed_bytes_lower_bound,
                false,
                SharedCacheRotationReason::BudgetExceeded,
            ),
            SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound,
                ..
            } if observed_bytes_lower_bound > budget.max_bytes => (
                None,
                observed_bytes_lower_bound,
                false,
                SharedCacheRotationReason::BudgetExceeded,
            ),
            SharedCacheInventory::BoundedIncomplete { .. } => return Ok(None),
        };
    ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
    ensure_preparation_cache_root_binding(root_binding)?;

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return Err(PreparationError::StorageUnavailable {
        path: store,
        reason: "durable shared-cache rotation recovery is unavailable on this platform".into(),
    });

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let cache_root_identity =
            rotation_debt::DirectoryIdentity::capture(cache_root).map_err(|source| {
                PreparationError::StorageUnavailable {
                    path: cache_root.to_path_buf(),
                    reason: format!("cannot identify the preparation-cache root: {source}"),
                }
            })?;
        let store_identity =
            rotation_debt::DirectoryIdentity::capture(&store).map_err(|source| {
                PreparationError::StorageUnavailable {
                    path: store.clone(),
                    reason: format!("cannot identify the shared preparation cache: {source}"),
                }
            })?;
        let debt = rotation_debt::RotationDebt::new(
            repository,
            &rotation_debt::new_transaction_id(),
            cache_root_identity.clone(),
            store_identity,
        )
        .map_err(|source| PreparationError::StorageUnavailable {
            path: store.clone(),
            reason: format!("cannot record shared-cache rotation intent: {source}"),
        })?;
        let root_identity_bytes = cache_root_identity.encode().map_err(|source| {
            PreparationError::StorageUnavailable {
                path: cache_root.to_path_buf(),
                reason: format!("cannot encode shared-cache root identity: {source}"),
            }
        })?;
        ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
        if expected_root_identity.is_some_and(|expected| expected != root_identity_bytes) {
            return Err(PreparationError::StorageUnavailable {
                path: cache_root.to_path_buf(),
                reason: "preparation-cache root differs from the broker's captured identity".into(),
            });
        }
        let payload = rotation_debt::encode(&debt).map_err(|source| {
            PreparationError::StorageUnavailable {
                path: store.clone(),
                reason: format!("cannot encode shared-cache rotation intent: {source}"),
            }
        })?;
        ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
        ensure_preparation_cache_root_binding(root_binding)?;
        progress(true)?;
        rotation_journal::publish(
            resource_db_path,
            cache_root,
            &root_identity_bytes,
            repository,
            &payload,
        )
        .map_err(|source| PreparationError::StorageUnavailable {
            path: store.clone(),
            reason: format!("cannot durably journal shared-cache rotation intent: {source}"),
        })?;
        rotation_debt::record_debt_volume(
            resource_db_path,
            cache_root,
            repository,
            &payload,
            &cache_root_identity,
        );
        ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
        ensure_preparation_cache_root_binding(root_binding)?;
        progress(true)?;
        rotation_debt::publish_with_root_guard(cache_root, debt, &mut || {
            validate_preparation_cache_binding_for_recovery(root_binding)
        })
        .map_err(|source| PreparationError::StorageUnavailable {
            path: store.clone(),
            reason: format!("cannot publish shared-cache rotation intent: {source}"),
        })?;
        progress(true)?;
        let measured = cache_activity::last_operation(
            cache_activity::PreparationCacheOperation::BudgetInventory,
        );
        let _span = crate::phase_telemetry::span("shared_cache_rotation_drain");
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::RotationDrain,
            None,
            true,
        );
        // The inventory already counted what the drain will unlink, at least
        // up to where it stopped: no second scan under the lease.
        if let Some(measured) = measured {
            cache_activity::set_total(measured.items_done, !inventory_complete);
        }
        let recovery = recover_rotation_debt(
            resource_db_path,
            cache_root,
            repository,
            expected_root_identity,
            root_binding,
            &mut *progress,
        )?;
        progress(true)?;
        if !recovery.found_debt || !recovery.complete {
            return Err(PreparationError::StorageUnavailable {
                path: store.clone(),
                reason: "shared-cache rotation did not complete; retry after recovery".into(),
            });
        }
    }
    Ok(Some(SharedCacheRotation {
        // The key is a digest, never a path: a report must not disclose where
        // the store lives on this machine.
        key: digest[..12.min(digest.len())].to_string(),
        budget_bytes: budget.max_bytes,
        bytes_before,
        observed_bytes_lower_bound,
        bytes_after: 0,
        removed: true,
        inventory_complete,
        rotation_reason,
    }))
}

/// The budget inventory's outcome, as reported in the operation summary.
fn shared_cache_inventory_outcome(inventory: SharedCacheInventory, budget: u64) -> &'static str {
    match inventory {
        SharedCacheInventory::Absent => "absent",
        SharedCacheInventory::Complete { bytes } if bytes <= budget => "within_budget",
        SharedCacheInventory::Complete { .. } | SharedCacheInventory::OverBudget { .. } => {
            "over_budget"
        }
        SharedCacheInventory::BoundedIncomplete {
            observed_bytes_lower_bound,
            ..
        } if observed_bytes_lower_bound > budget => "over_budget",
        SharedCacheInventory::BoundedIncomplete {
            limit: SharedCacheInventoryLimit::Time,
            ..
        } => "inconclusive_time_limit",
        SharedCacheInventory::BoundedIncomplete {
            limit: SharedCacheInventoryLimit::Entries,
            ..
        } => "inconclusive_entry_limit",
    }
}

/// Count the budget inventory's outcome in the command metric and the
/// operation summary, so a kept unmeasurable store is told apart from a
/// measured one.
fn record_shared_cache_inventory(inventory: SharedCacheInventory, budget: u64, background: bool) {
    let outcome = match (
        shared_cache_inventory_outcome(inventory, budget),
        background,
    ) {
        // A decision taken from a background measurement says so.
        ("absent" | "within_budget", true) => "within_budget_background",
        ("over_budget", true) => "over_budget_background",
        (outcome, _) => outcome,
    };
    cache_activity::set_outcome(outcome);
    crate::phase_telemetry::add(
        match outcome {
            "absent" => "shared_cache_inventory_absent",
            "within_budget" => "shared_cache_inventory_within_budget",
            "over_budget" => "shared_cache_inventory_over_budget",
            "within_budget_background" => "shared_cache_inventory_within_budget_background",
            "over_budget_background" => "shared_cache_inventory_over_budget_background",
            "inconclusive_time_limit" => "shared_cache_inventory_inconclusive_time_limit",
            _ => "shared_cache_inventory_inconclusive_entry_limit",
        },
        Duration::ZERO,
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn recover_rotation_debt_for_cache_sweep_with_binding(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    resource_db_path: &Path,
    repository: &str,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    deadline: Instant,
) -> Result<rotation_debt::RecoveryProgress, rotation_debt::RecoveryError> {
    if !preparation_cache_root_identity_matches(cache_root, expected_root_identity) {
        return Err(rotation_debt::RecoveryError {
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "preparation-cache root differs from the broker's captured identity",
            ),
            progress: rotation_debt::RecoveryProgress::default(),
        });
    }
    validate_preparation_cache_binding_for_recovery(root_binding).map_err(|source| {
        rotation_debt::RecoveryError {
            source,
            progress: rotation_debt::RecoveryProgress::default(),
        }
    })?;
    // Recovery unlinks single control files (intent, proof, scratch,
    // completed witness) between its tree removals, outside the pacer's
    // per-unlink gate, in a crash-safe sequence that must not fail half-way
    // for a busy slot. So the unattended worker pins the host deleter slot
    // for the whole step, waiting as briefly as one deletion does; when
    // another repository's worker keeps it, the step is left for the next
    // pass as an unfinished, counted outcome, never a recovery error.
    // Foreground callers have no pacer and are not serialised, as before.
    let Some(_host_slot) = crate::gc::unattended_pacing::pin_host_deleter_slot_briefly() else {
        crate::phase_telemetry::add(
            "preparation_rotation_recovery_host_deleter_busy",
            Duration::ZERO,
        );
        return Ok(rotation_debt::RecoveryProgress::default());
    };
    rotation_debt::recover_with_journal_and_root_guard(
        cache_root,
        resource_db_path,
        repository,
        deadline,
        || validate_preparation_cache_binding_for_recovery(root_binding),
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn recover_rotation_debt_for_cache_sweep_with_binding(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    _resource_db_path: &Path,
    repository: &str,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    deadline: Instant,
) -> Result<rotation_debt::RecoveryProgress, rotation_debt::RecoveryError> {
    if !preparation_cache_root_identity_matches(cache_root, expected_root_identity) {
        return Err(rotation_debt::RecoveryError {
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "preparation-cache root differs from the broker's captured identity",
            ),
            progress: rotation_debt::RecoveryProgress::default(),
        });
    }
    validate_preparation_cache_binding_for_recovery(root_binding).map_err(|source| {
        rotation_debt::RecoveryError {
            source,
            progress: rotation_debt::RecoveryProgress::default(),
        }
    })?;
    rotation_debt::recover_with_root_guard(cache_root, repository, deadline, || {
        validate_preparation_cache_binding_for_recovery(root_binding)
    })
}

pub(crate) fn probe_rotation_recovery(
    _cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    _resource_db_path: &Path,
    max_entries: usize,
    _deadline: Instant,
) -> rotation_debt::DebtProbe {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        if Instant::now() >= _deadline {
            return rotation_debt::DebtProbe::Unknown;
        }
        let root_identity = match rotation_debt::DirectoryIdentity::capture(_cache_root) {
            Ok(identity) => match identity.encode() {
                Ok(bytes) => Some(bytes),
                Err(_) => return rotation_debt::DebtProbe::Unknown,
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match rotation_debt::cache_root_absent_under_observed_parent(_cache_root, _deadline)
                {
                    Ok(true) => None,
                    _ => return rotation_debt::DebtProbe::Unknown,
                }
            }
            Err(_) => return rotation_debt::DebtProbe::Unknown,
        };
        if !preparation_cache_root_identity_matches(_cache_root, expected_root_identity) {
            return rotation_debt::DebtProbe::Unknown;
        }
        let cache_probe = rotation_debt::probe(_cache_root, max_entries, _deadline);
        let journal_probe =
            match rotation_journal::probe(_resource_db_path, _cache_root, root_identity.as_deref())
            {
                Ok(Some(rotation_journal::JournalProbe::Pending)) => {
                    rotation_debt::DebtProbe::Pending
                }
                Ok(Some(rotation_journal::JournalProbe::Unknown)) | Err(_) => {
                    rotation_debt::DebtProbe::Unknown
                }
                Ok(Some(rotation_journal::JournalProbe::NoDebt)) | Ok(None) => {
                    rotation_debt::DebtProbe::NoDebt
                }
            };
        match (cache_probe, journal_probe) {
            (rotation_debt::DebtProbe::Unknown, _) | (_, rotation_debt::DebtProbe::Unknown) => {
                rotation_debt::DebtProbe::Unknown
            }
            (rotation_debt::DebtProbe::Pending, _) | (_, rotation_debt::DebtProbe::Pending) => {
                rotation_debt::DebtProbe::Pending
            }
            _ => rotation_debt::DebtProbe::NoDebt,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        rotation_debt::DebtProbe::Unknown
    }
}

pub(crate) fn preparation_cache_root_identity_matches(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
) -> bool {
    let Some(expected) = expected_root_identity else {
        return true;
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        rotation_debt::DirectoryIdentity::capture(cache_root)
            .and_then(|identity| identity.encode())
            .is_ok_and(|actual| actual == expected)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = cache_root;
        false
    }
}

fn ensure_preparation_cache_root_identity(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
) -> Result<(), PreparationError> {
    if preparation_cache_root_identity_matches(cache_root, expected_root_identity) {
        return Ok(());
    }
    Err(PreparationError::StorageUnavailable {
        path: cache_root.to_path_buf(),
        reason: "preparation-cache root differs from the broker's captured identity".into(),
    })
}

/// Recover any interrupted rotation for one repository while the caller holds
/// its preparation-cache lease.
///
/// Recovery runs in bounded slices. Each slice re-enters the crash-safe
/// recovery state machine from durable state, exactly as a separate attempt
/// would, so a slice that runs out of time loses nothing: every entry it
/// unlinked stays removed. Between slices the lease is renewed through
/// `progress`, and recovery keeps going for as long as each slice makes
/// progress, up to an overall ceiling. A fixed per-attempt deadline alone
/// cannot drain a retired store larger than one slice's throughput, which is
/// what left `submit prepare` failing on every attempt (#1236).
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn recover_rotation_debt(
    resource_db_path: &Path,
    cache_root: &Path,
    repository: &str,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<rotation_debt::RecoveryProgress, PreparationError> {
    recover_rotation_debt_with_limits(
        resource_db_path,
        cache_root,
        repository,
        expected_root_identity,
        root_binding,
        progress,
        SharedCacheRecoveryLimits::default(),
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn recover_rotation_debt_with_limits(
    resource_db_path: &Path,
    cache_root: &Path,
    repository: &str,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    limits: SharedCacheRecoveryLimits,
) -> Result<rotation_debt::RecoveryProgress, PreparationError> {
    ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
    ensure_preparation_cache_root_binding(root_binding)?;
    // A diagnostic label only: read without the device comparison, so a
    // renumbered record that recovery will re-prove is still named.
    let generation = rotation_debt::recorded_retired_component(cache_root, repository)
        .ok()
        .flatten();
    let has_debt = generation.is_some();
    let mut recorder = recovery_state::RecoveryRecorder::begin(
        resource_db_path,
        cache_root,
        repository,
        generation,
        now_ms(),
    );
    if has_debt {
        // A retired store is waiting: this is the long part. Say so now, with
        // what an earlier attempt counted as left, instead of scanning again
        // under the lease.
        if let Some((entries, lower_bound)) = recorder.remaining_estimate() {
            cache_activity::set_total(entries, lower_bound);
        }
        cache_activity::announce_now();
    }
    let outcome = run_rotation_recovery_slices(
        |deadline, heartbeat| {
            rotation_debt::recover_with_journal_and_root_guard(
                cache_root,
                resource_db_path,
                repository,
                deadline,
                || {
                    validate_preparation_cache_binding_for_recovery(root_binding)?;
                    heartbeat()
                },
            )
        },
        progress,
        &mut |entries| recorder.slice(entries, now_ms()),
        limits,
    );
    match outcome {
        Ok(recovered) => {
            recorder.complete(0, now_ms());
            Ok(recovered)
        }
        Err(RotationRecoveryStop::Heartbeat(error)) => {
            recorder.incomplete(0, None, error.to_string(), now_ms());
            Err(error)
        }
        Err(RotationRecoveryStop::Incomplete(incomplete)) => {
            let (remaining_text, remaining) = remaining_rotation_debt(cache_root, repository);
            let reason = incomplete.refusal_reason(&remaining_text);
            recorder.incomplete(0, remaining, incomplete.reason.to_string(), now_ms());
            Err(PreparationError::StorageUnavailable {
                path: cache_root.join(repository),
                reason,
            })
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// How long one recovery slice may run before the lease is renewed and the
/// slice's progress is judged.
const SHARED_CACHE_RECOVERY_SLICE: Duration = Duration::from_secs(5);
#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Ceiling on one recovery call. Recovery continues past a slice only while
/// slices keep unlinking entries, and never beyond this.
const SHARED_CACHE_RECOVERY_MAX_TOTAL: Duration = Duration::from_secs(600);
#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Bounds on the read-only count of what remains after incomplete recovery.
const SHARED_CACHE_RECOVERY_REMAINING_MAX_ENTRIES: usize = 100_000;
#[cfg(any(target_os = "linux", target_os = "macos"))]
const SHARED_CACHE_RECOVERY_REMAINING_MAX_ELAPSED: Duration = Duration::from_secs(1);

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy)]
struct SharedCacheRecoveryLimits {
    slice: Duration,
    max_total: Duration,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Default for SharedCacheRecoveryLimits {
    fn default() -> Self {
        Self {
            slice: SHARED_CACHE_RECOVERY_SLICE,
            max_total: SHARED_CACHE_RECOVERY_MAX_TOTAL,
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug)]
enum RotationRecoveryStop {
    /// The lease renewal or storage check failed; reported unchanged.
    Heartbeat(PreparationError),
    Incomplete(RotationRecoveryIncomplete),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug)]
struct RotationRecoveryIncomplete {
    entries_reclaimed: usize,
    slices: usize,
    elapsed: Duration,
    reason: RotationRecoveryStopReason,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug)]
enum RotationRecoveryStopReason {
    /// A slice ran out of time without unlinking anything.
    NoProgress(std::io::Error),
    /// Slices were progressing, but the call reached its overall ceiling.
    TotalLimit(std::io::Error, Duration),
    /// Recovery refused or failed for a reason other than time.
    Failed(std::io::Error),
    /// Recovery returned without error and without completing.
    Stopped,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg(any(target_os = "linux", target_os = "macos"))]
impl std::fmt::Display for RotationRecoveryStopReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoProgress(source) => {
                write!(
                    formatter,
                    "{source}, and the last recovery slice unlinked nothing"
                )
            }
            Self::TotalLimit(source, limit) => write!(
                formatter,
                "{source}, and this attempt reached its {}s recovery limit",
                limit.as_secs()
            ),
            Self::Failed(source) => source.fmt(formatter),
            Self::Stopped => formatter.write_str("recovery stopped before completing"),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl RotationRecoveryIncomplete {
    fn describe(&self, remaining: &str) -> String {
        let reason = &self.reason;
        format!(
            "shared-cache rotation recovery is incomplete after unlinking {} filesystem entries \
             in {} recovery slice(s) over {:.1}s: {reason}; progress is kept between attempts \
             (unlinked entries stay removed, so a retry resumes on what remains); {remaining}",
            self.entries_reclaimed,
            self.slices,
            self.elapsed.as_secs_f64(),
        )
    }

    /// [`Self::describe`], followed by the targeted recovery path when a
    /// plain retry cannot clear the stop.
    fn refusal_reason(&self, remaining: &str) -> String {
        let mut reason = self.describe(remaining);
        if let Some(next) = rotation_recovery_next_action(&self.reason) {
            reason.push_str("; next: ");
            reason.push_str(next);
        }
        reason
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Drive recovery slices until recovery completes, a slice makes no progress,
/// recovery fails for a reason other than time, or the overall ceiling
/// passes. `slice` receives its deadline and a heartbeat it must call before
/// each recovery mutation; the heartbeat forwards to `progress(false)` so the
/// lease stays renewed inside a slice, and `progress(true)` runs between
/// slices.
fn run_rotation_recovery_slices(
    mut slice: impl FnMut(
        Instant,
        &mut dyn FnMut() -> std::io::Result<()>,
    ) -> Result<rotation_debt::RecoveryProgress, rotation_debt::RecoveryError>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    observe: &mut dyn FnMut(usize),
    limits: SharedCacheRecoveryLimits,
) -> Result<rotation_debt::RecoveryProgress, RotationRecoveryStop> {
    let started = Instant::now();
    let mut entries_reclaimed = 0usize;
    let mut found_debt = false;
    let mut slices = 0usize;
    loop {
        slices += 1;
        let mut heartbeat_error = None;
        let result = {
            let mut heartbeat = || match progress(false) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let source = std::io::Error::other(error.to_string());
                    heartbeat_error = Some(error);
                    Err(source)
                }
            };
            slice(Instant::now() + limits.slice, &mut heartbeat)
        };
        if let Some(error) = heartbeat_error {
            return Err(RotationRecoveryStop::Heartbeat(error));
        }
        let (slice_progress, failure) = match result {
            Ok(slice_progress) => (slice_progress, None),
            Err(error) => (error.progress, Some(error.source)),
        };
        entries_reclaimed = entries_reclaimed.saturating_add(slice_progress.entries_reclaimed);
        cache_activity::observe(entries_reclaimed as u64, None);
        found_debt |= slice_progress.found_debt;
        observe(slice_progress.entries_reclaimed);
        let reason = match failure {
            None if slice_progress.complete => {
                return Ok(rotation_debt::RecoveryProgress {
                    found_debt,
                    complete: true,
                    bytes_reclaimed: slice_progress.bytes_reclaimed,
                    entries_reclaimed,
                });
            }
            None => RotationRecoveryStopReason::Stopped,
            Some(source) if source.kind() == std::io::ErrorKind::TimedOut => {
                if slice_progress.entries_reclaimed == 0 {
                    RotationRecoveryStopReason::NoProgress(source)
                } else if started.elapsed() >= limits.max_total {
                    RotationRecoveryStopReason::TotalLimit(source, limits.max_total)
                } else {
                    progress(true).map_err(RotationRecoveryStop::Heartbeat)?;
                    continue;
                }
            }
            Some(source) => RotationRecoveryStopReason::Failed(source),
        };
        return Err(RotationRecoveryStop::Incomplete(
            RotationRecoveryIncomplete {
                entries_reclaimed,
                slices,
                elapsed: started.elapsed(),
                reason,
            },
        ));
    }
}

/// What journal recovery refuses with when the live cache root is not the
/// directory its host journal row recorded. The text is owned by the journal
/// and debt modules, so a test feeds a real journal refusal through
/// [`rotation_recovery_next_action`] and fails if the wording drifts.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const ROOT_IDENTITY_JOURNAL_MISMATCH: &str =
    "preparation cache root identity differs from its durable journal";

/// The targeted recovery path for a stop that a plain retry cannot clear.
/// Recovery stays fail-closed: nothing here unlinks or rewrites anything.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rotation_recovery_next_action(reason: &RotationRecoveryStopReason) -> Option<&'static str> {
    let RotationRecoveryStopReason::Failed(source) = reason else {
        return None;
    };
    source
        .to_string()
        .contains(ROOT_IDENTITY_JOURNAL_MISMATCH)
        .then_some(
            "the cache root on disk is not the directory the host journal recorded (a \
             remounted or replaced volume, for example), so recovery refuses to touch it and \
             a plain retry fails the same way until that changes. Read this cache root's \
             `preparation_rotation_recovery` entry in \
             `aethyme broker advanced resources pressure --json`: a stop reason naming \
             root_volume_reproof_refused or debt_volume_reproof_refused states the failed \
             condition. First mount the original volume at the same path and rerun this \
             prepare. If the refusal persists, the documented last resort is to remove that \
             preparation cache root: it holds only reproducible package caches, and the next \
             prepare recreates it. Never edit the host journal by hand",
        )
}

/// Say how much of an interrupted rotation remains, from a bounded,
/// read-only count of the retired store named by the durable debt record.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn remaining_rotation_debt(cache_root: &Path, repository: &str) -> (String, Option<(u64, bool)>) {
    let retired_component = match rotation_debt::recorded_retired_component(cache_root, repository)
    {
        Ok(Some(retired_component)) => retired_component,
        Ok(None) => {
            return (
                "no in-cache rotation record names the remaining store".into(),
                None,
            );
        }
        Err(error) => {
            return (
                format!("the remaining entries could not be located: {error}"),
                None,
            );
        }
    };
    let retired = cache_root.join(retired_component);
    match count_tree_entries_bounded(
        &retired,
        SHARED_CACHE_RECOVERY_REMAINING_MAX_ENTRIES,
        Instant::now() + SHARED_CACHE_RECOVERY_REMAINING_MAX_ELAPSED,
    ) {
        Ok((entries, true)) => (
            format!("{entries} filesystem entries remain in the retired store"),
            Some((entries as u64, false)),
        ),
        Ok((entries, false)) => (
            format!(
                "at least {entries} filesystem entries remain in the retired store (the count stopped at its limit)"
            ),
            Some((entries as u64, true)),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (
            "the retired store is already removed; only rotation bookkeeping remains".into(),
            Some((0, false)),
        ),
        Err(error) => (
            format!("the remaining entries could not be counted: {error}"),
            None,
        ),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Count a tree's entries, root included, without following symlinks.
/// Returns whether the count is complete; it stops at either bound.
fn count_tree_entries_bounded(
    root: &Path,
    max_entries: usize,
    deadline: Instant,
) -> std::io::Result<(usize, bool)> {
    if !fs::symlink_metadata(root)?.is_dir() {
        return Ok((1, true));
    }
    let mut entries = 1usize;
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            if entries >= max_entries || Instant::now() >= deadline {
                return Ok((entries, false));
            }
            let entry = entry?;
            entries += 1;
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok((entries, true))
}

impl Broker {
    /// Rotation recoveries recorded on this host by `submit prepare` (#1236).
    /// Read-only and bounded: reads the small records only, creates no state,
    /// and never walks a cache store.
    pub(crate) fn preparation_rotation_recoveries(
        &self,
    ) -> Vec<recovery_state::RotationRecoveryRecord> {
        self.storage_context()
            .host_resource_db_path
            .as_deref()
            .map(|path| recovery_state::read_records(path, now_ms()))
            .unwrap_or_default()
    }

    /// What a running preparation of `session_id` reports doing while it
    /// holds the shared cache. Read-only and bounded, like the records above.
    fn preparation_cache_activity(
        &self,
        session_id: i64,
    ) -> Option<cache_activity::PreparationCacheActivity> {
        let path = self.storage_context().host_resource_db_path.as_deref()?;
        let now = now_ms();
        // Session ids are per repository, so confirm the repository, but
        // only once a record names this session: resolving the repository
        // identity can read Git configuration, and status runs often.
        let candidates = cache_activity::read_current(path, None, Some(session_id), now);
        if candidates.is_empty() {
            return None;
        }
        let repository = repository_identity(self);
        candidates
            .into_iter()
            .find(|record| record.repository == repository)
    }

    /// What a waiting session waits on: the fresh record of the session that
    /// holds this repository's shared cache.
    fn preparation_cache_waiting_on(
        &self,
        waiter: &cache_activity::PreparationCacheActivity,
    ) -> Option<PreparationCacheWaitingOn> {
        if waiter.operation.holds_cache() {
            return None;
        }
        let path = self.storage_context().host_resource_db_path.as_deref()?;
        let holder = current_cache_holder(path, &waiter.repository, waiter.session_id, now_ms())?;
        Some(PreparationCacheWaitingOn {
            session_id: holder.session_id,
            holder_pid: holder.holder_pid,
            current_operation: holder,
        })
    }

    /// Count consecutive budget inventories that could not decide, so a
    /// store that is never measured is surfaced instead of silently kept.
    fn record_shared_cache_inventory_outcome(
        &mut self,
        inventory: &cache_activity::PreparationCacheOperationSummary,
    ) {
        let previous = self
            .store_ref()
            .meta_get(SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY)
            .ok()
            .flatten()
            .and_then(|value| {
                serde_json::from_str::<SharedCacheInventoryInconclusive>(&value).ok()
            });
        let inconclusive = inventory
            .outcome
            .is_some_and(|outcome| outcome.starts_with("inconclusive"));
        let record = SharedCacheInventoryInconclusive {
            consecutive: if inconclusive {
                previous.as_ref().map_or(0, |previous| previous.consecutive) + 1
            } else {
                0
            },
            last_at_ms: now_ms(),
            outcome: inventory.outcome.unwrap_or("unknown").to_owned(),
            entries_seen: inventory.items_done,
            bytes_seen: inventory.bytes_observed.unwrap_or(0),
            elapsed_ms: inventory.elapsed_ms,
            // What the background measurement last reported stays with the
            // notice while checks keep being inconclusive.
            background_measurement: if inconclusive {
                previous
                    .as_ref()
                    .and_then(|previous| previous.background_measurement.clone())
            } else {
                None
            },
        };
        if !inconclusive && previous.is_none_or(|previous| previous.consecutive == 0) {
            return;
        }
        let written = serde_json::to_string(&record)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY, &value)
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record the shared-cache inventory outcome", written);
    }

    /// The repeated-inconclusive budget record, when it has reached the
    /// advice threshold. Read-only.
    pub(crate) fn shared_cache_inventory_inconclusive(
        &self,
    ) -> Option<SharedCacheInventoryInconclusive> {
        self.store_ref()
            .meta_get(SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<SharedCacheInventoryInconclusive>(&value).ok())
            .filter(|record| record.consecutive >= SHARED_CACHE_INVENTORY_INCONCLUSIVE_ADVICE_AFTER)
    }
}

impl Broker {
    /// Check the preparation's write volumes; under pressure, retire the
    /// shared package store and check again before refusing. The storage
    /// worker that removes the retired store and answers the refusal is
    /// started once.
    fn require_storage_or_reclaim(
        &mut self,
        binding: Option<&crate::broker::PreparationCacheRootBinding>,
        session_id: i64,
        root: &Path,
        digest: &str,
        check: &dyn Fn() -> Result<(), PreparationError>,
    ) -> Result<(), BrokerOpError> {
        let Err(error) = check() else {
            return Ok(());
        };
        let retired = self.reclaim_package_store_under_pressure(binding, session_id, root, digest);
        if retired && check().is_ok() {
            self.start_storage_recovery_worker();
            return Ok(());
        }
        let error = BrokerOpError::from(error);
        if self.persist_storage_refusal(&error) || retired {
            self.start_storage_recovery_worker();
        }
        if retired {
            eprintln!(
                "next: the storage worker is removing the retired package store in the \
                 background; rerun `aethyme broker submit prepare --session {session_id}` once \
                 it has freed space (`aethyme broker status --json` reports storage advice \
                 meanwhile)"
            );
        }
        Err(error)
    }

    /// Under storage pressure, rotate this repository's shared package store
    /// (only if no preparation holds the cache, alone or shared: the
    /// exclusive request is granted at once or not at all) and record the
    /// storage-recovery request that hands the retired tree to the storage
    /// worker; the caller starts the worker. Returns whether a store was
    /// retired.
    fn reclaim_package_store_under_pressure(
        &mut self,
        binding: Option<&crate::broker::PreparationCacheRootBinding>,
        session_id: i64,
        root: &Path,
        digest: &str,
    ) -> bool {
        let Some(binding) = binding else {
            return false;
        };
        let Some(resource_db_path) = self.storage_context().host_resource_db_path.clone() else {
            return false;
        };
        let repository_dir = binding.path.join(repository_identity(self));
        if !repository_dir
            .join(package_store::SHARED_PACKAGE_STORE_DIR)
            .is_dir()
        {
            return false;
        }
        let Ok(mut coordinator) = HostResourceCoordinator::open(&resource_db_path) else {
            return false;
        };
        let Ok(request) = preparation_resource_request(
            self,
            session_id,
            root,
            digest,
            SharedCacheMode::Exclusive,
            1,
        ) else {
            return false;
        };
        let grant = match coordinator.acquire_with_wait(&request, Duration::ZERO, |_| {}) {
            Ok(grant) => grant,
            Err(_) => {
                crate::phase_telemetry::add("package_store_rotation_busy", Duration::ZERO);
                return false;
            }
        };
        let retired = match binding.validate() {
            Ok(()) => package_store::retire_shared_store(&repository_dir)
                .ok()
                .flatten(),
            Err(_) => None,
        };
        crate::warn_unrecorded(
            "release the package-store rotation lease",
            coordinator.release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            ),
        );
        if retired.is_none() {
            return false;
        }
        crate::phase_telemetry::add("package_store_rotated_pressure", Duration::ZERO);
        // The rename freed nothing yet; the removal is the storage worker's
        // (its sweep removes every retired store, paced, outside any
        // command). Until 2026-11-23 this preparation removed it inline for
        // up to 30 s and on the busiest repository still refused after.
        let handed_off = {
            let _span = crate::phase_telemetry::span("package_store_retired_handoff");
            self.persist_storage_recovery_request()
        };
        crate::phase_telemetry::add(
            if handed_off {
                "package_store_retired_handed_to_worker"
            } else {
                "package_store_retired_handoff_failed"
            },
            Duration::ZERO,
        );
        eprintln!(
            "preparation cache: storage is under pressure; rotated this repository's shared package store and handed it to the storage worker for removal"
        );
        true
    }

    /// Remember whether the last preparation's package store shared a volume
    /// with its checkout, so `broker status` can say when sharing is
    /// impossible. One metadata write only when the answer is or was "no".
    fn record_package_store_volume(&mut self, report: Option<&package_store::PackageStoreReport>) {
        let Some(report) = report else {
            return;
        };
        let Some(same_volume) = report.same_volume else {
            return;
        };
        if same_volume && self.package_store_on_other_volume().is_none() {
            return;
        }
        let record = PackageStoreVolumeRecord {
            other_volume: !same_volume,
            store: report.path.clone(),
            at_ms: now_ms(),
        };
        let written = serde_json::to_string(&record)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(PACKAGE_STORE_VOLUME_KEY, &value)
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record the package-store volume", written);
    }

    /// Remember runtimes whose probe printed a different output for the same
    /// executable on two consecutive preparations, for `broker status`.
    fn record_unstable_runtime_probes(&mut self, runtimes: &[String]) {
        if runtimes.is_empty() {
            return;
        }
        let record = UnstableRuntimeProbes {
            runtimes: runtimes.to_vec(),
            at_ms: now_ms(),
        };
        let written = serde_json::to_string(&record)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(UNSTABLE_RUNTIME_PROBES_KEY, &value)
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record unstable runtime probes", written);
    }

    /// Remember this repository's last unverified runtime probes (or that
    /// there are none), for `broker status`: such a checkout never reports
    /// current, so a `required_for_hooks` step blocks its hooks.
    fn record_unverified_runtime_probes(
        &mut self,
        session_id: i64,
        probes: &[package_store::RuntimeIdentity],
    ) {
        let failing = probes
            .iter()
            .filter(|probe| {
                probe.runtime_identity == Some(package_store::RuntimeIdentityState::Unverified)
            })
            .map(|probe| UnverifiedRuntimeProbe {
                name: probe.name.clone(),
                reason: probe
                    .unverified_reason
                    .clone()
                    .unwrap_or_else(|| "the probe failed".into()),
            })
            .collect::<Vec<_>>();
        if failing.is_empty() && self.unverified_runtime_probes().is_none() {
            return;
        }
        let record = UnverifiedRuntimeProbes {
            session_id,
            runtimes: failing,
            at_ms: now_ms(),
        };
        let written = serde_json::to_string(&record)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(UNVERIFIED_RUNTIME_PROBES_KEY, &value)
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record unverified runtime probes", written);
    }

    /// The last preparation's unverified runtime probes, when there were
    /// any. Read-only: one metadata read.
    pub(crate) fn unverified_runtime_probes(&self) -> Option<UnverifiedRuntimeProbes> {
        self.store_ref()
            .meta_get(UNVERIFIED_RUNTIME_PROBES_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<UnverifiedRuntimeProbes>(&value).ok())
            .filter(|record| !record.runtimes.is_empty())
    }

    /// Runtimes whose probe output changed under an unchanged executable in
    /// the last day. Read-only: one metadata read.
    pub(crate) fn unstable_runtime_probes(&self) -> Option<UnstableRuntimeProbes> {
        self.store_ref()
            .meta_get(UNSTABLE_RUNTIME_PROBES_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<UnstableRuntimeProbes>(&value).ok())
            .filter(|record| now_ms().saturating_sub(record.at_ms) < 24 * 60 * 60 * 1000)
    }

    /// The last preparation's package store, when it was on another volume
    /// than its checkout. Read-only: one metadata read.
    pub(crate) fn package_store_on_other_volume(&self) -> Option<PackageStoreVolumeRecord> {
        self.store_ref()
            .meta_get(PACKAGE_STORE_VOLUME_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<PackageStoreVolumeRecord>(&value).ok())
            .filter(|record| record.other_volume)
    }
}

/// Broker metadata key for the last preparation's unverified runtime probes.
const UNVERIFIED_RUNTIME_PROBES_KEY: &str = "preparation.runtime_probe_unverified";

/// The runtime probes the last preparation could not verify.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct UnverifiedRuntimeProbes {
    pub(crate) session_id: i64,
    pub(crate) runtimes: Vec<UnverifiedRuntimeProbe>,
    pub(crate) at_ms: i64,
}

/// One unverified runtime probe and why.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct UnverifiedRuntimeProbe {
    pub(crate) name: String,
    pub(crate) reason: String,
}

/// Broker metadata key for the last unstable runtime-probe observation.
const UNSTABLE_RUNTIME_PROBES_KEY: &str = "preparation.runtime_probe_unstable";

/// Runtimes whose probe output changed while their executable did not.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct UnstableRuntimeProbes {
    pub(crate) runtimes: Vec<String>,
    pub(crate) at_ms: i64,
}

/// Broker metadata key for the last package-store volume observation.
const PACKAGE_STORE_VOLUME_KEY: &str = "preparation.package_store_volume";

/// Whether the last preparation's package store was on another volume.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct PackageStoreVolumeRecord {
    pub(crate) other_volume: bool,
    pub(crate) store: PathBuf,
    pub(crate) at_ms: i64,
}

/// Broker metadata key counting consecutive inconclusive budget inventories.
const SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY: &str =
    "preparation.shared_cache_inventory_inconclusive";
/// `broker status` advises once this many budget checks in a row could not
/// decide.
pub(crate) const SHARED_CACHE_INVENTORY_INCONCLUSIVE_ADVICE_AFTER: u64 = 3;

/// Consecutive budget inventories that stopped at a limit under budget.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SharedCacheInventoryInconclusive {
    pub(crate) consecutive: u64,
    pub(crate) last_at_ms: i64,
    pub(crate) outcome: String,
    pub(crate) entries_seen: u64,
    pub(crate) bytes_seen: u64,
    pub(crate) elapsed_ms: u64,
    /// What the background measurement queued by these checks last did:
    /// settled the question, or why it could not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) background_measurement: Option<String>,
}

/// What a waiting preparation waits on.
#[derive(Debug, Clone, Serialize)]
pub struct PreparationCacheWaitingOn {
    pub session_id: i64,
    pub holder_pid: u32,
    pub current_operation: cache_activity::PreparationCacheActivity,
}

/// The fresh record of whoever holds `repository`'s shared cache, other than
/// `session_id`: waiting records are not holders.
fn current_cache_holder(
    resource_db_path: &Path,
    repository: &str,
    session_id: i64,
    now_ms: i64,
) -> Option<cache_activity::PreparationCacheActivity> {
    cache_activity::read_current(resource_db_path, Some(repository), None, now_ms)
        .into_iter()
        .find(|record| record.operation.holds_cache() && record.session_id != session_id)
}

fn validate_preparation_cache_binding_for_recovery(
    binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> std::io::Result<()> {
    if let Some(binding) = binding {
        binding.validate().map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("captured preparation-cache root changed: {error}"),
            )
        })?;
    }
    Ok(())
}

/// What a rotation did, for the report and the event.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SharedCacheRotation {
    pub key: String,
    pub budget_bytes: u64,
    /// Exact logical size of the old store when its inventory completed.
    /// Null means the scan stopped at a reported time or entry limit.
    pub bytes_before: Option<u64>,
    /// Logical bytes observed so far; equals bytes_before for a complete scan.
    pub observed_bytes_lower_bound: u64,
    pub bytes_after: u64,
    /// True after the old store is fully removed. Incomplete recovery returns
    /// a storage refusal and leaves the durable debt for the next sweep.
    pub removed: bool,
    /// Whether the pre-rotation logical-size inventory completed.
    pub inventory_complete: bool,
    pub rotation_reason: SharedCacheRotationReason,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharedCacheRotationReason {
    /// A complete inventory found more logical bytes than the configured budget.
    BudgetExceeded,
    /// The bounded inventory elapsed-time limit was reached.
    InventoryTimeLimit,
    /// The bounded inventory entry-count limit was reached.
    InventoryEntryLimit,
}

fn preparation_cache_root_binding_for_broker(
    broker: &Broker,
) -> Result<crate::broker::PreparationCacheRootBinding, PreparationError> {
    let context = broker.storage_context();
    let fallback = context
        .preparation_cache_root_override
        .clone()
        .unwrap_or_else(|| PathBuf::from("preparation-cache"));
    context
        .preparation_cache_root_binding()
        .map_err(|error| PreparationError::StorageUnavailable {
            path: fallback.clone(),
            reason: format!("captured preparation-cache root is unavailable: {error}"),
        })?
        .ok_or_else(|| PreparationError::StorageUnavailable {
            path: fallback,
            reason: "the broker's captured host resource database path is unavailable".into(),
        })
}

/// Resolve the default cache root for tests of legacy/default configuration.
#[cfg(test)]
pub(crate) fn preparation_cache_root() -> Result<PathBuf, PreparationError> {
    let db = crate::default_host_resource_db_path()?;
    let parent = db
        .parent()
        .ok_or_else(|| invalid_config("host state has no parent directory"))?;
    Ok(parent.join("preparation-cache"))
}

const FULL_TIMEOUT_KEY: &str = "preparation.shared_cache_inventory_full_timeout";
const SHARED_CACHE_RETRY_ELAPSED: Duration = Duration::from_secs(10);

/// One shorter retry after a full foreground timeout. Keep walking until
/// the retry deadline so a smaller or faster store can still be decided.
fn retry_scan_limits(
    scan_key: &str,
    stamp: Option<&str>,
    now: i64,
    take_hint: impl FnOnce(&str) -> bool,
) -> SharedCacheScanLimits {
    let mut limits = SharedCacheScanLimits::default();
    if let Some(checked) = stamp.and_then(|value| value.parse::<i64>().ok())
        && budget_check_need(Some(checked), now) == Some(ExclusiveNeed::BudgetCheckDue)
        && take_hint(&format!("{scan_key}:{checked}"))
    {
        limits.max_elapsed = SHARED_CACHE_RETRY_ELAPSED;
    }
    limits
}

#[derive(Clone, Copy)]
struct SharedCacheScanLimits {
    max_entries: usize,
    max_depth: usize,
    max_elapsed: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SharedCacheInventoryLimit {
    Time,
    Entries,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SharedCacheInventory {
    Absent,
    Complete {
        bytes: u64,
    },
    BoundedIncomplete {
        observed_bytes_lower_bound: u64,
        limit: SharedCacheInventoryLimit,
    },
    /// The scan stopped early because the bytes seen passed the budget.
    OverBudget {
        observed_bytes_lower_bound: u64,
    },
}

impl Default for SharedCacheScanLimits {
    fn default() -> Self {
        Self {
            max_entries: SHARED_CACHE_SCAN_MAX_ENTRIES,
            max_depth: SHARED_CACHE_SCAN_MAX_DEPTH,
            max_elapsed: SHARED_CACHE_SCAN_MAX_ELAPSED,
        }
    }
}

#[cfg(test)]
fn directory_bytes(path: &Path) -> Result<Option<u64>, PreparationError> {
    directory_bytes_with_limits(path, SharedCacheScanLimits::default())
}

#[cfg(target_os = "linux")]
fn shared_cache_stat_device(device: libc::dev_t) -> Option<u64> {
    Some(device)
}

#[cfg(target_os = "macos")]
fn shared_cache_stat_device(device: libc::dev_t) -> Option<u64> {
    u64::try_from(device).ok()
}

#[cfg(test)]
fn directory_bytes_with_limits(
    path: &Path,
    limits: SharedCacheScanLimits,
) -> Result<Option<u64>, PreparationError> {
    directory_bytes_with_progress(path, limits, &mut |_| Ok(()))
}

#[cfg(test)]
fn directory_bytes_with_progress(
    path: &Path,
    limits: SharedCacheScanLimits,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<Option<u64>, PreparationError> {
    match directory_inventory_with_progress(path, limits, progress)? {
        SharedCacheInventory::Absent => Ok(None),
        SharedCacheInventory::Complete { bytes } => Ok(Some(bytes)),
        SharedCacheInventory::BoundedIncomplete { limit, .. } => {
            Err(shared_cache_inventory_limit_refusal(path, limit))
        }
        SharedCacheInventory::OverBudget {
            observed_bytes_lower_bound,
        } => Ok(Some(observed_bytes_lower_bound)),
    }
}

#[cfg(test)]
fn directory_inventory_with_progress(
    path: &Path,
    limits: SharedCacheScanLimits,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<SharedCacheInventory, PreparationError> {
    directory_inventory_with_budget(path, limits, None, progress)
}

/// The bounded no-follow inventory of `path`, stopping with
/// [`SharedCacheInventory::OverBudget`] once the bytes seen pass
/// `stop_above_bytes`.
fn directory_inventory_with_budget(
    path: &Path,
    limits: SharedCacheScanLimits,
    stop_above_bytes: Option<u64>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<SharedCacheInventory, PreparationError> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        directory_inventory_fd_relative_with_progress(
            path,
            limits,
            stop_above_bytes,
            |_| {},
            progress,
        )
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err(shared_cache_scan_refusal(
            path,
            "bounded no-follow inventory is unsupported on this platform",
        ))
    }
}

#[cfg(test)]
fn shared_cache_inventory_limit_refusal(
    path: &Path,
    limit: SharedCacheInventoryLimit,
) -> PreparationError {
    let reason = match limit {
        SharedCacheInventoryLimit::Time => "cache inventory time limit was exceeded",
        SharedCacheInventoryLimit::Entries => "cache inventory entry limit was exceeded",
    };
    shared_cache_scan_refusal(path, reason)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
struct SharedCacheDirectoryStream(*mut libc::DIR);

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl SharedCacheDirectoryStream {
    fn from_owned_fd(fd: libc::c_int, path: &Path) -> Result<Self, PreparationError> {
        // SAFETY: fd is an open directory descriptor and ownership transfers to
        // fdopendir on success. The stream is closed by Drop.
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            let source = std::io::Error::last_os_error();
            // SAFETY: fdopendir failed, so it did not take ownership of fd.
            unsafe { libc::close(fd) };
            return Err(shared_cache_scan_io_refusal(path, &source));
        }
        Ok(Self(stream))
    }

    fn fd(&self, path: &Path) -> Result<libc::c_int, PreparationError> {
        // SAFETY: self owns a live DIR stream until Drop.
        let fd = unsafe { libc::dirfd(self.0) };
        if fd < 0 {
            return Err(shared_cache_scan_io_refusal(
                path,
                &std::io::Error::last_os_error(),
            ));
        }
        Ok(fd)
    }

    fn next_name(&mut self, path: &Path) -> Result<Option<CString>, PreparationError> {
        // readdir reports end-of-directory and errors with the same null
        // pointer, so clear errno before each call and inspect it afterwards.
        // SAFETY: the platform-specific errno accessor points to this thread's
        // errno slot.
        unsafe { *shared_cache_errno_location() = 0 };
        // SAFETY: self owns a live DIR stream; readdir's pointer is copied
        // before another call can invalidate it.
        let entry = unsafe { libc::readdir(self.0) };
        if entry.is_null() {
            // SAFETY: errno was initialized above and readdir ran on this
            // thread.
            let errno = unsafe { *shared_cache_errno_location() };
            if errno == 0 {
                return Ok(None);
            }
            return Err(shared_cache_scan_io_refusal(
                path,
                &std::io::Error::from_raw_os_error(errno),
            ));
        }
        // SAFETY: POSIX dirent::d_name is a NUL-terminated name valid until
        // the next readdir call. CString copies the bytes now.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        CString::new(name)
            .map(Some)
            .map_err(|_| shared_cache_scan_refusal(path, "directory entry name is invalid"))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for SharedCacheDirectoryStream {
    fn drop(&mut self) {
        // SAFETY: this stream uniquely owns the DIR pointer from fdopendir.
        unsafe { libc::closedir(self.0) };
    }
}

#[cfg(target_os = "linux")]
unsafe fn shared_cache_errno_location() -> *mut libc::c_int {
    // SAFETY: libc exposes the calling thread's errno slot.
    unsafe { libc::__errno_location() }
}

#[cfg(target_os = "macos")]
unsafe fn shared_cache_errno_location() -> *mut libc::c_int {
    // SAFETY: libc exposes the calling thread's errno slot.
    unsafe { libc::__error() }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
struct SharedCacheDirectoryFrame {
    stream: SharedCacheDirectoryStream,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
enum SharedCacheScanOpenTarget {
    Root,
    Child,
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
fn directory_bytes_fd_relative_with_hook<F>(
    path: &Path,
    limits: SharedCacheScanLimits,
    before_open: F,
) -> Result<Option<u64>, PreparationError>
where
    F: FnMut(SharedCacheScanOpenTarget),
{
    match directory_inventory_fd_relative_with_progress(
        path,
        limits,
        None,
        before_open,
        &mut |_| Ok(()),
    )? {
        SharedCacheInventory::Absent => Ok(None),
        SharedCacheInventory::Complete { bytes } => Ok(Some(bytes)),
        SharedCacheInventory::BoundedIncomplete { limit, .. } => {
            Err(shared_cache_inventory_limit_refusal(path, limit))
        }
        SharedCacheInventory::OverBudget {
            observed_bytes_lower_bound,
        } => Ok(Some(observed_bytes_lower_bound)),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn directory_inventory_fd_relative_with_progress<F>(
    path: &Path,
    limits: SharedCacheScanLimits,
    stop_above_bytes: Option<u64>,
    before_open: F,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<SharedCacheInventory, PreparationError>
where
    F: FnMut(SharedCacheScanOpenTarget),
{
    directory_inventory_fd_relative_walk(
        path,
        limits,
        stop_above_bytes,
        SharedCacheScanConcurrency::Exclusive,
        before_open,
        progress,
        &mut |_, _| Ok(()),
    )
    .map(|(inventory, _)| inventory)
}

/// What a walk counted: entries it measured, and entries it skipped because
/// they vanished or were replaced while it ran (concurrent walks only).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SharedCacheWalkCounts {
    entries: u64,
    skipped: u64,
}

/// Whether anything may change the tree while it is walked.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SharedCacheScanConcurrency {
    /// The caller holds the cache alone: any change is a refusal.
    Exclusive,
    /// The caller holds no lease (the background measurement): an entry
    /// that vanishes or is replaced between listing and inspection is
    /// skipped, because a running preparation step may be writing the store.
    /// The total is then an estimate; it decides only whether a rotation is
    /// due, and the rotation itself runs under the lease with its own proofs.
    Concurrent,
}

/// The walk behind [`directory_inventory_fd_relative_with_progress`], also
/// returning what it counted and skipped. `on_entry` sees the running entry and
/// byte counts after each counted entry and may stop the walk with an error.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn directory_inventory_fd_relative_walk<F>(
    path: &Path,
    limits: SharedCacheScanLimits,
    stop_above_bytes: Option<u64>,
    concurrency: SharedCacheScanConcurrency,
    before_open: F,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    on_entry: &mut dyn FnMut(u64, u64) -> Result<(), PreparationError>,
) -> Result<(SharedCacheInventory, SharedCacheWalkCounts), PreparationError>
where
    F: FnMut(SharedCacheScanOpenTarget),
{
    let mut counted = SharedCacheWalkCounts::default();
    let inventory = directory_inventory_fd_relative_walk_counted(
        path,
        limits,
        stop_above_bytes,
        concurrency,
        before_open,
        progress,
        on_entry,
        &mut counted,
    )?;
    Ok((inventory, counted))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(clippy::too_many_arguments)]
fn directory_inventory_fd_relative_walk_counted<F>(
    path: &Path,
    limits: SharedCacheScanLimits,
    stop_above_bytes: Option<u64>,
    concurrency: SharedCacheScanConcurrency,
    mut before_open: F,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    on_entry: &mut dyn FnMut(u64, u64) -> Result<(), PreparationError>,
    counted: &mut SharedCacheWalkCounts,
) -> Result<SharedCacheInventory, PreparationError>
where
    F: FnMut(SharedCacheScanOpenTarget),
{
    use std::mem::MaybeUninit;

    let concurrent = concurrency == SharedCacheScanConcurrency::Concurrent;
    let vanished = |error: &std::io::Error| {
        concurrent
            && matches!(
                error.raw_os_error(),
                Some(libc::ENOENT) | Some(libc::ENOTDIR) | Some(libc::ELOOP)
            )
    };

    let started = Instant::now();
    let root_metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SharedCacheInventory::Absent);
        }
        Err(source) => return Err(shared_cache_scan_io_refusal(path, &source)),
    };
    if root_metadata.file_type().is_symlink() {
        return Err(shared_cache_scan_refusal(
            path,
            "cache store root is a symlink",
        ));
    }
    if !root_metadata.is_dir() {
        return Err(shared_cache_scan_refusal(
            path,
            "cache store root is not a directory",
        ));
    }
    if limits.max_depth == 0 {
        return Err(shared_cache_scan_refusal(
            path,
            "cache inventory directory depth limit was exceeded",
        ));
    }
    if shared_cache_scan_deadline_exceeded(started, limits) {
        return Ok(SharedCacheInventory::BoundedIncomplete {
            observed_bytes_lower_bound: 0,
            limit: SharedCacheInventoryLimit::Time,
        });
    }
    if limits.max_entries == 0 {
        return Ok(SharedCacheInventory::BoundedIncomplete {
            observed_bytes_lower_bound: 0,
            limit: SharedCacheInventoryLimit::Entries,
        });
    }

    let path_c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| shared_cache_scan_refusal(path, "cache store path is invalid"))?;
    let flags =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
    before_open(SharedCacheScanOpenTarget::Root);
    // SAFETY: path_c is NUL-terminated and flags request a directory without
    // following the final path component if it is a symlink.
    let root_fd = unsafe { libc::open(path_c.as_ptr(), flags) };
    if root_fd < 0 {
        let source = std::io::Error::last_os_error();
        if source.kind() == std::io::ErrorKind::NotFound {
            return Ok(SharedCacheInventory::Absent);
        }
        return Err(shared_cache_scan_io_refusal(path, &source));
    }

    let mut root_stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: root_fd is open and root_stat is writable storage for stat.
    if unsafe { libc::fstat(root_fd, root_stat.as_mut_ptr()) } != 0 {
        let source = std::io::Error::last_os_error();
        // SAFETY: fd was opened above and has not transferred to fdopendir.
        unsafe { libc::close(root_fd) };
        return Err(shared_cache_scan_io_refusal(path, &source));
    }
    // SAFETY: successful fstat initialized the structure.
    let root_stat = unsafe { root_stat.assume_init() };
    if root_stat.st_mode & libc::S_IFMT != libc::S_IFDIR
        || shared_cache_stat_device(root_stat.st_dev) != Some(root_metadata.dev())
        || root_stat.st_ino != root_metadata.ino()
    {
        // SAFETY: fd was opened above and has not transferred to fdopendir.
        unsafe { libc::close(root_fd) };
        return Err(shared_cache_scan_refusal(
            path,
            "cache store root changed during inventory",
        ));
    }
    let root_device = root_stat.st_dev;
    let root_stream = SharedCacheDirectoryStream::from_owned_fd(root_fd, path)?;
    let mut pending = vec![SharedCacheDirectoryFrame {
        stream: root_stream,
    }];
    let mut visited_entries = 0_usize;
    let mut bytes = 0_u64;

    loop {
        progress(false)?;
        if shared_cache_scan_deadline_exceeded(started, limits) {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Time,
            });
        }
        let Some(frame) = pending.last_mut() else {
            break;
        };
        let name = frame.stream.next_name(path)?;
        if shared_cache_scan_deadline_exceeded(started, limits) {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Time,
            });
        }
        let Some(name) = name else {
            pending.pop();
            continue;
        };
        if name.as_bytes() == b"." || name.as_bytes() == b".." {
            continue;
        }
        visited_entries = visited_entries.checked_add(1).ok_or_else(|| {
            shared_cache_scan_refusal(path, "cache inventory entry count overflowed")
        })?;
        cache_activity::observe(visited_entries as u64, Some(bytes));
        counted.entries = visited_entries as u64;
        on_entry(visited_entries as u64, bytes)?;
        if visited_entries > limits.max_entries {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Entries,
            });
        }

        let parent_fd = pending
            .last()
            .expect("nonempty directory stack")
            .stream
            .fd(path)?;
        if shared_cache_scan_deadline_exceeded(started, limits) {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Time,
            });
        }
        let mut entry_stat = MaybeUninit::<libc::stat>::uninit();
        // SAFETY: parent_fd is owned by the live stream, name is NUL-terminated,
        // and entry_stat is writable storage. AT_SYMLINK_NOFOLLOW classifies
        // links without opening their target.
        if unsafe {
            libc::fstatat(
                parent_fd,
                name.as_ptr(),
                entry_stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            let source = std::io::Error::last_os_error();
            if vanished(&source) {
                // Removed by a concurrent writer after it was listed.
                counted.skipped += 1;
                continue;
            }
            return Err(shared_cache_scan_io_refusal(path, &source));
        }
        if shared_cache_scan_deadline_exceeded(started, limits) {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Time,
            });
        }
        // SAFETY: successful fstatat initialized the structure.
        let entry_stat = unsafe { entry_stat.assume_init() };
        if entry_stat.st_dev != root_device {
            return Err(shared_cache_scan_refusal(
                path,
                "cache inventory crossed a filesystem boundary",
            ));
        }
        let entry_type = entry_stat.st_mode & libc::S_IFMT;
        match entry_type {
            libc::S_IFDIR => {
                if pending.len() >= limits.max_depth {
                    return Err(shared_cache_scan_refusal(
                        path,
                        "cache inventory directory depth limit was exceeded",
                    ));
                }
                if shared_cache_scan_deadline_exceeded(started, limits) {
                    return Ok(SharedCacheInventory::BoundedIncomplete {
                        observed_bytes_lower_bound: bytes,
                        limit: SharedCacheInventoryLimit::Time,
                    });
                }
                before_open(SharedCacheScanOpenTarget::Child);
                // SAFETY: name is NUL-terminated and parent_fd remains live.
                let child_fd = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
                if child_fd < 0 {
                    let source = std::io::Error::last_os_error();
                    if vanished(&source) {
                        // Removed or replaced by a concurrent writer.
                        counted.skipped += 1;
                        continue;
                    }
                    return Err(shared_cache_scan_io_refusal(path, &source));
                }
                let mut child_stat = MaybeUninit::<libc::stat>::uninit();
                // SAFETY: child_fd is open and child_stat is writable storage.
                if unsafe { libc::fstat(child_fd, child_stat.as_mut_ptr()) } != 0 {
                    let source = std::io::Error::last_os_error();
                    // SAFETY: child_fd remains owned here because fdopendir was
                    // not called after the failed fstat.
                    unsafe { libc::close(child_fd) };
                    return Err(shared_cache_scan_io_refusal(path, &source));
                }
                // SAFETY: successful fstat initialized the structure.
                let child_stat = unsafe { child_stat.assume_init() };
                if child_stat.st_mode & libc::S_IFMT != libc::S_IFDIR
                    || child_stat.st_dev != root_device
                    || child_stat.st_dev != entry_stat.st_dev
                    || child_stat.st_ino != entry_stat.st_ino
                {
                    // SAFETY: child_fd remains owned here because fdopendir was
                    // not called after validation failed.
                    unsafe { libc::close(child_fd) };
                    if concurrent && child_stat.st_dev == root_device {
                        // Replaced by a concurrent writer between the listing
                        // and the open; never a filesystem crossing.
                        counted.skipped += 1;
                        continue;
                    }
                    return Err(shared_cache_scan_refusal(
                        path,
                        "cache directory changed or crossed a filesystem boundary",
                    ));
                }
                let child = SharedCacheDirectoryStream::from_owned_fd(child_fd, path)?;
                if shared_cache_scan_deadline_exceeded(started, limits) {
                    return Ok(SharedCacheInventory::BoundedIncomplete {
                        observed_bytes_lower_bound: bytes,
                        limit: SharedCacheInventoryLimit::Time,
                    });
                }
                pending.push(SharedCacheDirectoryFrame { stream: child });
            }
            libc::S_IFREG | libc::S_IFLNK => {
                let size = u64::try_from(entry_stat.st_size).map_err(|_| {
                    shared_cache_scan_refusal(path, "cache entry has an invalid size")
                })?;
                bytes = bytes.checked_add(size).ok_or_else(|| {
                    shared_cache_scan_refusal(path, "cache inventory byte count overflowed")
                })?;
                if stop_above_bytes.is_some_and(|limit| bytes > limit) {
                    cache_activity::observe(visited_entries as u64, Some(bytes));
                    return Ok(SharedCacheInventory::OverBudget {
                        observed_bytes_lower_bound: bytes,
                    });
                }
            }
            _ => {
                return Err(shared_cache_scan_refusal(
                    path,
                    "cache inventory contains a special file",
                ));
            }
        }
    }

    Ok(SharedCacheInventory::Complete { bytes })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn shared_cache_scan_deadline_exceeded(started: Instant, limits: SharedCacheScanLimits) -> bool {
    started.elapsed() >= limits.max_elapsed
}

fn shared_cache_scan_refusal(path: &Path, reason: &str) -> PreparationError {
    PreparationError::StorageUnavailable {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn shared_cache_scan_io_refusal(path: &Path, source: &std::io::Error) -> PreparationError {
    PreparationError::StorageUnavailable {
        path: path.to_path_buf(),
        reason: format!("cache inventory could not be read ({:?})", source.kind()),
    }
}

fn require_preparation_storage(
    main_root: &Path,
    paths: &[PathBuf],
) -> Result<(), PreparationError> {
    preparation_storage_with(
        paths,
        crate::verification::removable_volume_unavailable_reason,
        |path| crate::disk_headroom::available_headroom_at_or_above_for(main_root, path),
    )
}

fn ensure_preparation_cache_root_binding(
    binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> Result<(), PreparationError> {
    if let Some(binding) = binding {
        binding
            .validate()
            .map_err(|error| PreparationError::StorageUnavailable {
                path: binding.path.clone(),
                reason: format!("captured preparation-cache root changed: {error}"),
            })?;
        ensure_preparation_cache_root_identity(&binding.path, binding.identity.as_deref())?;
    }
    Ok(())
}

fn require_preparation_storage_with_cache_root(
    main_root: &Path,
    paths: &[PathBuf],
    binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> Result<(), PreparationError> {
    require_preparation_storage(main_root, paths)?;
    ensure_preparation_cache_root_binding(binding)
}

fn is_storage_unavailable(error: &BrokerOpError) -> bool {
    matches!(
        error,
        BrokerOpError::Preparation(PreparationError::StorageUnavailable { .. })
    )
}

fn best_effort_failed_preparation_cleanup(
    write_state: impl FnOnce() -> Result<(), PreparationError>,
    release_lease: impl FnOnce() -> Result<(), PreparationError>,
) -> bool {
    if let Err(error) = write_state() {
        warn_preparation_cleanup_failure("write failed preparation state", &error);
    }
    match release_lease() {
        Ok(()) => true,
        Err(error) => {
            warn_preparation_cleanup_failure("release host resource lease", &error);
            false
        }
    }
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

fn route_preparation_command_failure(
    error: &BrokerOpError,
    context: PreparationCommandFailureContext<'_>,
    recover_storage_pressure: impl FnOnce(&BrokerOpError) -> bool,
) -> bool {
    let PreparationCommandFailureContext {
        step,
        state_path,
        record,
        coordinator,
        grant,
        exit_code,
        write_exit_code,
    } = context;
    if matches!(
        error,
        BrokerOpError::Preparation(PreparationError::CleanupUnknown { .. })
    ) {
        // A process of the step may still run. Keep the durable in-progress
        // record and quarantine the host lease until an operator inspects
        // the effects and chooses how to reconcile them.
        quarantine_grant_best_effort(coordinator, grant);
        return false;
    }
    if matches!(
        error,
        BrokerOpError::Preparation(PreparationError::CommandOutcomeUnknown { .. })
    ) {
        // Cleanup was verified: no process of the step remains, but its
        // effects are unknown. Keep the in-progress record (which records
        // only the steps that finished) and release the lease, so the run
        // reads `interrupted` once this process exits and the next prepare
        // verifies its finished steps and reruns the rest, as the refusal's
        // `retry_prepare` action promises. A quarantined lease would hold the
        // record in progress and refuse that retry.
        release_grant_best_effort(coordinator, grant);
        return false;
    }

    let recovery_persisted = recover_storage_pressure(error);
    record.state = PreparationState::Failed;
    record.failed_step = Some(step.into());
    if write_exit_code {
        record.exit_code = exit_code;
    }
    record.completed_at = Some(now_ms());
    let lease_released = best_effort_failed_preparation_cleanup(
        || write_record(state_path, record),
        || release_grant(coordinator, grant),
    );
    recovery_persisted && lease_released
}

/// Whether the host resource database at `path` holds `lease_id` at exactly
/// `generation` in the `released` state with its holder process provably
/// gone. A missing database is never read as
/// evidence: a read-only open of one is an empty in-memory registry.
fn lease_released_in(path: &Path, lease_id: &str, generation: u64) -> bool {
    if !path.is_file() {
        return false;
    }
    let Ok(coordinator) = HostResourceCoordinator::open_read_only(path) else {
        return false;
    };
    // A succeeding preparer releases its lease a moment before it writes
    // `current`; until its process is gone, a released lease is not proof
    // that the run ended.
    matches!(
        coordinator.lease_state(lease_id),
        Ok(Some((crate::HostLeaseState::Released, recorded, holder_gone)))
            if recorded == generation && holder_gone
    )
}

fn ensure_preparation_retry_allowed(
    session_id: i64,
    state: PreparationState,
) -> Result<(), PreparationError> {
    if state == PreparationState::InProgress {
        return Err(PreparationError::PriorPreparationIncomplete { session_id });
    }
    Ok(())
}

fn release_grant_best_effort(
    coordinator: &mut Option<HostResourceCoordinator>,
    grant: &mut Option<crate::HostResourceGrant>,
) -> bool {
    match release_grant(coordinator, grant) {
        Ok(()) => true,
        Err(error) => {
            warn_preparation_cleanup_failure("release host resource lease", &error);
            false
        }
    }
}

fn quarantine_grant_best_effort(
    coordinator: &mut Option<HostResourceCoordinator>,
    grant: &mut Option<crate::HostResourceGrant>,
) -> bool {
    let (Some(coordinator), Some(grant_ref)) = (coordinator.as_mut(), grant.as_ref()) else {
        if grant.is_some() {
            warn_preparation_cleanup_failure(
                "quarantine host resource lease after unverified process cleanup",
                &"coordinator is unavailable",
            );
            return false;
        }
        return true;
    };
    match coordinator.quarantine(
        &grant_ref.lease.lease_id,
        grant_ref.lease.generation,
        &grant_ref.ownership_token,
    ) {
        Ok(lease) if lease.state == crate::HostLeaseState::Quarantined => {
            grant.take();
            true
        }
        Ok(lease) => {
            warn_preparation_cleanup_failure(
                "quarantine host resource lease after unverified process cleanup",
                &format!("lease returned in unexpected state {:?}", lease.state),
            );
            false
        }
        Err(error) => {
            warn_preparation_cleanup_failure(
                "quarantine host resource lease after unverified process cleanup",
                &error,
            );
            false
        }
    }
}

fn warn_preparation_cleanup_failure(action: &str, error: &impl std::fmt::Display) {
    eprintln!("warning: could not {action} after preparation refusal: {error}");
}

fn preparation_storage_with(
    paths: &[PathBuf],
    unavailable: impl FnMut(&Path) -> Option<String>,
    headroom: impl FnMut(&Path) -> Option<crate::disk_headroom::DiskHeadroom>,
) -> Result<(), PreparationError> {
    preparation_storage_within(
        paths,
        unavailable,
        headroom,
        crate::DEFAULT_GATE_HEADROOM_BYTES,
        crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
    )
}

/// What a running step's heartbeat requires, never the build reserve (which
/// is checked before each step is dispatched): the install's own volumes
/// (`install`: the worktree and the shared cache directory) keep
/// [`outcome_recovery::INSTALL_RESERVE_BYTES`], so an install cannot drive
/// them to zero; the broker's state (`bookkeeping`: `.aethyme` and the host
/// resource database) keeps [`outcome_recovery::BOOKKEEPING_RESERVE_BYTES`],
/// room to record the outcome. Under the build reserve a heartbeat stopped
/// installs that had run for 20 minutes because the host state disk dipped
/// to 8 GiB.
fn require_running_step_storage(
    main_root: &Path,
    install: &[PathBuf],
    bookkeeping: &[PathBuf],
    binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> Result<(), PreparationError> {
    running_step_storage_with(
        install,
        bookkeeping,
        crate::verification::removable_volume_unavailable_reason,
        |path| crate::disk_headroom::available_headroom_at_or_above_for(main_root, path),
    )?;
    ensure_preparation_cache_root_binding(binding)
}

/// [`require_running_step_storage`]'s floors, with the probes injected.
fn running_step_storage_with(
    install: &[PathBuf],
    bookkeeping: &[PathBuf],
    mut unavailable: impl FnMut(&Path) -> Option<String>,
    mut headroom: impl FnMut(&Path) -> Option<crate::disk_headroom::DiskHeadroom>,
) -> Result<(), PreparationError> {
    preparation_storage_within(
        install,
        &mut unavailable,
        &mut headroom,
        outcome_recovery::INSTALL_RESERVE_BYTES,
        outcome_recovery::INSTALL_RESERVE_INODES,
    )?;
    preparation_storage_within(
        bookkeeping,
        unavailable,
        headroom,
        outcome_recovery::BOOKKEEPING_RESERVE_BYTES,
        outcome_recovery::BOOKKEEPING_RESERVE_INODES,
    )
}

fn preparation_storage_within(
    paths: &[PathBuf],
    mut unavailable: impl FnMut(&Path) -> Option<String>,
    mut headroom: impl FnMut(&Path) -> Option<crate::disk_headroom::DiskHeadroom>,
    required_bytes: u64,
    required_inodes: u64,
) -> Result<(), PreparationError> {
    for path in paths {
        let reason = unavailable(path).or_else(|| {
            let reading = headroom(path);
            crate::disk_headroom::refusal_with_headroom(
                reading.map(|reading| reading.bytes),
                reading.and_then(|reading| reading.inodes),
                required_bytes,
                required_inodes,
            )
        });
        if let Some(reason) = reason {
            return Err(PreparationError::StorageUnavailable {
                path: path.clone(),
                reason,
            });
        }
    }
    Ok(())
}

fn repository_identity(broker: &Broker) -> String {
    repository_identity_for_repo(broker.repo_handle())
}

pub(crate) fn repository_identity_for_repo(repo: &crate::GitRepo) -> String {
    crate::resolve_remote_target(repo, "origin", None)
        .map(|target| hash_text(&target.coordination_key))
        .unwrap_or_else(|_| hash_text(&repo.root().to_string_lossy()))
}

fn release_grant(
    coordinator: &mut Option<HostResourceCoordinator>,
    grant: &mut Option<crate::HostResourceGrant>,
) -> Result<(), PreparationError> {
    match (coordinator.as_mut(), grant.as_ref()) {
        (Some(coordinator), Some(leased_grant)) => {
            let lease_id = leased_grant.lease.lease_id.clone();
            let generation = leased_grant.lease.generation;
            let ownership_token = leased_grant.ownership_token.clone();
            coordinator.release(&lease_id, generation, &ownership_token)?;
            grant.take();
        }
        (Some(_), None) | (None, None) => {}
        (None, Some(_)) => {
            return Err(PreparationError::InvalidState {
                path: "host-resource lease".into(),
                reason: "coordinator and acquired grant are inconsistent".into(),
            });
        }
    }
    Ok(())
}

/// An `Invalid` status for `error`, counting its cause once. The cause names
/// are a fixed list (`preparation_status_invalid_<cause>`): `config_error`
/// (the declaration does not load, parse or serialize), `invalid_input` (a
/// declared input is missing, a symlink, not a regular file, or changed while
/// it was read), `unreadable_input` (an input or state file failed to open or
/// read), `runtime_probe_failure` (a declared runtime executable cannot be
/// resolved) and `other`.
fn invalid_status_for(session_id: i64, error: &PreparationError) -> PreparationStatus {
    let counter = match error {
        PreparationError::InvalidConfig { .. } => "preparation_status_invalid_config_error",
        PreparationError::InvalidInput { .. } => "preparation_status_invalid_invalid_input",
        PreparationError::Io { .. } => "preparation_status_invalid_unreadable_input",
        PreparationError::RuntimeProbe { .. } => "preparation_status_invalid_runtime_probe_failure",
        _ => "preparation_status_invalid_other",
    };
    crate::phase_telemetry::add(counter, std::time::Duration::ZERO);
    invalid_status(session_id, error.to_string())
}

fn invalid_status(session_id: i64, reason: String) -> PreparationStatus {
    PreparationStatus {
        schema_version: PREPARATION_SCHEMA_VERSION,
        session_id,
        state: PreparationState::Invalid,
        expected_digest: None,
        recorded_digest: None,
        source_digest: None,
        recorded_source_digest: None,
        missing_outputs: Vec::new(),
        hook_required: true,
        reason,
        next_action: Some(format!(
            "fix {PREPARATION_CONFIG_RELPATH}, then run `aethyme broker submit prepare --session {session_id}`"
        )),
        // Fixing the declaration is a repository edit, not a preparation.
        authorized_by_policy: false,
        current_operation: None,
        waiting_on: None,
        shared_cache_background_measurement: None,
        package_store: None,
        runtimes: Vec::new(),
        retry_after_seconds: None,
    }
}

fn invalid_config(reason: impl Into<String>) -> PreparationError {
    PreparationError::InvalidConfig {
        path: PREPARATION_CONFIG_RELPATH.into(),
        reason: reason.into(),
    }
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
            let due = now + Duration::from_secs(PREPARATION_LEASE_TTL_SECONDS / 3);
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
        let due = now + Duration::from_secs(PREPARATION_LEASE_TTL_SECONDS / 3);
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
