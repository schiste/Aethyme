//! Opt-in, per-repository macOS scheduling for the public fixed GC sweep.
//!
//! The service plan binds the immutable router and engine pair selected by the
//! managed installer. The LaunchAgent only invokes the public `gc sweep`
//! command; native GC policy, admission, singleton and retry state stay in the
//! broker.

use crate::scheduled_service::{
    absolute_directory, binary_digest, digest, executable, invalid, text, xml,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PLAN_SCHEMA: &str = "aethyme.gc-sweep-service-plan/v1";
const CONTROL_SCHEMA: &str = "aethyme.gc-sweep-service-control/v1";
const RECEIPT_SCHEMA: &str = "aethyme.gc-sweep-service-last-pass/v1";
const REFRESH_SCHEMA: &str = "aethyme.gc-sweep-service-refresh/v1";
const ERROR_SCHEMA: &str = "aethyme.gc-sweep-service-last-error/v1";
const STARTED_SCHEMA: &str = "aethyme.gc-sweep-service-tick-started/v1";
/// Written by a managed tick before it touches the repository or its pools.
const TICK_STARTED_RECEIPT: &str = "tick-started.json";
/// A tick that started this long ago and wrote neither a pass nor an error
/// is reported as blocked: one full service interval, after which launchd
/// has already coalesced (skipped) the next tick behind it.
const TICK_BLOCKED_AFTER_MS: u64 = SERVICE_INTERVAL_SECONDS * 1000;
/// The command that rebinds this repository's service to the running runtime.
pub(crate) const REFRESH_COMMAND: &str = "aethyme broker gc service refresh";
const SERVICE_DIRECTORY: &str = "Library/Application Support/Aethyme/gc-sweep-services";
const UNIT_DIRECTORY: &str = "Library/LaunchAgents";
const SERVICE_ENV_UUID: &str = "AETHYME_GC_SWEEP_SERVICE_UUID";
const SERVICE_ENV_GENERATION: &str = "AETHYME_GC_SWEEP_SERVICE_GENERATION";
/// The search path the sweep runs with. launchd starts a job with only
/// `/usr/bin:/bin:/usr/sbin:/sbin`, where the system Git resolves but a
/// Homebrew `jj` does not: every jj lane (removal forget, orphan workspace
/// forget, operation-history trim) then failed to spawn with ENOENT, so
/// only sweeps started from an agent's shell ever ran them. The same list
/// the PR-watch service uses.
const SERVICE_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
const SERVICE_INTERVAL_SECONDS: u64 = 900;
const MAX_RECEIPT_BYTES: usize = 4096;
const VERSION_PROBE_BYTES: usize = 4096;
const VERSION_PROBE_BUDGET: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Plan {
    pub schema: String,
    pub repository_uuid: String,
    pub repository: PathBuf,
    pub home: PathBuf,
    pub uid: u32,
    pub managed_root: PathBuf,
    pub version_directory: PathBuf,
    pub runtime_version: String,
    pub runtime_build_identity: String,
    pub router: PathBuf,
    pub engine: PathBuf,
    pub router_sha256: String,
    pub engine_sha256: String,
    pub directory: PathBuf,
    pub receipt_path: PathBuf,
    pub label: String,
    pub unit_path: PathBuf,
    pub interval_seconds: u64,
    pub generation: String,
    pub unit: String,
    pub digest: String,
}

/// The installer-managed immutable router and engine pair a scheduled
/// service is pinned to (shared with [`crate::host_janitor::service`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimePair {
    pub(crate) managed_root: PathBuf,
    pub(crate) version_directory: PathBuf,
    pub(crate) runtime_version: String,
    pub(crate) runtime_build_identity: String,
    pub(crate) router: PathBuf,
    pub(crate) engine: PathBuf,
    pub(crate) router_sha256: String,
    pub(crate) engine_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ControlReceipt {
    schema: String,
    plan_digest: String,
    generation: String,
    action: String,
    scheduler_state: String,
    operation_result: String,
    observed_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LastPassReceipt {
    schema: String,
    repository_uuid: String,
    generation: String,
    started_at_unix_ms: u64,
    finished_at_unix_ms: u64,
    outcome: String,
    directories_reclaimed: Option<usize>,
    budget_ms: Option<u64>,
    disk_pressured: Option<bool>,
    legacy_unscoped_state: Option<String>,
    error: Option<String>,
    // Per-lane fields, added within v1: absent from older receipts, and
    // ignored by older readers (no `deny_unknown_fields`).
    /// `ran`, or why the artifact cache lane returned at once
    /// ([`crate::ArtifactSweepLane`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    artifact_lane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    entries_reclaimed: Option<usize>,
    /// Logical file bytes observed before unlink plus preparation-cache bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bytes_reclaimed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkouts_removed: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkouts_kept: Option<usize>,
    /// The trash as this pass found it (the last observation on a failed
    /// pass).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trash: Option<crate::CheckoutTrashBacklog>,
    /// Entries the paced deleter removed from the deletable backlog since
    /// the previous pass (a floor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trash_entries_drained: Option<usize>,
    /// Entries that left the deletable backlog since the previous pass
    /// without being deleted: their identity changed, they reached the
    /// failure cap, or a process uses them. Never counted as drained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trash_entries_held_back: Option<usize>,
    /// Set when the pass reclaimed nothing: the one cause that explains it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reclaimed_nothing_because: Option<String>,
    /// Consecutive passes, this one included, that reclaimed nothing.
    #[serde(default)]
    passes_without_reclaim: u64,
    /// When the first of those passes started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unreclaimed_since_unix_ms: Option<u64>,
}

/// Consecutive passes that reclaimed nothing before `broker status` says so
/// (two hours at the fixed 900 s interval).
const UNRECLAIMED_PASSES_ADVICE_THRESHOLD: u64 = 8;

/// What the paced host deleter did to the confirmed trash between the
/// previous pass and this one. It deletes the oldest entries first, so a
/// backlog that shrank (net of this pass's confirmations, and of entries
/// held back without being deleted) or whose oldest entry moved forward
/// while nothing was held back is draining. `None` without a previous
/// observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrashDrain {
    /// Entries deleted from the deletable backlog since the previous pass
    /// (a floor: entries trashed meanwhile hide some).
    entries: usize,
    /// Entries that left the deletable backlog without being deleted
    /// (identity changed, failure cap, in use) since the previous pass.
    held_back: usize,
    draining: bool,
}

fn trash_drain_since(
    previous: Option<&crate::CheckoutTrashBacklog>,
    current: &crate::CheckoutTrashBacklog,
) -> Option<TrashDrain> {
    let previous = previous?;
    // Entries newly held back left the deletable count too; they are not
    // the deleter's work. (A floor: one released meanwhile hides one.)
    let held_back = current.held_back().saturating_sub(previous.held_back());
    let entries = previous
        .deletable
        .saturating_add(current.confirmed_this_pass)
        .saturating_sub(current.deletable)
        .saturating_sub(held_back);
    let oldest_moved = match (
        previous.oldest_deletable_created_ms,
        current.oldest_deletable_created_ms,
    ) {
        (Some(before), Some(now)) => now > before,
        (Some(_), None) => true,
        _ => false,
    };
    Some(TrashDrain {
        entries,
        held_back,
        // The oldest entry may have moved only because it was held back.
        draining: entries > 0 || (oldest_moved && held_back == 0),
    })
}

/// Whether a pass reclaimed, confirmed or rebound anything, counting what
/// the paced deleter removed from the trash since the previous pass.
fn pass_reclaimed(report: &crate::ArtifactSweepReport, drain: Option<TrashDrain>) -> bool {
    report.directories_reclaimed > 0
        || report.entries_reclaimed > 0
        || report.observed_logical_file_bytes > 0
        || report.preparation_cache_bytes_reclaimed > 0
        || report.checkout_trash.confirmed_this_pass > 0
        || report.checkout_trash.rebound_this_pass > 0
        || drain.is_some_and(|drain| drain.draining)
        || report
            .auto_cleanup
            .as_ref()
            .is_some_and(|cleanup| !cleanup.removed.is_empty())
}

/// The one cause that explains a pass that reclaimed nothing: a stalled
/// deleter first (actionable), then the lane that actually blocked, then
/// trash rows no command can help. `None` when nothing reclaimable was in
/// view, or a trash backlog had no previous observation to compare with.
fn reclaimed_nothing_because(
    report: &crate::ArtifactSweepReport,
    drain: Option<TrashDrain>,
) -> Option<&'static str> {
    let trash = &report.checkout_trash;
    if trash.deletable > 0 && drain.is_some_and(|drain| !drain.draining) {
        Some("trash_not_draining")
    } else if report.artifact_lane == crate::ArtifactSweepLane::GcLockHeld {
        Some("artifact_lane_yielded_to_worker")
    } else if report.artifact_lane == crate::ArtifactSweepLane::Disabled {
        Some("artifact_lane_disabled")
    } else if report.artifact_lane == crate::ArtifactSweepLane::PausedByStrictCleanup {
        Some("artifact_lane_paused_by_strict_cleanup")
    } else if !report.complete {
        Some("artifact_lane_budget_spent")
    } else if trash.stale_pending > 0 {
        // Kept by the proofs (identity changed, session in use, trash not
        // readable as recorded): nothing to run, so never advised.
        Some("trash_entries_kept_by_proofs")
    } else if trash.identity_changed > 0 {
        // Confirmed entries present with another identity: never deleted;
        // `broker status` names them (`cleanup.trash-identity-changed`), and
        // no sweep or drain can act on them, so never advised here.
        Some("trash_entries_identity_changed")
    } else if trash.pending > 0 {
        Some("trash_entries_awaiting_mover")
    } else {
        None
    }
}

/// Kept alive for the managed tick so uninstall and control cannot remove or
/// change the generation while the sweep is running. The installer claim is
/// released around the broker open (which may block on the pool volume,
/// for instance on a privacy consent nobody can answer from a launchd job)
/// and taken again, with the plan and runtime re-verified, before the sweep.
#[cfg(target_os = "macos")]
pub(crate) struct ManagedTick {
    plan: Plan,
    bytes: Vec<u8>,
    started_at_unix_ms: u64,
    _claim: Option<crate::file_lock::ExclusiveFileLock>,
}

#[cfg(target_os = "macos")]
impl ManagedTick {
    /// Let refresh, install and control proceed while the broker opens.
    pub(crate) fn release_claim(&mut self) {
        self._claim = None;
    }

    /// Take the installer claim again (waiting up to [`RECLAIM_WAIT`]) and
    /// prove the generation this tick verified is still the installed one
    /// with the same verified runtime.
    pub(crate) fn reclaim(&mut self) -> io::Result<()> {
        let claim = reverify_claim(&self.plan, &self.bytes, RECLAIM_WAIT, verify_runtime)?;
        self._claim = Some(claim);
        Ok(())
    }

    /// Record a failed broker open: as this generation's pass only when the
    /// claim is retaken and the plan re-proven, else generation-free.
    pub(crate) fn record_open_failure(&mut self, error: &str) -> io::Result<()> {
        let (plan, bytes, started) = (&self.plan, &self.bytes, self.started_at_unix_ms);
        let claim = record_open_failure_with(plan, started, error, || {
            reverify_claim(plan, bytes, RECLAIM_WAIT, verify_runtime)
        })?;
        self._claim = claim;
        Ok(())
    }
}

/// How long a tick waits to retake the installer claim after the broker open.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const RECLAIM_WAIT: Duration = Duration::from_secs(2);

/// Retake `plan`'s installer claim, retrying for up to `wait`, then prove the
/// installed plan still has exactly `bytes` and `verify` accepts it.
fn reverify_claim(
    plan: &Plan,
    bytes: &[u8],
    wait: Duration,
    verify: impl FnOnce(&Plan) -> io::Result<()>,
) -> io::Result<crate::file_lock::ExclusiveFileLock> {
    let deadline = std::time::Instant::now() + wait;
    let claim = loop {
        match crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid) {
            Ok(claim) => break claim,
            Err(error) if std::time::Instant::now() >= deadline => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if load(&plan.home, &plan.repository_uuid)?.1 != bytes {
        return Err(invalid(
            "managed GC service plan changed while the broker opened",
        ));
    }
    verify(plan)?;
    Ok(claim)
}

/// Record a tick whose broker open failed. Under a claim `reverify` retook
/// for the unchanged plan, as this generation's last pass; when the plan
/// changed (a refresh published another generation meanwhile) or cannot be
/// re-proven, as the generation-free `last-error.json`, never as a last-pass
/// receipt bound to a plan the directory no longer serves.
fn record_open_failure_with(
    plan: &Plan,
    started_at_unix_ms: u64,
    error: &str,
    reverify: impl FnOnce() -> io::Result<crate::file_lock::ExclusiveFileLock>,
) -> io::Result<Option<crate::file_lock::ExclusiveFileLock>> {
    match reverify() {
        Ok(claim) => {
            write_last_pass(plan, started_at_unix_ms, None, Some(error))?;
            Ok(Some(claim))
        }
        Err(refused) => {
            write_tick_failure(
                &plan.home,
                &plan.repository_uuid,
                plan.uid,
                Some(&plan.generation),
                &format!("{error}; the tick then refused: {refused}"),
            )?;
            Ok(None)
        }
    }
}

impl Plan {
    fn from_runtime(
        repository: &Path,
        repository_uuid: &str,
        home: &Path,
        uid: u32,
        runtime: &RuntimePair,
    ) -> io::Result<Self> {
        crate::store::repository_identity::validate_uuid_v4(repository_uuid)
            .map_err(io::Error::other)?;
        if uid == 0 {
            return Err(invalid("GC sweep service requires a non-root user"));
        }
        let repository = absolute_directory(repository)?;
        let home = absolute_directory(home)?;
        let directory = home.join(SERVICE_DIRECTORY).join(repository_uuid);
        let receipt_path = directory.join("last-pass.json");
        let label = format!("com.aethyme.gc-sweep.{repository_uuid}");
        let unit_path = home.join(UNIT_DIRECTORY).join(format!("{label}.plist"));
        let mut plan = Self {
            schema: PLAN_SCHEMA.to_string(),
            repository_uuid: repository_uuid.to_string(),
            repository,
            home,
            uid,
            managed_root: runtime.managed_root.clone(),
            version_directory: runtime.version_directory.clone(),
            runtime_version: runtime.runtime_version.clone(),
            runtime_build_identity: runtime.runtime_build_identity.clone(),
            router: runtime.router.clone(),
            engine: runtime.engine.clone(),
            router_sha256: runtime.router_sha256.clone(),
            engine_sha256: runtime.engine_sha256.clone(),
            directory,
            receipt_path,
            label,
            unit_path,
            interval_seconds: SERVICE_INTERVAL_SECONDS,
            generation: String::new(),
            unit: String::new(),
            digest: String::new(),
        };
        plan.generation = generation(&plan)?;
        plan.unit = render_unit(&plan)?;
        plan.digest = digest(&serde_json::to_vec(&plan).map_err(io::Error::other)?);
        Ok(plan)
    }
}

fn generation(plan: &Plan) -> io::Result<String> {
    #[derive(Serialize)]
    struct Identity<'a> {
        schema: &'a str,
        repository_uuid: &'a str,
        repository: &'a Path,
        home: &'a Path,
        uid: u32,
        managed_root: &'a Path,
        version_directory: &'a Path,
        runtime_version: &'a str,
        runtime_build_identity: &'a str,
        router: &'a Path,
        engine: &'a Path,
        router_sha256: &'a str,
        engine_sha256: &'a str,
        directory: &'a Path,
        receipt_path: &'a Path,
        label: &'a str,
        unit_path: &'a Path,
        interval_seconds: u64,
    }
    let identity = Identity {
        schema: &plan.schema,
        repository_uuid: &plan.repository_uuid,
        repository: &plan.repository,
        home: &plan.home,
        uid: plan.uid,
        managed_root: &plan.managed_root,
        version_directory: &plan.version_directory,
        runtime_version: &plan.runtime_version,
        runtime_build_identity: &plan.runtime_build_identity,
        router: &plan.router,
        engine: &plan.engine,
        router_sha256: &plan.router_sha256,
        engine_sha256: &plan.engine_sha256,
        directory: &plan.directory,
        receipt_path: &plan.receipt_path,
        label: &plan.label,
        unit_path: &plan.unit_path,
        interval_seconds: plan.interval_seconds,
    };
    serde_json::to_vec(&identity)
        .map(|bytes| digest(&bytes))
        .map_err(io::Error::other)
}

fn render_unit(plan: &Plan) -> io::Result<String> {
    render_unit_with(plan, UnitTemplate::Current)
}

/// The unit templates an installed plan may carry. A unit is only ever
/// rewritten by a refresh, and a self-update refreshes from the process
/// being replaced, so the units on disk lag the running template: a
/// template change must keep the one it replaces here, or every installed
/// service stops verifying (0.8.253 added `PATH` without this, and every
/// tick, status and refresh then refused the units 0.8.251 had written).
#[derive(Clone, Copy, PartialEq, Eq)]
enum UnitTemplate {
    /// Sets `PATH` (0.8.252 and later).
    Current,
    /// No `PATH`: launchd's bare default (through 0.8.251).
    WithoutPath,
}

const UNIT_TEMPLATES: [UnitTemplate; 2] = [UnitTemplate::Current, UnitTemplate::WithoutPath];

/// Which known template rendered the plan's unit, if any.
fn unit_template(plan: &Plan) -> io::Result<Option<UnitTemplate>> {
    for template in UNIT_TEMPLATES {
        if render_unit_with(plan, template)? == plan.unit {
            return Ok(Some(template));
        }
    }
    Ok(None)
}

/// Whether the plan's unit was rendered by an earlier template: the plan
/// verifies, but a refresh should re-render it.
fn unit_template_outdated(plan: &Plan) -> bool {
    matches!(unit_template(plan), Ok(Some(template)) if template != UnitTemplate::Current)
}

fn render_unit_with(plan: &Plan, template: UnitTemplate) -> io::Result<String> {
    let path = match template {
        UnitTemplate::Current => format!("<key>PATH</key><string>{SERVICE_PATH}</string>"),
        UnitTemplate::WithoutPath => String::new(),
    };
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>{}</string>\n<key>ProgramArguments</key><array><string>{}</string><string>broker</string><string>gc</string><string>sweep</string><string>--json</string></array>\n<key>WorkingDirectory</key><string>{}</string>\n<key>EnvironmentVariables</key><dict><key>HOME</key><string>{}</string><key>{SERVICE_ENV_UUID}</key><string>{}</string><key>{SERVICE_ENV_GENERATION}</key><string>{}</string>{path}</dict>\n<key>StartInterval</key><integer>{SERVICE_INTERVAL_SECONDS}</integer>\n<key>RunAtLoad</key><false/>\n<key>StandardOutPath</key><string>/dev/null</string>\n<key>StandardErrorPath</key><string>/dev/null</string>\n</dict></plist>\n",
        xml(&plan.label)?,
        xml(text(&plan.router)?)?,
        xml(text(&plan.repository)?)?,
        xml(text(&plan.home)?)?,
        xml(&plan.repository_uuid)?,
        xml(&plan.generation)?,
    ))
}

pub(crate) fn runtime_pair(current_executable: &Path) -> io::Result<RuntimePair> {
    use std::os::unix::fs::MetadataExt as _;

    let current = executable(current_executable)?;
    let installation = crate::update::detect_installation(&current);
    if installation.method != crate::update::InstallationMethod::Installer {
        return Err(invalid(
            "scheduled GC requires an installer-managed immutable runtime pair",
        ));
    }
    let managed_root = installation
        .managed_root
        .ok_or_else(|| invalid("managed runtime has no installation root"))?;
    let router = executable(&installation.router_path)?;
    let engine = executable(
        installation
            .engine_path
            .as_deref()
            .ok_or_else(|| invalid("managed runtime has no paired engine binary"))?,
    )?;
    if router != current
        || router.file_name().and_then(|n| n.to_str()) != Some("aethyme")
        || engine.file_name().and_then(|n| n.to_str()) != Some("aethyme-engine-cli")
        || router.parent() != engine.parent()
    {
        return Err(invalid(
            "managed router and engine do not resolve to the running versioned pair",
        ));
    }
    let version_directory = router
        .parent()
        .ok_or_else(|| invalid("managed runtime has no version directory"))?
        .to_path_buf();
    let versions_directory = managed_root.join("versions");
    if version_directory.parent() != Some(versions_directory.as_path())
        || version_directory
            .file_name()
            .and_then(|name| name.to_str())
            .is_none_or(|name| !name.starts_with('v'))
    {
        return Err(invalid(
            "managed runtime is not in an immutable version directory",
        ));
    }
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    for path in [&managed_root, &versions_directory, &version_directory] {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_dir()
            || fs::canonicalize(path)? != *path
            || metadata.uid() != uid
            || metadata.mode() & 0o022 != 0
        {
            return Err(invalid(
                "managed runtime directory is not a private real directory",
            ));
        }
    }
    for path in [&router, &engine] {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file()
            || metadata.uid() != uid
            || metadata.nlink() != 1
            || metadata.mode() & 0o022 != 0
        {
            return Err(invalid(
                "managed runtime binary is not a protected unique file",
            ));
        }
    }

    let router_sha256 = binary_digest(&router)?;
    let engine_sha256 = binary_digest(&engine)?;
    let router_identity = version_identity(&router)?;
    let engine_identity = version_identity(&engine)?;
    if router_identity != engine_identity {
        return Err(invalid("managed router and engine build identities differ"));
    }
    // Re-hash after the bounded version probes so the recorded pair was stable
    // across both metadata and executable observations.
    if binary_digest(&router)? != router_sha256 || binary_digest(&engine)? != engine_sha256 {
        return Err(invalid("managed runtime pair changed during verification"));
    }
    let runtime_version = router_identity
        .split_whitespace()
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("managed runtime has no source version identity"))?
        .to_string();
    Ok(RuntimePair {
        managed_root,
        version_directory,
        runtime_version,
        runtime_build_identity: router_identity,
        router,
        engine,
        router_sha256,
        engine_sha256,
    })
}

fn version_identity(binary: &Path) -> io::Result<String> {
    use crate::bounded_output::{LimitedOutput, output_limited};
    use std::process::Command;

    let output = output_limited(
        Command::new(binary).arg("--version"),
        VERSION_PROBE_BUDGET,
        VERSION_PROBE_BYTES,
    )?;
    let LimitedOutput::Completed(output) = output else {
        return Err(invalid("managed runtime version probe exceeded its bound"));
    };
    if !output.status.success() {
        return Err(invalid("managed runtime version probe failed"));
    }
    let banner = String::from_utf8(output.stdout).map_err(io::Error::other)?;
    let first = banner
        .lines()
        .next()
        .ok_or_else(|| invalid("managed runtime returned an empty version banner"))?;
    let identity = crate::install_health::build_identity(first)
        .ok_or_else(|| invalid("managed runtime version banner has no build identity"))?;
    Ok(identity.to_string())
}

fn current_repository() -> io::Result<(PathBuf, String)> {
    let cwd = std::env::current_dir()?;
    let repo = crate::GitRepo::discover(&cwd).map_err(io::Error::other)?;
    let repository = repo.main_root().map_err(io::Error::other)?;
    let common = repo.git_common_dir().map_err(io::Error::other)?;
    let uuid = crate::store::repository_identity::read_repository_uuid_marker(&common)
        .map_err(io::Error::other)?
        .ok_or_else(|| invalid("repository has no initialized Aethyme UUID marker"))?;
    Ok((fs::canonicalize(repository)?, uuid))
}

pub(crate) fn service_plan() -> io::Result<Plan> {
    let (repository, uuid) = current_repository()?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("HOME is required for a per-user GC service"))?;
    let home = absolute_directory(&home)?;
    let current = std::env::current_exe()?;
    let runtime = runtime_pair(&current)?;
    Plan::from_runtime(
        &repository,
        &uuid,
        &home,
        // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
        unsafe { libc::geteuid() },
        &runtime,
    )
}

fn expected_directory(home: &Path, uuid: &str) -> PathBuf {
    home.join(SERVICE_DIRECTORY).join(uuid)
}

fn valid_hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn validate_plan(plan: &Plan, bytes: &[u8], home: &Path, uuid: &str, uid: u32) -> io::Result<()> {
    crate::store::repository_identity::validate_uuid_v4(uuid).map_err(io::Error::other)?;
    let directory = expected_directory(home, uuid);
    let versions_directory = plan.managed_root.join("versions");
    let label = format!("com.aethyme.gc-sweep.{uuid}");
    if plan.schema != PLAN_SCHEMA
        || plan.repository_uuid != uuid
        || plan.home != home
        || plan.uid != uid
        || plan.directory != directory
        || plan.receipt_path != directory.join("last-pass.json")
        || plan.label != label
        || plan.unit_path != home.join(UNIT_DIRECTORY).join(format!("{label}.plist"))
        || plan.interval_seconds != SERVICE_INTERVAL_SECONDS
        || !valid_hex_digest(&plan.generation)
        || !valid_hex_digest(&plan.digest)
        || !valid_hex_digest(&plan.router_sha256)
        || !valid_hex_digest(&plan.engine_sha256)
        || plan.router.file_name().and_then(|name| name.to_str()) != Some("aethyme")
        || plan.engine.file_name().and_then(|name| name.to_str()) != Some("aethyme-engine-cli")
        || plan.router.parent() != Some(plan.version_directory.as_path())
        || plan.engine.parent() != Some(plan.version_directory.as_path())
        || plan.version_directory.parent() != Some(versions_directory.as_path())
        || plan.runtime_build_identity.split_whitespace().next()
            != Some(plan.runtime_version.as_str())
    {
        return Err(invalid(
            "installed GC service plan does not match its repository namespace",
        ));
    }
    if !plan.repository.is_absolute()
        || plan.repository.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Err(invalid(
            "installed GC service repository path is not canonical",
        ));
    }
    if generation(plan)? != plan.generation || unit_template(plan)?.is_none() {
        return Err(invalid("installed GC service generation or unit changed"));
    }
    let mut unsigned = plan.clone();
    unsigned.digest.clear();
    if digest(&serde_json::to_vec(&unsigned).map_err(io::Error::other)?) != plan.digest
        || serde_json::to_vec(plan).map_err(io::Error::other)? != bytes
    {
        return Err(invalid(
            "installed GC service plan digest or encoding changed",
        ));
    }
    Ok(())
}

fn load(home: &Path, uuid: &str) -> io::Result<(Plan, Vec<u8>)> {
    let home = absolute_directory(home)?;
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return Err(invalid("GC sweep service requires a non-root user"));
    }
    let directory = expected_directory(&home, uuid);
    crate::pr_watch_service_install::lifecycle::check_directories(&home, &directory, uid, true)?;
    let bytes = crate::pr_watch_service_install::lifecycle::checked_file(
        &directory.join("plan.json"),
        uid,
    )?;
    let plan: Plan = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    validate_plan(&plan, &bytes, &home, uuid, uid)?;
    crate::pr_watch_service_install::lifecycle::check_directories(
        &home,
        &home.join(UNIT_DIRECTORY),
        uid,
        false,
    )?;
    let unit = crate::pr_watch_service_install::lifecycle::checked_file(&plan.unit_path, uid)?;
    if unit != plan.unit.as_bytes() {
        return Err(invalid("installed GC service unit changed"));
    }
    Ok((plan, bytes))
}

fn verify_runtime(plan: &Plan) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;

    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    let runtime = RuntimePair {
        managed_root: plan.managed_root.clone(),
        version_directory: plan.version_directory.clone(),
        runtime_version: plan.runtime_version.clone(),
        runtime_build_identity: plan.runtime_build_identity.clone(),
        router: plan.router.clone(),
        engine: plan.engine.clone(),
        router_sha256: plan.router_sha256.clone(),
        engine_sha256: plan.engine_sha256.clone(),
    };
    let fresh = runtime_pair(&plan.router)?;
    if fresh != runtime {
        return Err(invalid(
            "installed GC service runtime pair is stale or changed",
        ));
    }
    if fs::canonicalize(&plan.router)? != plan.router
        || fs::canonicalize(&plan.engine)? != plan.engine
    {
        return Err(invalid("installed GC runtime path is no longer canonical"));
    }
    for path in [&plan.router, &plan.engine] {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() || metadata.uid() != uid || metadata.nlink() != 1 {
            return Err(invalid(
                "installed GC runtime binary identity is not protected",
            ));
        }
    }
    Ok(())
}

pub(crate) fn install(plan: &Plan, confirmation: &str) -> io::Result<Vec<PathBuf>> {
    if confirmation != plan.digest {
        return Err(invalid("GC service install requires the exact plan digest"));
    }
    let fresh = service_plan()?;
    let installed_bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    if !matches_fresh_generation(&fresh, &installed_bytes)? {
        return Err(invalid(
            "GC service plan changed; recompute and review it before installation",
        ));
    }
    #[cfg(target_os = "macos")]
    let state = crate::scheduled_service::launchd::label_state;
    #[cfg(not(target_os = "macos"))]
    let state = |_: u32, _: &str| {
        Ok::<_, io::Error>(crate::scheduled_service::launchd::LabelState::Unknown)
    };
    install_replacing_dead_record(plan, state).map(|(created, _)| created)
}

#[cfg(test)]
fn install_exact_plan_files(plan: &Plan) -> io::Result<Vec<PathBuf>> {
    let bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    let files = [("plan.json", bytes.as_slice())];
    crate::pr_watch_service_install::install_exact_files(
        &plan.home,
        &plan.directory,
        &plan.unit_path,
        plan.uid,
        &files,
        plan.unit.as_bytes(),
    )
}

fn matches_fresh_generation(fresh: &Plan, installed_bytes: &[u8]) -> io::Result<bool> {
    Ok(serde_json::to_vec(fresh).map_err(io::Error::other)? == installed_bytes)
}

fn now_unix_ms() -> io::Result<u64> {
    let value = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    Ok(u64::try_from(value).unwrap_or(u64::MAX))
}

fn read_receipt_bytes(path: &Path, uid: u32) -> io::Result<Option<Vec<u8>>> {
    use std::os::unix::fs::MetadataExt as _;
    let Some((bytes, metadata)) = crate::pr_watch_service_install::existing(path, uid)? else {
        return Ok(None);
    };
    if metadata.nlink() != 1 || bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service receipt is linked or exceeds its read budget",
        ));
    }
    Ok(Some(bytes))
}

fn read_control(plan: &Plan) -> io::Result<Option<ControlReceipt>> {
    let path = plan.directory.join("control.json");
    let uid = plan.uid;
    let Some(bytes) = read_receipt_bytes(&path, uid)? else {
        return Ok(None);
    };
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service control receipt exceeds its read budget",
        ));
    }
    let receipt: ControlReceipt = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if receipt.schema != CONTROL_SCHEMA
        || receipt.plan_digest != plan.digest
        || receipt.generation != plan.generation
    {
        return Err(invalid(
            "GC service control receipt belongs to another generation",
        ));
    }
    Ok(Some(receipt))
}

fn write_control(plan: &Plan, receipt: &ControlReceipt) -> io::Result<()> {
    let bytes = serde_json::to_vec(receipt).map_err(io::Error::other)?;
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service control receipt exceeds its write budget",
        ));
    }
    let target = plan.directory.join("control.json");
    let _previous_control = read_control(plan)?;
    crate::atomic_file::with_synced_temporary(&target, &bytes, |temporary| {
        fs::rename(temporary, &target)
    })?;
    fs::File::open(&plan.directory)?.sync_all()
}

fn read_last_pass(plan: &Plan) -> io::Result<Option<LastPassReceipt>> {
    let uid = plan.uid;
    let Some(bytes) = read_receipt_bytes(&plan.receipt_path, uid)? else {
        return Ok(None);
    };
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service last-pass receipt exceeds its read budget",
        ));
    }
    let receipt: LastPassReceipt = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if receipt.schema != RECEIPT_SCHEMA || receipt.repository_uuid != plan.repository_uuid {
        return Err(invalid(
            "GC service last-pass receipt belongs to another service",
        ));
    }
    // Another generation's pass is no pass of this one: reading it as an
    // error would fail `status` and every later receipt write until a hand
    // refresh. The next pass overwrites it.
    if receipt.generation != plan.generation {
        crate::phase_telemetry::add("gc_service_foreign_generation_receipt", Duration::ZERO);
        return Ok(None);
    }
    Ok(Some(receipt))
}

fn bounded_error(error: &str) -> String {
    error
        .chars()
        .filter(|character| !character.is_control())
        .take(256)
        .collect()
}

fn write_last_pass(
    plan: &Plan,
    started_at_unix_ms: u64,
    report: Option<&crate::ArtifactSweepReport>,
    error: Option<&str>,
) -> io::Result<()> {
    // Parse and bind any previous receipt before replacing it.
    let previous_pass = read_last_pass(plan)?;
    let finished_at_unix_ms = now_unix_ms()?;
    let previous_trash = previous_pass.as_ref().and_then(|previous| previous.trash);
    let drain = report
        .and_then(|report| trash_drain_since(previous_trash.as_ref(), &report.checkout_trash));
    // A failed pass neither extends nor resets the run of empty passes.
    let reclaimed = report.map(|report| pass_reclaimed(report, drain));
    let (passes_without_reclaim, unreclaimed_since_unix_ms) = match (reclaimed, &previous_pass) {
        (Some(true), _) => (0, None),
        (Some(false), Some(previous)) if previous.passes_without_reclaim > 0 => (
            previous.passes_without_reclaim.saturating_add(1),
            previous
                .unreclaimed_since_unix_ms
                .or(Some(started_at_unix_ms)),
        ),
        (Some(false), _) => (1, Some(started_at_unix_ms)),
        (None, Some(previous)) => (
            previous.passes_without_reclaim,
            previous.unreclaimed_since_unix_ms,
        ),
        (None, None) => (0, None),
    };
    let receipt = LastPassReceipt {
        schema: RECEIPT_SCHEMA.to_string(),
        repository_uuid: plan.repository_uuid.clone(),
        generation: plan.generation.clone(),
        started_at_unix_ms,
        finished_at_unix_ms,
        outcome: match (report, error) {
            (_, Some(_)) => "error".to_string(),
            (Some(report), None) if report.complete => "sweep_complete".to_string(),
            (Some(_), None) => "sweep_paused".to_string(),
            _ => "unknown".to_string(),
        },
        directories_reclaimed: report.map(|report| report.directories_reclaimed),
        budget_ms: report.map(|report| report.budget_ms),
        disk_pressured: report.map(|report| report.disk_pressured),
        legacy_unscoped_state: report.map(|report| match report.legacy_unscoped_state {
            crate::ArtifactSweepLegacyUnscopedState::Clear => "clear".to_string(),
            crate::ArtifactSweepLegacyUnscopedState::UnknownPending => {
                "unknown_pending".to_string()
            }
        }),
        error: error.map(bounded_error),
        artifact_lane: report.map(|report| report.artifact_lane.as_str().to_string()),
        entries_reclaimed: report.map(|report| report.entries_reclaimed),
        bytes_reclaimed: report.map(|report| {
            report
                .observed_logical_file_bytes
                .saturating_add(report.preparation_cache_bytes_reclaimed)
        }),
        checkouts_removed: report
            .and_then(|report| report.auto_cleanup.as_ref())
            .map(|cleanup| cleanup.removed.len()),
        checkouts_kept: report
            .and_then(|report| report.auto_cleanup.as_ref())
            .map(|cleanup| cleanup.kept.len()),
        // A failed pass keeps the last observation, so the next pass still
        // measures the deleter against it.
        trash: report
            .map(|report| report.checkout_trash)
            .or(previous_trash),
        trash_entries_drained: drain.map(|drain| drain.entries),
        trash_entries_held_back: drain.map(|drain| drain.held_back),
        reclaimed_nothing_because: report
            .filter(|report| !pass_reclaimed(report, drain))
            .and_then(|report| reclaimed_nothing_because(report, drain))
            .map(str::to_string),
        passes_without_reclaim,
        unreclaimed_since_unix_ms,
    };
    let bytes = serde_json::to_vec(&receipt).map_err(io::Error::other)?;
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service last-pass receipt exceeds its write budget",
        ));
    }
    crate::atomic_file::with_synced_temporary(&plan.receipt_path, &bytes, |temporary| {
        fs::rename(temporary, &plan.receipt_path)
    })?;
    fs::File::open(&plan.directory)?.sync_all()
}

#[cfg(target_os = "macos")]
pub(crate) fn managed_tick_requested() -> bool {
    std::env::var_os(SERVICE_ENV_UUID).is_some()
        || std::env::var_os(SERVICE_ENV_GENERATION).is_some()
}

#[cfg(target_os = "macos")]
pub(crate) fn preflight_managed_tick(snapshot: &crate::Broker) -> io::Result<Option<ManagedTick>> {
    if !managed_tick_requested() {
        return Ok(None);
    }
    let uuid = std::env::var(SERVICE_ENV_UUID)
        .map_err(|_| invalid("managed GC tick is missing its repository UUID"))?;
    let generation = std::env::var(SERVICE_ENV_GENERATION)
        .map_err(|_| invalid("managed GC tick is missing its service generation"))?;
    if !valid_hex_digest(&generation) {
        return Err(invalid("managed GC tick generation marker is invalid"));
    }
    let repository = fs::canonicalize(snapshot.main_root_path())?;
    let common = snapshot
        .repo_handle()
        .git_common_dir()
        .map_err(io::Error::other)?;
    let actual_uuid = crate::store::repository_identity::read_repository_uuid_marker(&common)
        .map_err(io::Error::other)?
        .ok_or_else(|| invalid("managed GC repository UUID marker is missing"))?;
    if actual_uuid != uuid {
        return Err(invalid(
            "managed GC tick repository UUID does not match this checkout",
        ));
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("managed GC tick has no HOME"))?;
    let home = absolute_directory(&home)?;
    let (plan, bytes) = load(&home, &uuid)?;
    if plan.repository != repository || plan.generation != generation {
        return Err(invalid(
            "managed GC tick repository or generation does not match its plan",
        ));
    }
    let current = executable(&std::env::current_exe()?)?;
    if current != plan.router {
        return Err(invalid(
            "managed GC tick is not running from the pinned router binary",
        ));
    }
    verify_runtime(&plan)?;
    let claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(&home, &uuid)?.1 != bytes {
        return Err(invalid("managed GC service plan changed during preflight"));
    }
    verify_runtime(&plan)?;
    Ok(Some(ManagedTick {
        plan,
        bytes,
        started_at_unix_ms: now_unix_ms()?,
        _claim: Some(claim),
    }))
}

#[cfg(target_os = "macos")]
pub(crate) fn record_managed_tick(
    tick: &ManagedTick,
    report: Option<&crate::ArtifactSweepReport>,
    error: Option<&str>,
) -> io::Result<()> {
    write_last_pass(&tick.plan, tick.started_at_unix_ms, report, error)
}

#[cfg(target_os = "macos")]
fn launchctl(args: &[String]) -> io::Result<crate::scheduled_service::launchd::Observation> {
    crate::scheduled_service::launchd::launchctl(args)
}

#[cfg(target_os = "macos")]
pub(crate) fn control(
    home: &Path,
    uuid: &str,
    action: &str,
    confirmation: Option<&str>,
) -> io::Result<Value> {
    if action == "status"
        && let Ok((repository, marker_uuid)) = current_repository()
        && let Ok(running) = std::env::current_exe()
        && automatic_refresh_proof(home, uuid, &marker_uuid, &repository, &running).is_ok()
    {
        let refreshed = refresh_current(home, uuid);
        // A refresh that stopped part-way leaves no loadable plan: report
        // the refresh itself rather than failing the status call.
        let mut status =
            control_with(home, uuid, "status", None, launchctl).unwrap_or_else(|error| {
                json!({
                    "schema": CONTROL_SCHEMA,
                    "action": "status",
                    "installation_state": "unreadable_after_refresh",
                    "error": bounded_error(&error.to_string()),
                    "next_action": REFRESH_COMMAND,
                    "delivery_proven": false
                })
            });
        if let Some(object) = status.as_object_mut() {
            object.insert(
                "automatic_refresh".into(),
                serde_json::to_value(&refreshed).map_err(io::Error::other)?,
            );
        }
        return Ok(status);
    }
    if action == "status"
        && let Ok((repository, marker_uuid)) = current_repository()
    {
        let retry = retry_unconfirmed_load_with(
            home,
            uuid,
            &marker_uuid,
            &repository,
            crate::scheduled_service::launchd::label_state,
            launchctl,
        )
        .unwrap_or_else(|error| {
            Some(json!({"retried": false, "error": bounded_error(&error.to_string())}))
        });
        if let Some(retry) = retry {
            let mut status = control_with(home, uuid, "status", None, launchctl)?;
            if let Some(object) = status.as_object_mut() {
                object.insert("load_retry".into(), retry);
            }
            return Ok(status);
        }
    }
    if matches!(action, "status" | "uninstall")
        && let Some(result) = control_dead_record(
            home,
            uuid,
            action,
            confirmation,
            crate::scheduled_service::launchd::label_state,
        )?
    {
        return Ok(result);
    }
    control_with(home, uuid, action, confirmation, launchctl)
}

fn control_with(
    home: &Path,
    uuid: &str,
    action: &str,
    confirmation: Option<&str>,
    mut run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> io::Result<Value> {
    use crate::scheduled_service::launchd::Observation;

    if !matches!(action, "status" | "activate" | "deactivate" | "uninstall") {
        return Err(invalid("unknown GC service control"));
    }
    let (plan, bytes) = load(home, uuid)?;
    if action != "status" && confirmation != Some(plan.digest.as_str()) {
        return Err(invalid(
            "GC service state change requires the exact installed plan digest",
        ));
    }
    if action == "uninstall" {
        return uninstall_loaded(&plan, &bytes);
    }
    if action == "status" {
        let observation = run(&["print".into(), format!("gui/{}/{}", plan.uid, plan.label)])?;
        let runtime_state = verify_runtime(&plan)
            .map(|()| "verified")
            .unwrap_or("stale_or_unavailable");
        let control = read_control(&plan)?;
        let last_pass = read_last_pass(&plan)?;
        let last_error = read_bounded_json(&plan.directory.join("last-error.json"), plan.uid);
        let last_refresh = read_bounded_json(&plan.directory.join("last-refresh.json"), plan.uid);
        let binding = runtime_binding(&plan.router, &plan.managed_root);
        let (last_error_at, last_pass_at) = tick_timestamps(&plan.directory, plan.uid);
        let now = now_unix_ms()?;
        let tick = unanswered_tick(&plan.directory, plan.uid, now, tick_process)
            .map(|tick| tick.describe(now));
        // Until the service runs a verified current pair again, say how.
        let refresh_needed = runtime_state != "verified"
            || binding.needs_refresh()
            || tick_refusing(last_error_at, last_pass_at);
        let next_action = status_next_action(
            refresh_needed,
            observation == Observation::Refused,
            || last_acknowledged_scheduler_state(&plan),
            &plan.digest,
        );
        return Ok(json!({
            "schema": CONTROL_SCHEMA,
            "action": "status",
            "plan_digest": plan.digest,
            "generation": plan.generation,
            "scheduler_state": if observation == Observation::Success { "loaded" } else { "unknown" },
            "scheduler_observation": observation_name(&observation),
            "runtime_state": runtime_state,
            "runtime_binding": binding.as_str(),
            "tick_started": read_bounded_json(&plan.directory.join(TICK_STARTED_RECEIPT), plan.uid),
            "unanswered_tick": tick,
            "control": control,
            "last_pass": last_pass,
            "last_error": last_error,
            "last_refresh": last_refresh,
            "next_action": next_action,
            "delivery_proven": false
        }));
    }

    let _claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(home, uuid)?.1 != bytes {
        return Err(invalid(
            "GC service installation changed while claiming control",
        ));
    }
    if action == "activate" {
        let fresh = service_plan()?;
        if !matches_fresh_generation(&fresh, &bytes)? {
            return Err(invalid(
                "GC runtime generation is obsolete; deactivate and uninstall, then review a new plan",
            ));
        }
        verify_runtime(&plan)?;
    }
    let attempt = ControlReceipt {
        schema: CONTROL_SCHEMA.to_string(),
        plan_digest: plan.digest.clone(),
        generation: plan.generation.clone(),
        action: action.to_string(),
        scheduler_state: "unknown".to_string(),
        operation_result: "attempting".to_string(),
        observed_at_unix_ms: now_unix_ms()?,
    };
    write_control(&plan, &attempt)?;
    let target = format!("gui/{}/{}", plan.uid, plan.label);
    let args = if action == "activate" {
        vec![
            "bootstrap".to_string(),
            format!("gui/{}", plan.uid),
            plan.unit_path.to_string_lossy().into_owned(),
        ]
    } else {
        vec!["bootout".to_string(), target]
    };
    let observation = run(&args)?;
    let (scheduler_state, operation_result) = match (action, observation) {
        ("activate", Observation::Success) => ("loaded", "acknowledged"),
        ("deactivate", Observation::Success) => ("unloaded", "acknowledged"),
        (_, Observation::Refused) => ("unknown", "refused"),
        (_, Observation::Unknown) => ("unknown", "unknown"),
        _ => ("unknown", "unknown"),
    };
    let receipt = ControlReceipt {
        schema: CONTROL_SCHEMA.to_string(),
        plan_digest: plan.digest.clone(),
        generation: plan.generation.clone(),
        action: action.to_string(),
        scheduler_state: scheduler_state.to_string(),
        operation_result: operation_result.to_string(),
        observed_at_unix_ms: now_unix_ms()?,
    };
    write_control(&plan, &receipt)?;
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": action,
        "plan_digest": plan.digest,
        "generation": plan.generation,
        "scheduler_state": scheduler_state,
        "operation_result": operation_result,
        "delivery_proven": false
    }))
}

fn observation_name(observation: &crate::scheduled_service::launchd::Observation) -> &'static str {
    use crate::scheduled_service::launchd::Observation;
    match observation {
        Observation::Success => "success",
        Observation::Refused => "refused",
        Observation::Unknown => "unknown",
    }
}

fn uninstall_loaded(plan: &Plan, bytes: &[u8]) -> io::Result<Value> {
    let _claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(&plan.home, &plan.repository_uuid)?.1 != bytes {
        return Err(invalid(
            "GC service installation changed while claiming uninstall",
        ));
    }
    let control = read_control(plan)?.ok_or_else(|| {
        invalid("GC service uninstall requires a successful deactivate operation first")
    })?;
    if control.action != "deactivate"
        || control.scheduler_state != "unloaded"
        || control.operation_result != "acknowledged"
    {
        return Err(invalid(
            "GC service uninstall requires proof of successful deactivation",
        ));
    }
    let _previous_pass = read_last_pass(plan)?;
    let _previous_control = read_control(plan)?;
    let files = [
        plan.unit_path.clone(),
        plan.directory.join("plan.json"),
        plan.receipt_path.clone(),
        plan.directory.join("control.json"),
    ];
    for path in &files {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => fs::remove_file(path)?,
            Ok(_) => return Err(invalid("GC service uninstall found a non-file owned path")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        if let Some(parent) = path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
    }
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": "uninstall",
        "plan_digest": plan.digest,
        "generation": plan.generation,
        "scheduler_state": "unloaded",
        "installed_files_removed": true,
        "delivery_proven": false
    }))
}

/// Archived installation records kept beside a service, newest first.
const RECORD_ARCHIVES_KEPT: usize = 5;
/// Where replaced or removed installation records go, inside the service
/// directory (never under `LaunchAgents`, where launchd would load a unit).
const RECORD_ARCHIVE_DIRECTORY: &str = "archive";

/// What is recorded for this repository's service, read without requiring
/// the unit file or a valid current plan: enough to tell whether the record
/// is dead. Every field comes from the repository's own namespace.
#[derive(Debug, Clone)]
pub(crate) struct InstallationRecord {
    pub(crate) directory: PathBuf,
    pub(crate) unit_path: PathBuf,
    pub(crate) label: String,
    pub(crate) uid: u32,
    pub(crate) plan_bytes: Option<Vec<u8>>,
    pub(crate) plan_digest: Option<String>,
    pub(crate) runtime_version: Option<String>,
    pub(crate) router: Option<PathBuf>,
    /// The recorded installation root, whose `current` selector says
    /// whether the recorded runtime is still the selected one.
    pub(crate) managed_root: Option<PathBuf>,
    pub(crate) unit_present: bool,
    /// SHA-256 of the unit file when it is a readable private owned file:
    /// what `uninstall` takes as confirmation when no plan is recorded.
    pub(crate) unit_digest: Option<String>,
}

impl InstallationRecord {
    /// Whether anything is recorded at all.
    fn exists(&self) -> bool {
        self.plan_bytes.is_some() || self.unit_present
    }

    fn runtime_present(&self) -> Option<bool> {
        self.router.as_ref().map(|router| router.exists())
    }

    /// Why this record can be replaced or removed without touching a live
    /// service: launchd must answer that the label is not loaded (an unknown
    /// answer proves nothing), and either the unit file is gone or the
    /// recorded runtime binary it would run is gone.
    pub(crate) fn dead_reason(
        &self,
        label: crate::scheduled_service::launchd::LabelState,
    ) -> Option<&'static str> {
        if label != crate::scheduled_service::launchd::LabelState::NotLoaded {
            return None;
        }
        if !self.unit_present {
            return Some("unit_file_missing_and_label_not_loaded");
        }
        if self.plan_bytes.is_none() {
            return Some("plan_missing_and_label_not_loaded");
        }
        if self.runtime_present() == Some(false) {
            return Some("recorded_runtime_missing_and_label_not_loaded");
        }
        None
    }

    /// The digest `uninstall` must be confirmed with: the recorded plan's,
    /// or the unit file's when no plan is recorded.
    fn confirmation_digest(&self) -> Option<&str> {
        if self.plan_bytes.is_some() {
            self.plan_digest.as_deref()
        } else {
            self.unit_digest.as_deref()
        }
    }

    fn describe(&self, label: crate::scheduled_service::launchd::LabelState) -> Value {
        json!({
            "recorded_plan_digest": self.plan_digest,
            "recorded_runtime_version": self.runtime_version,
            "recorded_runtime_present": self.runtime_present(),
            "plan_file": if self.plan_bytes.is_some() { "present" } else { "missing" },
            "unit_file": if self.unit_present { "present" } else { "missing" },
            "recorded_unit_digest": self.unit_digest,
            "scheduler_state": label_state_name(label),
            "replaceable": self.dead_reason(label).is_some(),
            "replaceable_because": self.dead_reason(label),
        })
    }
}

fn label_state_name(label: crate::scheduled_service::launchd::LabelState) -> &'static str {
    use crate::scheduled_service::launchd::LabelState;
    match label {
        LabelState::Loaded => "loaded",
        LabelState::NotLoaded => "not_loaded",
        LabelState::Unknown => "unknown",
    }
}

/// Read what is recorded under this repository's service namespace.
pub(crate) fn read_record(home: &Path, uuid: &str, uid: u32) -> io::Result<InstallationRecord> {
    let directory = expected_directory(home, uuid);
    let label = format!("com.aethyme.gc-sweep.{uuid}");
    let unit_path = home.join(UNIT_DIRECTORY).join(format!("{label}.plist"));
    let plan_bytes = match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.is_dir() => {
            crate::pr_watch_service_install::existing(&directory.join("plan.json"), uid)?
                .map(|(bytes, _)| bytes)
        }
        Ok(_) => return Err(invalid("GC service directory is not a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let recorded: Option<Value> = plan_bytes
        .as_deref()
        .and_then(|bytes| serde_json::from_slice(bytes).ok());
    let field = |name: &str| {
        recorded
            .as_ref()
            .and_then(|value| value.get(name))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let unit_present = match fs::symlink_metadata(&unit_path) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let unit_digest = if unit_present {
        crate::pr_watch_service_install::existing(&unit_path, uid)
            .ok()
            .flatten()
            .map(|(bytes, _)| digest(&bytes))
    } else {
        None
    };
    Ok(InstallationRecord {
        directory,
        unit_path,
        label,
        uid,
        plan_digest: field("digest"),
        runtime_version: field("runtime_version"),
        router: field("router").map(PathBuf::from),
        managed_root: field("managed_root").map(PathBuf::from),
        plan_bytes,
        unit_present,
        unit_digest,
    })
}

/// Move a dead record's files (its unit when present, then its plan and
/// receipts) into `archive/<ms>/` inside the service directory, keeping the
/// newest [`RECORD_ARCHIVES_KEPT`] archives. Moves only; nothing of the
/// record is deleted here. The caller holds the directory's installer claim.
///
/// The unit goes first: a crash part-way leaves a plan without its unit,
/// which `status`, `install` and `uninstall` already treat as a stale record,
/// rather than a unit without its plan.
fn archive_record(record: &InstallationRecord) -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt as _;
    let _span = crate::phase_telemetry::span("gc_service_record_archive");
    let archives = record.directory.join(RECORD_ARCHIVE_DIRECTORY);
    match fs::DirBuilder::new().mode(0o700).create(&archives) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if !fs::symlink_metadata(&archives)?.is_dir() {
        return Err(invalid("GC service archive path is not a directory"));
    }
    if record.unit_present && !fs::symlink_metadata(&record.unit_path)?.is_file() {
        return Err(invalid("GC service unit path is not a file"));
    }
    let mut stamp = now_unix_ms()?;
    let target = loop {
        let candidate = archives.join(stamp.to_string());
        match fs::DirBuilder::new().mode(0o700).create(&candidate) {
            Ok(()) => break candidate,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => stamp += 1,
            Err(error) => return Err(error),
        }
    };
    if record.unit_present {
        move_file(&record.unit_path, &target.join("unit.plist"))?;
        if let Some(parent) = record.unit_path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
    }
    for name in [
        "plan.json",
        "control.json",
        "last-pass.json",
        "last-error.json",
        TICK_STARTED_RECEIPT,
    ] {
        let source = record.directory.join(name);
        match fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.is_file() => {
                fs::rename(&source, target.join(name))?;
            }
            Ok(_) => return Err(invalid("GC service record holds a non-file path")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    fs::File::open(&target)?.sync_all()?;
    fs::File::open(&record.directory)?.sync_all()?;
    prune_archives(&archives);
    crate::phase_telemetry::add("gc_service_record_archived", Duration::ZERO);
    Ok(target)
}

/// Keep the newest [`RECORD_ARCHIVES_KEPT`] archives; only numeric names are
/// archives, anything else is left alone.
fn prune_archives(archives: &Path) {
    let Ok(entries) = fs::read_dir(archives) else {
        return;
    };
    let mut kept: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let stamp = entry.file_name().to_str()?.parse::<u64>().ok()?;
            Some((stamp, entry.path()))
        })
        .collect();
    kept.sort_by_key(|(stamp, _)| std::cmp::Reverse(*stamp));
    for (_, old) in kept.into_iter().skip(RECORD_ARCHIVES_KEPT) {
        crate::warn_unrecorded(
            "prune an old GC service record archive",
            fs::remove_dir_all(old),
        );
    }
}

/// Move one owned file. `LaunchAgents` and the service directory can sit on
/// different volumes, where a rename fails with `EXDEV`: then copy, sync and
/// only then remove the source.
fn move_file(source: &Path, destination: &Path) -> io::Result<()> {
    move_file_with(source, destination, |from, to| fs::rename(from, to))
}

fn move_file_with(
    source: &Path,
    destination: &Path,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    match rename(source, destination) {
        Ok(()) => return Ok(()),
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {}
        Err(error) => return Err(error),
    }
    let mut from = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(source)?;
    if !from.metadata()?.is_file() {
        return Err(invalid("GC service record holds a non-file path"));
    }
    let mut to = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)?;
    io::copy(&mut from, &mut to)?;
    to.sync_all()?;
    if let Some(parent) = destination.parent() {
        fs::File::open(parent)?.sync_all()?;
    }
    fs::remove_file(source)
}

/// Install `plan`, first archiving a different recorded installation when
/// it is provably dead; a live or undecidable one keeps the refusal.
fn install_replacing_dead_record(
    plan: &Plan,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
) -> io::Result<(Vec<PathBuf>, Option<PathBuf>)> {
    let new_bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    // Decide under the installer claim, so a concurrent install cannot
    // judge this record dead and archive what this one just published.
    let claim = crate::pr_watch_service_install::claim_service_directory(
        &plan.home,
        &plan.directory,
        plan.uid,
    )?;
    let record = read_record(&plan.home, &plan.repository_uuid, plan.uid)?;
    let differs = record
        .plan_bytes
        .as_deref()
        .is_some_and(|bytes| bytes != new_bytes)
        || (record.unit_present
            && fs::read(&record.unit_path).ok().as_deref() != Some(plan.unit.as_bytes()));
    let archived = if record.exists() && differs {
        let state = label_state(record.uid, &record.label)?;
        match record.dead_reason(state) {
            Some(_) => Some(archive_record(&record)?),
            None => {
                return Err(invalid(match state {
                    crate::scheduled_service::launchd::LabelState::Loaded => {
                        "a different GC service is loaded; deactivate and uninstall it before installing a new plan"
                    }
                    crate::scheduled_service::launchd::LabelState::Unknown => {
                        "a different GC service installation is recorded and launchd could not say whether it is loaded; refusing to replace it"
                    }
                    crate::scheduled_service::launchd::LabelState::NotLoaded => {
                        "a different GC service installation is recorded with its unit and runtime in place; uninstall it before installing a new plan"
                    }
                }));
            }
        }
    } else {
        None
    };
    let bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    let created = crate::pr_watch_service_install::install_exact_files_claimed(
        &plan.home,
        &plan.directory,
        &plan.unit_path,
        plan.uid,
        &[("plan.json", bytes.as_slice())],
        plan.unit.as_bytes(),
        &claim,
    )?;
    Ok((created, archived))
}

/// `service status` and `uninstall` for a record whose unit file is gone:
/// report it, or finish removing it when it is provably dead.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn control_dead_record(
    home: &Path,
    uuid: &str,
    action: &str,
    confirmation: Option<&str>,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
) -> io::Result<Option<Value>> {
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    let record = read_record(home, uuid, uid)?;
    if !record.exists() {
        // A refresh that could not restore the record leaves it archived.
        return Ok(
            (action == "status")
                .then(|| interrupted_refresh_archive(&record.directory, uid))
                .flatten()
                .map(|archive| {
                    json!({
                        "schema": CONTROL_SCHEMA,
                        "action": "status",
                        "installation_state": "refresh_interrupted",
                        "archived_record": archive,
                        "last_refresh": read_bounded_json(&record.directory.join("last-refresh.json"), uid),
                        "next_action": REFRESH_COMMAND,
                        "delivery_proven": false
                    })
                }),
        );
    }
    if record.unit_present && record.plan_bytes.is_some() {
        return Ok(None);
    }
    if action == "uninstall" {
        return uninstall_dead_record(home, uuid, uid, confirmation, label_state).map(Some);
    }
    let state = label_state(uid, &record.label)?;
    match action {
        "status" => Ok(Some(json!({
            "schema": CONTROL_SCHEMA,
            "action": "status",
            "installation_state": "stale_record",
            "plan_digest": record.plan_digest,
            "record": record.describe(state),
            "delivery_proven": false
        }))),
        _ => Ok(None),
    }
}

/// Finish removing a record that has its plan or its unit but not both,
/// deciding under the installer claim on a record read under it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn uninstall_dead_record(
    home: &Path,
    uuid: &str,
    uid: u32,
    confirmation: Option<&str>,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
) -> io::Result<Value> {
    let directory = expected_directory(home, uuid);
    let _claim = crate::pr_watch_service_install::claim_service_directory(home, &directory, uid)?;
    let record = read_record(home, uuid, uid)?;
    if !record.exists() || (record.unit_present && record.plan_bytes.is_some()) {
        return Err(invalid(
            "GC service record changed while claiming uninstall; run status again",
        ));
    }
    if confirmation.is_none() || confirmation != record.confirmation_digest() {
        return Err(invalid(
            "GC service uninstall requires the exact recorded plan digest (or, with no plan, the unit file's digest)",
        ));
    }
    let state = label_state(uid, &record.label)?;
    if record.dead_reason(state).is_none() {
        return Err(invalid(
            "GC service record is incomplete but launchd did not confirm the label is unloaded; refusing to remove it",
        ));
    }
    let archive = archive_record(&record)?;
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": "uninstall",
        "plan_digest": record.plan_digest,
        "scheduler_state": "not_loaded",
        "installed_files_removed": true,
        "stale_record_archived_to": archive,
        "delivery_proven": false
    }))
}

/// What `service plan` reports about an existing installation record.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn existing_installation_for(plan: &Plan) -> io::Result<Option<Value>> {
    #[cfg(target_os = "macos")]
    let state = crate::scheduled_service::launchd::label_state;
    #[cfg(not(target_os = "macos"))]
    let state = |_: u32, _: &str| {
        Ok::<_, io::Error>(crate::scheduled_service::launchd::LabelState::Unknown)
    };
    existing_installation_with(plan, state)
}

fn existing_installation_with(
    plan: &Plan,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
) -> io::Result<Option<Value>> {
    let record = read_record(&plan.home, &plan.repository_uuid, plan.uid)?;
    if !record.exists() {
        return Ok(None);
    }
    let new_bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    if record.plan_bytes.as_deref() == Some(new_bytes.as_slice()) {
        return Ok(Some(json!({"same_plan": true})));
    }
    let state = label_state(record.uid, &record.label)?;
    Ok(Some(record.describe(state)))
}

/// What one service refresh did. Written to `last-refresh.json` beside the
/// plan and reported by `update` and `gc service refresh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct RefreshOutcome {
    pub(crate) schema: &'static str,
    pub(crate) repository_uuid: String,
    /// `not_installed`, `not_verifiable`, `already_current`,
    /// `label_state_unknown`, `refresh_failed`, `refresh_failed_restored`,
    /// `refresh_failed_unrestored`, `refreshed_not_loaded`,
    /// `refreshed_and_reloaded`, `refreshed_reload_unconfirmed` or
    /// `refreshed_bootstrap_unconfirmed`.
    pub(crate) outcome: &'static str,
    pub(crate) scheduler_state: &'static str,
    pub(crate) previous_plan_digest: Option<String>,
    pub(crate) previous_runtime_version: Option<String>,
    pub(crate) plan_digest: Option<String>,
    pub(crate) runtime_version: Option<String>,
    pub(crate) archived_to: Option<PathBuf>,
    /// Whether the previous runtime bundle must outlive this update: launchd
    /// may still run it (loaded and not provably reloaded, or unknown).
    pub(crate) keep_previous_runtime: bool,
    /// The version bundle a self-update kept for this service, when it did.
    pub(crate) kept_bundle: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) observed_at_unix_ms: u64,
}

impl RefreshOutcome {
    fn new(uuid: &str) -> Self {
        Self {
            schema: REFRESH_SCHEMA,
            repository_uuid: uuid.to_string(),
            outcome: "refresh_failed",
            scheduler_state: "unknown",
            previous_plan_digest: None,
            previous_runtime_version: None,
            plan_digest: None,
            runtime_version: None,
            archived_to: None,
            // Kept until something proves launchd no longer runs it.
            keep_previous_runtime: true,
            kept_bundle: None,
            error: None,
            observed_at_unix_ms: now_unix_ms().unwrap_or(0),
        }
    }
}

/// Rebind one recorded service to `runtime`, under its installer claim.
///
/// The recorded plan must load and verify (namespace, label, generation,
/// digest, and the unit file's bytes equal to the plan's rendered unit), so
/// nothing a recorded field names is trusted beyond what that check proves.
/// Launchd decides what happens next: unknown changes nothing; not loaded
/// archives the record and publishes the new plan and unit; loaded does the
/// same, then boots the label out and bootstraps the new unit. Never fails:
/// every error lands in the returned outcome.
fn refresh_record_with(
    home: &Path,
    uuid: &str,
    uid: u32,
    runtime: Result<&RuntimePair, &str>,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    mut run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> RefreshOutcome {
    let _span = crate::phase_telemetry::span("gc_service_refresh");
    let mut outcome = RefreshOutcome::new(uuid);
    if let Err(error) = refresh_steps(
        home,
        uuid,
        uid,
        runtime,
        &mut label_state,
        &mut run,
        &mut outcome,
    ) {
        outcome.error = Some(bounded_error(&error.to_string()));
    }
    if outcome.outcome != "not_installed" {
        crate::warn_unrecorded(
            "record the GC service refresh",
            write_refresh_receipt(home, uuid, &outcome),
        );
    }
    let counter = match outcome.outcome {
        "refreshed_not_loaded" | "refreshed_and_reloaded" => Some("gc_service_refreshed"),
        "refreshed_reload_unconfirmed" | "refreshed_bootstrap_unconfirmed" => {
            Some("gc_service_refresh_reload_unconfirmed")
        }
        "label_state_unknown" => Some("gc_service_refresh_label_unknown"),
        "refresh_failed"
        | "refresh_failed_restored"
        | "refresh_failed_unrestored"
        | "not_verifiable" => Some("gc_service_refresh_failed"),
        _ => None,
    };
    if let Some(counter) = counter {
        crate::phase_telemetry::add(counter, Duration::ZERO);
    }
    outcome
}

fn refresh_steps(
    home: &Path,
    uuid: &str,
    uid: u32,
    runtime: Result<&RuntimePair, &str>,
    label_state: &mut impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    run: &mut impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
    out: &mut RefreshOutcome,
) -> io::Result<()> {
    use crate::scheduled_service::launchd::LabelState;
    crate::store::repository_identity::validate_uuid_v4(uuid).map_err(io::Error::other)?;
    let directory = expected_directory(home, uuid);
    if !read_record(home, uuid, uid)?.exists() {
        // A refresh that could neither publish nor put the old record back
        // left it in its archive: put it back first, then refresh it.
        let Some(archive) = interrupted_refresh_archive(&directory, uid) else {
            out.outcome = "not_installed";
            out.keep_previous_runtime = false;
            return Ok(());
        };
        let _claim =
            crate::pr_watch_service_install::claim_service_directory(home, &directory, uid)?;
        if read_record(home, uuid, uid)?.exists() {
            return Err(invalid("GC service record changed while claiming refresh"));
        }
        let unit_path = home
            .join(UNIT_DIRECTORY)
            .join(format!("com.aethyme.gc-sweep.{uuid}.plist"));
        restore_record(&archive, &directory, &unit_path, None)?;
    }
    let claim = crate::pr_watch_service_install::claim_service_directory(home, &directory, uid)?;
    out.outcome = "not_verifiable";
    let (plan, bytes) = load(home, uuid)?;
    out.previous_plan_digest = Some(plan.digest.clone());
    out.previous_runtime_version = Some(plan.runtime_version.clone());
    let record = read_record(home, uuid, uid)?;
    if record.plan_bytes.as_deref() != Some(bytes.as_slice()) || !record.unit_present {
        return Err(invalid("GC service record changed while claiming refresh"));
    }
    if let Ok(runtime) = runtime
        && plan.router == runtime.router
        && plan.router_sha256 == runtime.router_sha256
        && plan.engine_sha256 == runtime.engine_sha256
        && !unit_template_outdated(&plan)
    {
        out.outcome = "already_current";
        out.keep_previous_runtime = false;
        out.scheduler_state = "unchanged";
        out.plan_digest = Some(plan.digest.clone());
        out.runtime_version = Some(plan.runtime_version.clone());
        return Ok(());
    }
    // A probe that could not run proves nothing either way.
    let state = label_state(uid, &plan.label).unwrap_or_else(|error| {
        out.error = Some(bounded_error(&error.to_string()));
        LabelState::Unknown
    });
    out.scheduler_state = label_state_name(state);
    if state == LabelState::Unknown {
        // No proof either way: record the attempt and change nothing.
        out.outcome = "label_state_unknown";
        return Ok(());
    }
    out.outcome = "refresh_failed";
    out.keep_previous_runtime = state == LabelState::Loaded;
    let runtime = runtime.map_err(invalid)?;
    let fresh = Plan::from_runtime(&plan.repository, uuid, &plan.home, uid, runtime)?;
    out.plan_digest = Some(fresh.digest.clone());
    out.runtime_version = Some(fresh.runtime_version.clone());
    let archive = archive_record(&record)?;
    out.archived_to = Some(archive.clone());
    publish_or_restore(&fresh, &record, &archive, &claim, restore_record, out)?;
    if state == LabelState::NotLoaded {
        out.outcome = "refreshed_not_loaded";
        return Ok(());
    }
    reload_refreshed(&fresh, run, out)
}

/// Publish the refreshed plan and unit; when that fails, put the archived
/// record back exactly so a failed refresh never leaves the service with no
/// record at all. If even that fails, `last-refresh.json` says so and names
/// the archive, and `refresh` (which `status` advises) restores it first.
fn publish_or_restore(
    fresh: &Plan,
    record: &InstallationRecord,
    archive: &Path,
    claim: &crate::file_lock::ExclusiveFileLock,
    restore: impl FnOnce(&Path, &Path, &Path, Option<(&[u8], &[u8])>) -> io::Result<()>,
    out: &mut RefreshOutcome,
) -> io::Result<()> {
    let fresh_bytes = serde_json::to_vec(fresh).map_err(io::Error::other)?;
    let Err(publish) = crate::pr_watch_service_install::install_exact_files_claimed(
        &fresh.home,
        &fresh.directory,
        &fresh.unit_path,
        fresh.uid,
        &[("plan.json", fresh_bytes.as_slice())],
        fresh.unit.as_bytes(),
        claim,
    ) else {
        return Ok(());
    };
    match restore(
        archive,
        &record.directory,
        &record.unit_path,
        Some((fresh_bytes.as_slice(), fresh.unit.as_bytes())),
    ) {
        Ok(()) => {
            out.outcome = "refresh_failed_restored";
            out.archived_to = None;
            Err(publish)
        }
        Err(restore) => {
            out.outcome = "refresh_failed_unrestored";
            Err(invalid(format!(
                "publishing the refreshed service failed ({publish}) and restoring the previous record failed ({restore})"
            )))
        }
    }
}

/// Remove `path` only when it holds exactly `bytes` (what a failed publish
/// may have left of the new record).
fn remove_if_exact(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            if fs::read(path)? == bytes {
                fs::remove_file(path)?;
            }
            Ok(())
        }
        Ok(_) => Err(invalid("GC service record holds a non-file path")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn require_absent(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(invalid(
            "GC service restore found a file where the previous record goes",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Move an archived record back: anything exactly matching the failed new
/// record is dropped first, then the plan, then the unit, then the
/// receipts. A crash part-way leaves a plan without its unit, which
/// `broker status` advises about. Nothing that differs is overwritten: the
/// plan and unit refuse a conflict, and a receipt already in the directory
/// (a tick writes `last-error.json` without the installer claim) is newer,
/// so it is kept and the archived copy stays in the archive.
fn restore_record(
    archive: &Path,
    directory: &Path,
    unit_path: &Path,
    fresh: Option<(&[u8], &[u8])>,
) -> io::Result<()> {
    let _span = crate::phase_telemetry::span("gc_service_record_restore");
    if let Some((plan_bytes, unit_bytes)) = fresh {
        remove_if_exact(&directory.join("plan.json"), plan_bytes)?;
        remove_if_exact(unit_path, unit_bytes)?;
    }
    let archived_file = |name: &str| -> io::Result<Option<PathBuf>> {
        let source = archive.join(name);
        match fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.is_file() => Ok(Some(source)),
            Ok(_) => Err(invalid("GC service archive holds a non-file path")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    };
    if let Some(source) = archived_file("plan.json")? {
        let target = directory.join("plan.json");
        require_absent(&target)?;
        fs::rename(&source, &target)?;
        fs::File::open(directory)?.sync_all()?;
    }
    if let Some(source) = archived_file("unit.plist")? {
        require_absent(unit_path)?;
        move_file(&source, unit_path)?;
        if let Some(parent) = unit_path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
    }
    for name in [
        "control.json",
        "last-pass.json",
        "last-error.json",
        TICK_STARTED_RECEIPT,
    ] {
        let Some(source) = archived_file(name)? else {
            continue;
        };
        let target = directory.join(name);
        match fs::symlink_metadata(&target) {
            // Written since the archive: newer than the archived copy.
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::rename(&source, &target)?;
            }
            Err(error) => return Err(error),
        }
    }
    fs::File::open(directory)?.sync_all()?;
    // The emptied archive directory goes; one still holding anything stays.
    if let Err(error) = fs::remove_dir(archive)
        && error.kind() != io::ErrorKind::DirectoryNotEmpty
    {
        crate::warn_unrecorded(
            "remove an emptied GC service record archive",
            Err::<(), _>(error),
        );
    }
    crate::phase_telemetry::add("gc_service_record_restored", Duration::ZERO);
    Ok(())
}

/// The archive an interrupted refresh left the record in, when
/// `last-refresh.json` says so and names a numeric archive of this
/// service's own `archive/` directory (never any other path).
fn interrupted_refresh_archive(directory: &Path, uid: u32) -> Option<PathBuf> {
    let refresh = read_bounded_json(&directory.join("last-refresh.json"), uid)?;
    if refresh.get("outcome").and_then(Value::as_str) != Some("refresh_failed_unrestored") {
        return None;
    }
    let named = PathBuf::from(refresh.get("archived_to")?.as_str()?);
    let stamp = named.file_name()?.to_str()?;
    if stamp.parse::<u64>().is_err() {
        return None;
    }
    let archive = directory.join(RECORD_ARCHIVE_DIRECTORY).join(stamp);
    if named != archive || !fs::symlink_metadata(&archive).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    Some(archive)
}

/// Replace a loaded job with the refreshed unit: bootout, then bootstrap,
/// with a control receipt before and after.
fn reload_refreshed(
    plan: &Plan,
    run: &mut impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
    out: &mut RefreshOutcome,
) -> io::Result<()> {
    use crate::scheduled_service::launchd::Observation;
    let receipt = |scheduler_state: &str, operation_result: &str| -> io::Result<ControlReceipt> {
        Ok(ControlReceipt {
            schema: CONTROL_SCHEMA.to_string(),
            plan_digest: plan.digest.clone(),
            generation: plan.generation.clone(),
            action: "refresh".to_string(),
            scheduler_state: scheduler_state.to_string(),
            operation_result: operation_result.to_string(),
            observed_at_unix_ms: now_unix_ms()?,
        })
    };
    write_control(plan, &receipt("unknown", "attempting")?)?;
    let bootout = run(&[
        "bootout".to_string(),
        format!("gui/{}/{}", plan.uid, plan.label),
    ])?;
    if bootout != Observation::Success {
        // The old job may still be loaded and still names the old runtime.
        write_control(plan, &receipt("unknown", observation_name(&bootout))?)?;
        out.outcome = "refreshed_reload_unconfirmed";
        out.scheduler_state = "unknown";
        return Ok(());
    }
    // The old job is unloaded: nothing runs the previous runtime any more.
    out.keep_previous_runtime = false;
    let bootstrap = run(&[
        "bootstrap".to_string(),
        format!("gui/{}", plan.uid),
        plan.unit_path.to_string_lossy().into_owned(),
    ])?;
    let (scheduler_state, operation_result, outcome) = match bootstrap {
        Observation::Success => ("loaded", "acknowledged", "refreshed_and_reloaded"),
        Observation::Refused => ("unknown", "refused", "refreshed_bootstrap_unconfirmed"),
        Observation::Unknown => ("unknown", "unknown", "refreshed_bootstrap_unconfirmed"),
    };
    write_control(plan, &receipt(scheduler_state, operation_result)?)?;
    out.scheduler_state = scheduler_state;
    out.outcome = outcome;
    Ok(())
}

fn write_bounded_receipt(directory: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid("GC service receipt exceeds its write budget"));
    }
    let target = directory.join(name);
    match fs::symlink_metadata(&target) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(invalid("GC service receipt path is not a file"));
        }
        _ => {}
    }
    crate::atomic_file::with_synced_temporary(&target, bytes, |temporary| {
        fs::rename(temporary, &target)
    })?;
    fs::File::open(directory)?.sync_all()
}

fn write_refresh_receipt(home: &Path, uuid: &str, outcome: &RefreshOutcome) -> io::Result<()> {
    let directory = expected_directory(home, uuid);
    if !fs::symlink_metadata(&directory).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(());
    }
    let bytes = serde_json::to_vec(outcome).map_err(io::Error::other)?;
    write_bounded_receipt(&directory, "last-refresh.json", &bytes)
}

fn read_bounded_json(path: &Path, uid: u32) -> Option<Value> {
    read_receipt_bytes(path, uid)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// What a self-update did to the GC services bound to its installation.
#[derive(Debug, Default)]
pub(crate) struct UpdateRefresh {
    /// Version bundles cleanup must keep this time: a service may still run them.
    pub(crate) protected_bundles: Vec<std::ffi::OsString>,
    pub(crate) outcomes: Vec<RefreshOutcome>,
}

/// Refresh every service whose recorded runtime lies in a bundle of
/// `managed_root` other than the one this update or install just selected
/// as `current` (the bundle of `new_router`), or that is already gone.
///
/// A bundle kept as `previous` counts: it still exists, but a managed tick
/// verifies its runtime against the installation's current selection, so a
/// service bound to it refuses every tick until something rebinds it.
/// Called after the selector switch and before cleanup; it never fails the
/// update.
#[cfg(target_os = "macos")]
pub(crate) fn refresh_for_update(managed_root: &Path, new_router: &Path) -> UpdateRefresh {
    let _span = crate::phase_telemetry::span("gc_service_refresh_for_update");
    let Some(active) = new_router.parent().and_then(Path::file_name) else {
        return UpdateRefresh::default();
    };
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return UpdateRefresh::default();
    };
    let Ok(home) = absolute_directory(&home) else {
        return UpdateRefresh::default();
    };
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return UpdateRefresh::default();
    }
    refresh_for_update_with(
        &home,
        uid,
        managed_root,
        active,
        || runtime_pair(new_router),
        crate::scheduled_service::launchd::label_state,
        launchctl,
    )
}

/// The whole walk inside one self-update gets this long; services not
/// reached in time keep their bundle and are picked up later.
const UPDATE_REFRESH_BUDGET: Duration = Duration::from_secs(30);

fn refresh_for_update_with(
    home: &Path,
    uid: u32,
    managed_root: &Path,
    active: &std::ffi::OsStr,
    runtime: impl FnOnce() -> io::Result<RuntimePair>,
    label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> UpdateRefresh {
    refresh_for_update_within(
        home,
        uid,
        managed_root,
        active,
        std::time::Instant::now() + UPDATE_REFRESH_BUDGET,
        runtime,
        label_state,
        run,
    )
}

#[allow(clippy::too_many_arguments)]
fn refresh_for_update_within(
    home: &Path,
    uid: u32,
    managed_root: &Path,
    active: &std::ffi::OsStr,
    deadline: std::time::Instant,
    runtime: impl FnOnce() -> io::Result<RuntimePair>,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    mut run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> UpdateRefresh {
    let mut report = UpdateRefresh::default();
    let Ok(entries) = fs::read_dir(home.join(SERVICE_DIRECTORY)) else {
        return report;
    };
    let mut uuids: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| crate::store::repository_identity::validate_uuid_v4(name).is_ok())
        .collect();
    uuids.sort();
    let versions = managed_root.join("versions");
    let mut runtime = Some(runtime);
    let mut resolved: Option<Result<RuntimePair, String>> = None;
    for uuid in uuids {
        let Ok(record) = read_record(home, &uuid, uid) else {
            continue;
        };
        // The recorded router only selects candidates and names the bundle
        // to keep; the refresh itself acts on the verified plan.
        let Some(router) = record.router.as_deref() else {
            continue;
        };
        let Some(version_directory) = router.parent() else {
            continue;
        };
        if version_directory.parent() != Some(versions.as_path()) {
            continue;
        }
        let Some(bundle) = version_directory.file_name() else {
            continue;
        };
        if !needs_update_refresh(bundle, active, router.exists()) {
            continue;
        }
        if std::time::Instant::now() >= deadline {
            // Out of budget: launchd was not asked, so this is unknown. The
            // bundle stays; the next update or `gc service status` retries.
            let mut outcome = RefreshOutcome::new(&uuid);
            outcome.outcome = "label_state_unknown";
            outcome.error = Some("the update's GC service refresh budget was spent".into());
            outcome.kept_bundle = bundle.to_str().map(str::to_string);
            crate::warn_unrecorded(
                "record the GC service refresh",
                write_refresh_receipt(home, &uuid, &outcome),
            );
            crate::phase_telemetry::add("gc_service_refresh_budget_spent", Duration::ZERO);
            report.protected_bundles.push(bundle.to_os_string());
            report.outcomes.push(outcome);
            continue;
        }
        let pair = resolved.get_or_insert_with(|| match runtime.take() {
            Some(resolve) => resolve().map_err(|error| error.to_string()),
            None => Err("the new runtime pair was not resolved".to_string()),
        });
        let outcome = refresh_record_with(
            home,
            &uuid,
            uid,
            pair.as_ref().map_err(String::as_str),
            &mut label_state,
            &mut run,
        );
        let mut outcome = outcome;
        if outcome.keep_previous_runtime {
            outcome.kept_bundle = bundle.to_str().map(str::to_string);
            report.protected_bundles.push(bundle.to_os_string());
        }
        report.outcomes.push(outcome);
    }
    report
}

/// `gc service refresh`: rebind this repository's service to the running
/// installer-managed runtime.
#[cfg(target_os = "macos")]
pub(crate) fn refresh_current(home: &Path, uuid: &str) -> RefreshOutcome {
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    let runtime = std::env::current_exe()
        .and_then(|current| runtime_pair(&current))
        .map_err(|error| error.to_string());
    refresh_record_with(
        home,
        uuid,
        uid,
        runtime.as_ref().map_err(String::as_str),
        crate::scheduled_service::launchd::label_state,
        launchctl,
    )
}

/// Whether an update that just selected bundle `active` must rebind a
/// service whose recorded router lies in `bundle`: every other bundle,
/// including the one kept as `previous`, and any bundle whose router is gone.
fn needs_update_refresh(
    bundle: &std::ffi::OsStr,
    active: &std::ffi::OsStr,
    router_present: bool,
) -> bool {
    bundle != active || !router_present
}

/// How a recorded service's runtime relates to its installation's current
/// selection. A managed tick only runs the pair `current` selects (its
/// preflight verifies the recorded router as the installer receipt's
/// router), so a present runtime that is no longer current refuses every
/// tick just as a removed one does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeBinding {
    /// The recorded router is the one `current` selects.
    Current,
    /// The recorded router exists but `current` selects another one.
    Stale,
    /// The recorded router is gone.
    Gone,
    /// The installation's `current` selector cannot be read: proves nothing.
    Unknown,
}

impl RuntimeBinding {
    fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Stale => "stale",
            Self::Gone => "gone",
            Self::Unknown => "unknown",
        }
    }

    /// Whether a refresh to the current runtime is what this binding needs.
    fn needs_refresh(self) -> bool {
        matches!(self, Self::Stale | Self::Gone)
    }
}

/// The router the installation rooted at `managed_root` currently selects,
/// resolved through its `current` selector. A few `lstat`/`readlink` calls:
/// no process, no launchd, no hashing.
fn current_selection(managed_root: &Path) -> Option<PathBuf> {
    fs::canonicalize(managed_root.join("current").join("aethyme")).ok()
}

/// Classify `router` against the selection of `managed_root`.
fn runtime_binding(router: &Path, managed_root: &Path) -> RuntimeBinding {
    if !router.exists() {
        return RuntimeBinding::Gone;
    }
    let Ok(router) = fs::canonicalize(router) else {
        return RuntimeBinding::Unknown;
    };
    match current_selection(managed_root) {
        Some(current) if current == router => RuntimeBinding::Current,
        Some(_) => RuntimeBinding::Stale,
        None => RuntimeBinding::Unknown,
    }
}

/// Whether the record's plan parses and its unit came from an earlier
/// template (see [`UnitTemplate`]). The refresh verifies everything again
/// under its claim; this only decides whether to start one.
fn record_unit_template_outdated(record: &InstallationRecord) -> bool {
    record
        .plan_bytes
        .as_deref()
        .and_then(|bytes| serde_json::from_slice::<Plan>(bytes).ok())
        .is_some_and(|plan| unit_template_outdated(&plan))
}

/// The binding of `record`'s recorded router, from its own fields: `gone`
/// when the router is recorded and missing, `unknown` when a field is
/// missing or the selector cannot be read. One `stat` and two
/// `canonicalize` calls at most; a `broker status` look computes it once.
fn record_binding(record: &InstallationRecord) -> RuntimeBinding {
    match (record.router.as_deref(), record.managed_root.as_deref()) {
        (Some(router), Some(root)) => runtime_binding(router, root),
        (Some(router), None) if !router.exists() => RuntimeBinding::Gone,
        _ => RuntimeBinding::Unknown,
    }
}

/// Whether `running` is the router `managed_root` currently selects: the
/// only runtime a foreground command may rebind a service to by itself.
fn running_is_current_selection(running: &Path, managed_root: &Path) -> bool {
    match (fs::canonicalize(running), current_selection(managed_root)) {
        (Ok(running), Some(current)) => running == current,
        _ => false,
    }
}

/// Whether the service's ticks are refusing: its last recorded tick error
/// is newer than its last finished pass (or there is no pass at all).
fn tick_refusing(
    last_error_at_unix_ms: Option<u64>,
    last_pass_finished_unix_ms: Option<u64>,
) -> bool {
    match (last_error_at_unix_ms, last_pass_finished_unix_ms) {
        (Some(error), Some(pass)) => error > pass,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// When the service last recorded a tick error and finished a pass, read
/// from its receipts without requiring the plan to verify.
fn tick_timestamps(directory: &Path, uid: u32) -> (Option<u64>, Option<u64>) {
    let field = |name: &str, key: &str| {
        read_bounded_json(&directory.join(name), uid)
            .and_then(|value| value.get(key).and_then(Value::as_u64))
    };
    (
        field("last-error.json", "observed_at_unix_ms"),
        field("last-pass.json", "finished_at_unix_ms"),
    )
}

/// A managed tick that recorded its start and, for at least
/// [`TICK_BLOCKED_AFTER_MS`], neither a pass nor an error.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UnansweredTick {
    started_at_unix_ms: u64,
    pid: Option<u32>,
    /// Whether the process that wrote the receipt still runs, as far as this
    /// process can tell (`None` with no recorded pid: unverified).
    process: Option<TickProcess>,
}

/// What this process can tell about a tick's process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TickProcess {
    /// It still runs (and, when its start was recorded and a table could be
    /// read, under the same start).
    Alive,
    /// No such process, or the pid provably belongs to another process.
    Gone,
    /// Neither the signal probe nor the native process listing could answer
    /// from this process (for example inside a sandbox).
    Unverified,
}

impl TickProcess {
    fn as_str(self) -> &'static str {
        match self {
            Self::Alive => "alive",
            Self::Gone => "gone",
            Self::Unverified => "unverified",
        }
    }
}

/// What a signal-0 probe said about a pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignalAnswer {
    Exists,
    /// `ESRCH`: no process has the pid.
    NoSuchProcess,
    /// `EPERM` or anything else: proves nothing either way.
    Unanswered,
}

/// Decide from the signal probe and, when asked, the native process table
/// (`table_proves_gone(start)`; `None` when the table cannot be read or the
/// start is unknown) what is known about the tick's process.
fn decide_tick_process(
    signal: SignalAnswer,
    process_started_ms: Option<i64>,
    table_proves_gone: impl FnOnce(i64) -> Option<bool>,
) -> TickProcess {
    if signal == SignalAnswer::NoSuchProcess {
        return TickProcess::Gone;
    }
    match process_started_ms.and_then(table_proves_gone) {
        Some(true) => TickProcess::Gone,
        Some(false) => TickProcess::Alive,
        None if signal == SignalAnswer::Exists => TickProcess::Alive,
        None => TickProcess::Unverified,
    }
}

/// The cause hint and the person's action for a blocked tick. On macOS the
/// usual cause is a privacy consent: consent is bound to the binary's code
/// identity, which each managed runtime version changes, and a launchd job
/// waits on the request without showing anyone a dialog.
const TICK_BLOCKED_CAUSE: &str = "the tick has written neither a pass nor an error since it started and its process still exists; on macOS this is most often a pending privacy consent for the service's runtime binary (a new code identity with each version) to read a removable or protected volume, which a launchd job waits on without showing anyone a dialog";
const TICK_BLOCKED_ACTION: &str = "answer the pending privacy prompt, or allow the service's runtime in System Settings > Privacy & Security (Files and Folders > Removable Volumes, or Full Disk Access); launchd starts no further tick while this one runs, so scheduled sweeps stay stopped until then";
const TICK_UNVERIFIED_CAUSE: &str = "the tick has written neither a pass nor an error since it started, and its process could not be checked from this process (the signal probe and the native process listing gave no answer, as inside a sandbox)";
const TICK_UNVERIFIED_ACTION: &str = "run `aethyme broker gc service status --json` from a terminal outside any sandbox to see whether the tick is blocked";
const TICK_ENDED_CAUSE: &str = "the tick process is gone and wrote neither a pass nor an error (killed or crashed); the next interval starts a new tick";

impl UnansweredTick {
    fn process(&self) -> TickProcess {
        self.process.unwrap_or(TickProcess::Unverified)
    }

    fn state(&self) -> &'static str {
        match self.process() {
            TickProcess::Alive => "tick_blocked",
            TickProcess::Gone => "tick_ended_without_receipt",
            TickProcess::Unverified => "tick_unverified",
        }
    }

    fn describe(&self, now_unix_ms: u64) -> Value {
        let process = self.process();
        json!({
            "state": self.state(),
            "started_at_unix_ms": self.started_at_unix_ms,
            "minutes_since_start": now_unix_ms.saturating_sub(self.started_at_unix_ms) / 60_000,
            "pid": self.pid,
            "process": process.as_str(),
            "cause_hint": match process {
                TickProcess::Alive => TICK_BLOCKED_CAUSE,
                TickProcess::Gone => TICK_ENDED_CAUSE,
                TickProcess::Unverified => TICK_UNVERIFIED_CAUSE,
            },
            "person_action": match process {
                TickProcess::Alive => Some(TICK_BLOCKED_ACTION),
                TickProcess::Gone => None,
                TickProcess::Unverified => Some(TICK_UNVERIFIED_ACTION),
            },
        })
    }
}

/// Whether a tick that started at `started` is still unanswered at `now`:
/// no error and no finished pass at or after its start, and one full
/// service interval gone.
fn tick_unanswered(
    started: u64,
    last_error_at_unix_ms: Option<u64>,
    last_pass_finished_unix_ms: Option<u64>,
    now_unix_ms: u64,
) -> bool {
    started > last_error_at_unix_ms.unwrap_or(0)
        && started > last_pass_finished_unix_ms.unwrap_or(0)
        && now_unix_ms.saturating_sub(started) >= TICK_BLOCKED_AFTER_MS
}

/// Read the service's receipts for a tick that started and never answered.
/// Files only, plus `alive` for the recorded pid and process start.
fn unanswered_tick(
    directory: &Path,
    uid: u32,
    now_unix_ms: u64,
    alive: impl Fn(u32, Option<i64>) -> TickProcess,
) -> Option<UnansweredTick> {
    let started = read_bounded_json(&directory.join(TICK_STARTED_RECEIPT), uid)?;
    let started_at_unix_ms = started.get("started_at_unix_ms")?.as_u64()?;
    let (error_at, pass_at) = tick_timestamps(directory, uid);
    if !tick_unanswered(started_at_unix_ms, error_at, pass_at, now_unix_ms) {
        return None;
    }
    let pid = started
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok());
    let process_started = started
        .get("process_started_at_unix_ms")
        .and_then(Value::as_i64);
    Some(UnansweredTick {
        started_at_unix_ms,
        pid,
        process: pid.map(|pid| alive(pid, process_started)),
    })
}

/// Set once the native process listing failed or was refused in this
/// process: later checks answer from the signal probe alone.
static NATIVE_TABLE_UNAVAILABLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// What this process can tell about the tick's process: signal 0, then,
/// when its start was recorded, the native process listing (never a `ps`
/// child, never a timeout; a failure is latched for the process). Only
/// called for a tick already unanswered for a full interval.
fn tick_process(pid: u32, process_started_ms: Option<i64>) -> TickProcess {
    use std::sync::atomic::Ordering;
    decide_tick_process(signal_probe(pid), process_started_ms, |started| {
        if NATIVE_TABLE_UNAVAILABLE.load(Ordering::Relaxed) {
            return None;
        }
        let Some(table) = crate::session_holder::ProcessTable::observe_native() else {
            NATIVE_TABLE_UNAVAILABLE.store(true, Ordering::Relaxed);
            return None;
        };
        Some(table.proves_gone(i64::from(pid), started))
    })
}

/// Whether the service's last control receipt is an acknowledged
/// deactivation: an unloaded service runs no tick, so none is blocked.
fn service_deactivated(directory: &Path, uid: u32) -> bool {
    read_bounded_json(&directory.join("control.json"), uid).is_some_and(|control| {
        control.get("action").and_then(Value::as_str) == Some("deactivate")
            && control.get("operation_result").and_then(Value::as_str) == Some("acknowledged")
    })
}

/// Signal 0 to `pid` (delivers nothing): exists, no such process, or no
/// answer (`EPERM`, or a pid that cannot be a process).
fn signal_probe(pid: u32) -> SignalAnswer {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return SignalAnswer::Unanswered;
    };
    if pid <= 0 {
        return SignalAnswer::Unanswered;
    }
    // SAFETY: kill with signal 0 sends no signal; it only reports whether
    // the pid exists and may be signalled by this user.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return SignalAnswer::Exists;
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => SignalAnswer::NoSuchProcess,
        _ => SignalAnswer::Unanswered,
    }
}

/// The `broker status` advice for a blocked tick (files and one signal-0
/// probe; no launchctl).
fn blocked_tick_advice(
    record: &InstallationRecord,
    uid: u32,
    now_unix_ms: u64,
    alive: impl Fn(u32, Option<i64>) -> TickProcess,
) -> Option<RepairAdvice> {
    record.plan_bytes.as_ref()?;
    if service_deactivated(&record.directory, uid) {
        return None;
    }
    let tick = unanswered_tick(&record.directory, uid, now_unix_ms, alive)?;
    match tick.process() {
        TickProcess::Gone => return None,
        TickProcess::Unverified => {
            return Some(RepairAdvice {
                id: "storage.gc-service-tick-unverified",
                reason: TICK_UNVERIFIED_CAUSE,
                summary: "this repository's scheduled GC sweep tick has no receipt since it started, and its process could not be checked from here",
                evidence: vec![
                    format!(
                        "tick started at (ms since epoch) {}, pid {}; no pass or error since",
                        tick.started_at_unix_ms,
                        tick.pid
                            .map_or_else(|| "unknown".to_string(), |pid| pid.to_string())
                    ),
                    format!("what to do: {TICK_UNVERIFIED_ACTION}"),
                ],
                commands: vec!["aethyme broker gc service status --json".into()],
            });
        }
        TickProcess::Alive => {}
    }
    Some(RepairAdvice {
        id: "storage.gc-service-tick-blocked",
        reason: TICK_BLOCKED_CAUSE,
        summary: "this repository's scheduled GC sweep tick has been blocked since it started; a person must answer a prompt",
        evidence: vec![
            format!(
                "tick started at (ms since epoch) {}, pid {}; no pass or error since",
                tick.started_at_unix_ms,
                tick.pid
                    .map_or_else(|| "unknown".to_string(), |pid| pid.to_string())
            ),
            format!(
                "runtime {}",
                record.runtime_version.as_deref().unwrap_or("unknown")
            ),
            format!("what to do: {TICK_BLOCKED_ACTION}"),
        ],
        commands: vec!["aethyme broker gc service status --json".into()],
    })
}

/// Whether a foreground command may refresh this repository's service by
/// itself: the recorded runtime is gone or no longer the installation's
/// current selection (or it is, but its unit came from an earlier
/// [`UnitTemplate`]), the command runs from exactly that current selection
/// (the runtime the refresh binds), the uuid read from the repository's
/// marker is the service's, the recorded plan verifies (its label is
/// exactly `com.aethyme.gc-sweep.<uuid>` and the unit file's bytes equal
/// its rendered unit), and it names this repository.
fn automatic_refresh_proof(
    home: &Path,
    uuid: &str,
    marker_uuid: &str,
    repository: &Path,
    running: &Path,
) -> Result<(), &'static str> {
    if uuid != marker_uuid {
        return Err("service_uuid_differs_from_repository_marker");
    }
    let (plan, _) = load(home, uuid).map_err(|_| "recorded_plan_or_unit_not_verified")?;
    if plan.label != format!("com.aethyme.gc-sweep.{uuid}") {
        return Err("label_differs");
    }
    if plan.repository != repository {
        return Err("plan_names_another_repository");
    }
    match runtime_binding(&plan.router, &plan.managed_root) {
        RuntimeBinding::Stale | RuntimeBinding::Gone => {}
        RuntimeBinding::Current if unit_template_outdated(&plan) => {}
        RuntimeBinding::Current => return Err("recorded_runtime_current"),
        RuntimeBinding::Unknown => return Err("installation_selection_unreadable"),
    }
    if !running_is_current_selection(running, &plan.managed_root) {
        return Err("running_runtime_is_not_the_current_selection");
    }
    Ok(())
}

/// What `broker status` did about a stale or gone service binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScheduledRefresh {
    /// A detached `gc service status` was started to refresh the service.
    Started,
    /// An earlier attempt is recent: the next waits for its backoff, which
    /// doubles from one service interval to six hours while attempts leave
    /// the binding stale for the same current bundle.
    BackingOff,
    /// Another `broker status` holds the service's claim and decides.
    Contended,
    /// The claim's lock file could not be opened at all (for example a
    /// sandbox that denies writes): nothing was started.
    LockUnavailable,
    /// The scheduling receipt could not be written: nothing was started.
    ReceiptUnwritable,
    /// The background refresh could not be started.
    StartFailed,
}

impl ScheduledRefresh {
    /// The evidence line `broker status` adds to the service's advice.
    pub(crate) fn describe(self) -> &'static str {
        match self {
            Self::Started => {
                "a background `aethyme broker gc service status --json` was started to rebind the service to the current runtime"
            }
            Self::BackingOff => {
                "an automatic refresh was attempted recently; the next waits for its backoff (15 minutes, doubling to 6 hours while attempts fail)"
            }
            Self::Contended => "another command is deciding the automatic refresh right now",
            Self::LockUnavailable => {
                "the automatic refresh could not open the service's lock file from this process, so none was started"
            }
            Self::ReceiptUnwritable => {
                "the automatic refresh could not record its attempt, so none was started"
            }
            Self::StartFailed => "the automatic refresh could not be started",
        }
    }
}

/// The receipt `broker status` writes, under the service's installer claim,
/// before it starts a background refresh.
const SCHEDULED_REFRESH_RECEIPT: &str = "refresh-scheduled.json";
const SCHEDULED_REFRESH_SCHEMA: &str = "aethyme.gc-sweep-service-refresh-scheduled/v1";
/// The longest wait between automatic refresh attempts that keep failing.
const SCHEDULED_REFRESH_MAX_BACKOFF_MS: u64 = 6 * 60 * 60 * 1000;

/// How long to wait after an attempt before the next, given how many
/// attempts in a row already left the binding stale: one service interval,
/// doubling, capped at six hours.
fn scheduled_refresh_backoff_ms(failed_attempts: u64) -> u64 {
    let base = SERVICE_INTERVAL_SECONDS * 1000;
    let doublings = u32::try_from(failed_attempts.min(16)).unwrap_or(16);
    base.saturating_mul(1u64 << doublings)
        .min(SCHEDULED_REFRESH_MAX_BACKOFF_MS)
}

/// The bundle `managed_root` currently selects, by name.
fn current_bundle(managed_root: &Path) -> Option<String> {
    current_selection(managed_root)?
        .parent()?
        .file_name()?
        .to_str()
        .map(str::to_string)
}

/// How one `broker status` look at this repository's GC service ended. Every
/// look ends in exactly one of these and counts it ([`ServiceCheck::counter`]),
/// so a metrics line always says which branch ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum ServiceCheck {
    /// No home directory, git common directory or repository identity
    /// marker: there is no service namespace to read.
    IdentityUnavailable,
    /// The service directory or its plan could not be read.
    RecordUnreadable,
    /// Neither a plan nor a unit file is recorded: no service is installed.
    NotInstalled,
    /// A plan without a unit file, a unit file without a plan, or a plan
    /// naming no router or installation root: nothing to rebind.
    RecordIncomplete,
    /// The recorded router is the one `current` selects.
    BindingCurrent,
    /// The installation's `current` selector cannot be read: proves nothing.
    BindingUnknown,
    /// An earlier lock or receipt failure in this process stops it starting
    /// anything again.
    Latched,
    /// An App Sandbox process could not reach launchd.
    Sandboxed,
    /// This process could not name its own executable.
    RunningUnknown,
    /// The status may not write (a compatibility read-only open): the
    /// binding is classified, counted and advised, and nothing is scheduled.
    ReadOnly,
    /// The binding is stale or gone, but this process does not run the
    /// router the installation's `current` selector names (canonical paths
    /// compared), so it may not rebind the service.
    NotCurrentRouter,
    /// The binding is stale or gone and this process runs the current
    /// router: what it did about it.
    Refresh(ScheduledRefresh),
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl ServiceCheck {
    /// The phase counter this outcome adds: a fixed name, never a path or id.
    pub(crate) fn counter(self) -> &'static str {
        match self {
            Self::IdentityUnavailable => "gc_service_status_identity_unavailable",
            Self::RecordUnreadable => "gc_service_status_record_unreadable",
            Self::NotInstalled => "gc_service_status_not_installed",
            Self::RecordIncomplete => "gc_service_status_record_incomplete",
            Self::BindingCurrent => "gc_service_status_binding_current",
            Self::BindingUnknown => "gc_service_status_binding_unknown",
            Self::Latched => "gc_service_refresh_latched",
            Self::Sandboxed => "gc_service_refresh_sandboxed",
            Self::RunningUnknown => "gc_service_refresh_running_unknown",
            Self::ReadOnly => "gc_service_refresh_read_only",
            Self::NotCurrentRouter => "gc_service_refresh_not_current_router",
            Self::Refresh(ScheduledRefresh::Started) => "gc_service_refresh_scheduled",
            Self::Refresh(ScheduledRefresh::BackingOff) => "gc_service_refresh_backing_off",
            Self::Refresh(ScheduledRefresh::Contended) => "gc_service_refresh_contended",
            Self::Refresh(ScheduledRefresh::LockUnavailable) => {
                "gc_service_refresh_lock_unavailable"
            }
            Self::Refresh(ScheduledRefresh::ReceiptUnwritable) => {
                "gc_service_refresh_receipt_unwritable"
            }
            Self::Refresh(ScheduledRefresh::StartFailed) => "gc_service_refresh_start_failed",
        }
    }

    /// Add this outcome's counter to the running command's phase telemetry.
    pub(crate) fn count(self) {
        crate::phase_telemetry::add(self.counter(), Duration::ZERO);
    }

    /// The evidence line the advice carries, when this look acted or held
    /// back. A lock file this process cannot open is its own sandbox, not
    /// news for every status call: counted, said nowhere.
    fn evidence(self) -> Option<&'static str> {
        match self {
            Self::Refresh(ScheduledRefresh::LockUnavailable) => None,
            Self::Refresh(scheduled) => Some(scheduled.describe()),
            _ => None,
        }
    }
}

/// `broker status` noticing a stale binding on `record`: when its recorded
/// runtime is gone or no longer current and `running()` (asked only then)
/// names the installation's current router, take the service's installer
/// claim without waiting (so concurrent callers start at most one), re-read
/// the receipt under it, honour the backoff, write the receipt and `start`
/// one background refresh. Files, selector links and one lock; launchd is
/// asked by the refresh, which repeats every proof under the claim. Prints
/// nothing and counts nothing: the caller counts the returned outcome.
fn schedule_refresh_with(
    record: &InstallationRecord,
    binding: RuntimeBinding,
    uid: u32,
    running: impl FnOnce() -> Result<PathBuf, ServiceCheck>,
    now_unix_ms: u64,
    start: impl FnOnce(&Path) -> io::Result<()>,
) -> ServiceCheck {
    let _span = crate::phase_telemetry::span("gc_service_refresh_schedule");
    if !record.exists() {
        return ServiceCheck::NotInstalled;
    }
    if record.plan_bytes.is_none() || !record.unit_present {
        return ServiceCheck::RecordIncomplete;
    }
    let (Some(_), Some(managed_root)) = (record.router.as_deref(), record.managed_root.as_deref())
    else {
        return ServiceCheck::RecordIncomplete;
    };
    match binding {
        RuntimeBinding::Current if !record_unit_template_outdated(record) => {
            return ServiceCheck::BindingCurrent;
        }
        RuntimeBinding::Current => {}
        RuntimeBinding::Unknown => return ServiceCheck::BindingUnknown,
        RuntimeBinding::Stale | RuntimeBinding::Gone => {}
    }
    let running = match running() {
        Ok(running) => running,
        Err(check) => return check,
    };
    if !running_is_current_selection(&running, managed_root) {
        return ServiceCheck::NotCurrentRouter;
    }
    let claim = match crate::pr_watch_service_install::claim_installer(&record.directory, uid) {
        Ok(claim) => claim,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            return ServiceCheck::Refresh(ScheduledRefresh::Contended);
        }
        Err(_) => return ServiceCheck::Refresh(ScheduledRefresh::LockUnavailable),
    };
    let bundle = current_bundle(managed_root);
    let previous = read_bounded_json(&record.directory.join(SCHEDULED_REFRESH_RECEIPT), uid);
    // A receipt from the future (a clock that moved back) has expired.
    let previous_at = previous
        .as_ref()
        .and_then(|value| value.get("observed_at_unix_ms").and_then(Value::as_u64))
        .filter(|at| *at <= now_unix_ms);
    let same_bundle = previous
        .as_ref()
        .and_then(|value| value.get("current_bundle").and_then(Value::as_str))
        == bundle.as_deref();
    // Attempts so far that left the binding stale for this current bundle.
    let failed_attempts = match (&previous, same_bundle) {
        (Some(value), true) => value.get("attempts").and_then(Value::as_u64).unwrap_or(1),
        _ => 0,
    };
    let refreshed_at = read_bounded_json(&record.directory.join("last-refresh.json"), uid)
        .and_then(|value| value.get("observed_at_unix_ms").and_then(Value::as_u64))
        .filter(|at| *at <= now_unix_ms);
    let last = if same_bundle { previous_at } else { None }.max(refreshed_at);
    let wait = scheduled_refresh_backoff_ms(failed_attempts.saturating_sub(1));
    if last.is_some_and(|at| now_unix_ms.saturating_sub(at) < wait) {
        return ServiceCheck::Refresh(ScheduledRefresh::BackingOff);
    }
    // The receipt goes first: without it nothing bounds the next start.
    let receipt = json!({
        "schema": SCHEDULED_REFRESH_SCHEMA,
        "repository_uuid": record.directory.file_name().and_then(|name| name.to_str()),
        "observed_at_unix_ms": now_unix_ms,
        "current_bundle": bundle,
        "attempts": failed_attempts.saturating_add(1),
    });
    let written = serde_json::to_vec(&receipt)
        .map_err(io::Error::other)
        .and_then(|bytes| {
            write_bounded_receipt(&record.directory, SCHEDULED_REFRESH_RECEIPT, &bytes)
        });
    // The receipt bounds the next start; the child takes the claim itself.
    drop(claim);
    if written.is_err() {
        return ServiceCheck::Refresh(ScheduledRefresh::ReceiptUnwritable);
    }
    match start(running.as_path()) {
        Ok(()) => ServiceCheck::Refresh(ScheduledRefresh::Started),
        Err(_) => ServiceCheck::Refresh(ScheduledRefresh::StartFailed),
    }
}

/// One `broker status` look at this repository's service, on any platform:
/// read the record once, classify its binding once, decide
/// ([`schedule_refresh_with`]), count the outcome, and return it with the
/// advice for the record (files only, no launchctl; the plan is loaded at
/// most once). `running` is asked only for a stale or gone binding.
/// `outcome_evidence` adds what this look did (started, backing off,
/// contended) to the advice: per-call text, so a revisioned view passes
/// false.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn status_service_check(
    home: &Path,
    uuid: &str,
    uid: u32,
    running: impl FnOnce() -> Result<PathBuf, ServiceCheck>,
    now_unix_ms: u64,
    start: impl FnOnce(&Path) -> io::Result<()>,
    outcome_evidence: bool,
) -> (ServiceCheck, Option<RepairAdvice>) {
    let Ok(record) = read_record(home, uuid, uid) else {
        ServiceCheck::RecordUnreadable.count();
        return (ServiceCheck::RecordUnreadable, None);
    };
    let binding = record_binding(&record);
    let check = schedule_refresh_with(&record, binding, uid, running, now_unix_ms, start);
    check.count();
    let plan = std::cell::OnceCell::new();
    let plan = || {
        plan.get_or_init(|| load(home, uuid).ok().map(|(plan, _)| plan))
            .as_ref()
    };
    let advice = repair_advice_for(&record, binding, uid, now_unix_ms, &plan)
        .or_else(|| plan().and_then(reclaim_advice_for_plan))
        .map(|mut advice| {
            if outcome_evidence && let Some(line) = check.evidence() {
                advice.evidence.push(line.into());
            }
            advice
        });
    (check, advice)
}

/// Set once a scheduling receipt could not be written, or the service's lock
/// file could not be opened, in this process: later `broker status` calls in
/// it neither retry nor spawn.
#[cfg(target_os = "macos")]
static SCHEDULE_RECEIPT_UNWRITABLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `broker status` on macOS: [`status_service_check`] with this process's
/// executable as the running router and the detached refresh as the start.
/// The background refresh is `<running> broker gc service status --json` in
/// `repository`, in its own process group with no stdio and the tick
/// variables removed. Not started from an App Sandbox process
/// (`APP_SANDBOX_CONTAINER_ID` set), which could not reach launchd; other
/// sandboxes are not cheaply knowable and are bounded by the backoff.
#[cfg(target_os = "macos")]
pub(crate) fn status_service_advice(
    home: &Path,
    uuid: &str,
    uid: u32,
    repository: &Path,
    outcome_evidence: bool,
    may_repair: bool,
) -> Option<RepairAdvice> {
    use std::os::unix::process::CommandExt as _;
    use std::sync::atomic::Ordering;
    let running = || {
        if !may_repair {
            return Err(ServiceCheck::ReadOnly);
        }
        if SCHEDULE_RECEIPT_UNWRITABLE.load(Ordering::Relaxed) {
            return Err(ServiceCheck::Latched);
        }
        if std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some() {
            return Err(ServiceCheck::Sandboxed);
        }
        std::env::current_exe().map_err(|_| ServiceCheck::RunningUnknown)
    };
    let start = |running: &Path| -> io::Result<()> {
        let mut command = std::process::Command::new(running);
        command
            .args(["broker", "gc", "service", "status", "--json"])
            .current_dir(repository)
            .env_remove(SERVICE_ENV_UUID)
            .env_remove(SERVICE_ENV_GENERATION)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        let mut child = command.spawn()?;
        // Reap it whenever it ends; a short-lived caller exits first.
        std::thread::spawn(move || {
            if child.wait().is_err() {
                crate::phase_telemetry::add("gc_service_refresh_reap_failed", Duration::ZERO);
            }
        });
        Ok(())
    };
    let (check, advice) = status_service_check(
        home,
        uuid,
        uid,
        running,
        now_unix_ms().unwrap_or(0),
        start,
        outcome_evidence,
    );
    if matches!(
        check,
        ServiceCheck::Refresh(
            ScheduledRefresh::ReceiptUnwritable | ScheduledRefresh::LockUnavailable
        )
    ) {
        SCHEDULE_RECEIPT_UNWRITABLE.store(true, Ordering::Relaxed);
    }
    advice
}

/// Whether this repository's scheduled GC service is installed (its plan and
/// unit are recorded) and finished a sweep pass within `window_ms`, from its
/// files only (no launchctl).
#[cfg(target_os = "macos")]
pub(crate) fn sweeping_within(home: &Path, uuid: &str, uid: u32, window_ms: u64) -> bool {
    let Ok(record) = read_record(home, uuid, uid) else {
        return false;
    };
    if record.plan_bytes.is_none() || !record.unit_present {
        return false;
    }
    let (_, last_pass) = tick_timestamps(&record.directory, uid);
    match (last_pass, now_unix_ms().ok()) {
        (Some(pass), Some(now)) => now.saturating_sub(pass) <= window_ms,
        _ => false,
    }
}

/// How recent a finished sweep pass must be for the service to count as
/// running: two of its intervals.
#[cfg(target_os = "macos")]
pub(crate) const SWEEP_RECENT_WINDOW_MS: u64 = 2 * SERVICE_INTERVAL_SECONDS * 1000;

/// A `broker status` advice row about this repository's scheduled GC
/// service: each is a way for the service to be silently gone.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct RepairAdvice {
    pub(crate) id: &'static str,
    pub(crate) reason: &'static str,
    pub(crate) summary: &'static str,
    pub(crate) evidence: Vec<String>,
    pub(crate) commands: Vec<String>,
}

/// What `gc service status` names next: `refresh` when the runtime or its
/// ticks need it; otherwise, when launchd reports the label not loaded
/// (`not_loaded`) but the last acknowledged control left it loaded, the
/// exact activation (scheduled sweeps stopped, and `refresh` keeps an
/// unloaded job unloaded). Nothing is activated here.
fn status_next_action(
    refresh_needed: bool,
    not_loaded: bool,
    last_acknowledged: impl FnOnce() -> Option<String>,
    digest: &str,
) -> Option<String> {
    if refresh_needed {
        return Some(REFRESH_COMMAND.to_string());
    }
    (not_loaded && last_acknowledged().as_deref() == Some("loaded"))
        .then(|| activate_command(digest))
}

/// The command that loads this plan's job again.
fn activate_command(digest: &str) -> String {
    format!("aethyme broker gc service activate --confirm {digest}")
}

/// The scheduler state the newest acknowledged control receipt left the
/// job in (`loaded` or `unloaded`), from the current record and the
/// archived ones a refresh moves aside (a refresh publishes a new plan with
/// no control receipt of its own). Refused, unknown and attempted controls
/// state no intent and are skipped. `None` when no receipt acknowledged one.
fn last_acknowledged_scheduler_state(plan: &Plan) -> Option<String> {
    let archives = fs::read_dir(plan.directory.join(RECORD_ARCHIVE_DIRECTORY))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.parse::<u64>().is_ok())
        })
        .map(|entry| entry.path().join("control.json"));
    std::iter::once(plan.directory.join("control.json"))
        .chain(archives)
        .filter_map(|path| {
            let bytes = read_receipt_bytes(&path, plan.uid).ok()??;
            serde_json::from_slice::<ControlReceipt>(&bytes).ok()
        })
        .filter(|receipt| {
            receipt.schema == CONTROL_SCHEMA && receipt.operation_result == "acknowledged"
        })
        .max_by_key(|receipt| receipt.observed_at_unix_ms)
        .map(|receipt| receipt.scheduler_state)
}

/// Whether the last control receipt meant the job to be loaded and nothing
/// confirmed it: an activation or refresh refused, unknown or interrupted.
fn load_unconfirmed(control: &ControlReceipt) -> bool {
    matches!(control.action.as_str(), "activate" | "refresh")
        && !matches!(
            control.operation_result.as_str(),
            "acknowledged" | "observed_loaded"
        )
}

/// What `broker status` should say about this repository's service, from
/// files only (no launchctl): the recorded runtime is gone; a refresh left
/// the record in its archive; or a load was meant and never confirmed.
#[cfg(test)]
fn repair_advice(home: &Path, uuid: &str, uid: u32) -> Option<RepairAdvice> {
    let record = read_record(home, uuid, uid).ok()?;
    let plan = load(home, uuid).ok().map(|(plan, _)| plan);
    repair_advice_for(
        &record,
        record_binding(&record),
        uid,
        now_unix_ms().unwrap_or(0),
        &|| plan.as_ref(),
    )
}

/// [`repair_advice`] for a record already read.
fn repair_advice_for<'p>(
    record: &InstallationRecord,
    binding: RuntimeBinding,
    uid: u32,
    now_unix_ms: u64,
    plan: &dyn Fn() -> Option<&'p Plan>,
) -> Option<RepairAdvice> {
    if !record.exists() {
        let archive = interrupted_refresh_archive(&record.directory, uid)?;
        return Some(RepairAdvice {
            id: "storage.gc-service-record-interrupted",
            reason: "a refresh archived the scheduled GC service's record, could not publish the new one and could not put the old one back; launchd may still hold the job, but no record remains",
            summary: "this repository's scheduled GC sweep service record was left in its archive by a failed refresh",
            evidence: vec![format!("archived record: {}", archive.display())],
            commands: vec![REFRESH_COMMAND.into()],
        });
    }
    if record.plan_bytes.is_some() && binding == RuntimeBinding::Gone {
        let mut evidence = vec![format!(
            "the recorded runtime {} is no longer installed; launchd cannot start the job",
            record.runtime_version.as_deref().unwrap_or("unknown")
        )];
        if !record.unit_present {
            evidence.push("the unit file is missing too".into());
        }
        if let Some(refresh) = read_bounded_json(&record.directory.join("last-refresh.json"), uid)
            && let Some(outcome) = refresh.get("outcome").and_then(Value::as_str)
        {
            evidence.push(format!("last refresh attempt: {outcome}"));
        }
        return Some(RepairAdvice {
            id: "storage.gc-service-runtime-missing",
            reason: "the scheduled GC sweep service is pinned to one exact runtime, and self-update removed it; launchd cannot start the job, so scheduled sweeps have stopped",
            summary: "this repository's scheduled GC sweep service names a runtime that is no longer installed",
            evidence,
            commands: vec![
                REFRESH_COMMAND.into(),
                "aethyme broker gc service status --json".into(),
            ],
        });
    }
    if record.plan_bytes.is_some() && !record.unit_present {
        return Some(RepairAdvice {
            id: "storage.gc-service-unit-missing",
            reason: "the scheduled GC sweep service has its plan but no unit file, so launchd has nothing to load after a logout or restart; install replaces such a record once launchd confirms the label is not loaded",
            summary: "this repository's scheduled GC sweep service has a plan but no unit file",
            evidence: vec![format!(
                "plan {} for runtime {} is recorded; the unit file is missing",
                record.plan_digest.as_deref().unwrap_or("unreadable"),
                record.runtime_version.as_deref().unwrap_or("unknown")
            )],
            commands: vec![
                "aethyme broker gc service status --json".into(),
                "aethyme broker gc service plan".into(),
            ],
        });
    }
    if let Some(advice) = blocked_tick_advice(record, uid, now_unix_ms, tick_process) {
        return Some(advice);
    }
    if let Some(advice) = refusing_or_stale_advice(record, binding, uid) {
        return Some(advice);
    }
    let plan = plan()?;
    let control = read_control(plan).ok().flatten()?;
    if !load_unconfirmed(&control) {
        return None;
    }
    Some(RepairAdvice {
        id: "storage.gc-service-load-unconfirmed",
        reason: "the scheduled GC sweep service was meant to be loaded, but launchd never confirmed it (a refused or unknown bootstrap); if it is not loaded, scheduled sweeps have stopped",
        summary: "this repository's scheduled GC sweep service was meant to be loaded and launchd did not confirm it",
        evidence: vec![format!(
            "last control: {} {} (scheduler {})",
            control.action, control.operation_result, control.scheduler_state
        )],
        commands: vec![
            "aethyme broker gc service status --json".into(),
            activate_command(&plan.digest),
        ],
    })
}

/// The advice for a recorded service whose runtime is present but no longer
/// the installation's current selection, or whose ticks refuse (the last
/// tick error is newer than the last finished pass). Files and selector
/// links only.
fn refusing_or_stale_advice(
    record: &InstallationRecord,
    binding: RuntimeBinding,
    uid: u32,
) -> Option<RepairAdvice> {
    record.plan_bytes.as_ref()?;
    let (last_error_at, last_pass_at) = tick_timestamps(&record.directory, uid);
    let refusing = tick_refusing(last_error_at, last_pass_at);
    if binding != RuntimeBinding::Stale && !refusing {
        return None;
    }
    let mut evidence = Vec::new();
    if binding == RuntimeBinding::Stale {
        evidence.push(format!(
            "the recorded runtime {} is installed but no longer the installation's current one; managed ticks refuse it",
            record.runtime_version.as_deref().unwrap_or("unknown")
        ));
    }
    if refusing
        && let Some(error) = read_bounded_json(&record.directory.join("last-error.json"), uid)
    {
        evidence.push(format!(
            "last tick refused at (ms since epoch) {}: {}",
            last_error_at.unwrap_or(0),
            error
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ));
        evidence.push(match last_pass_at {
            Some(at) => format!("last finished pass at (ms since epoch): {at}"),
            None => "no finished pass is recorded for this plan".into(),
        });
    }
    if let Some(refresh) = read_bounded_json(&record.directory.join("last-refresh.json"), uid)
        && let Some(outcome) = refresh.get("outcome").and_then(Value::as_str)
    {
        evidence.push(format!("last refresh attempt: {outcome}"));
    }
    Some(if binding == RuntimeBinding::Stale {
        RepairAdvice {
            id: "storage.gc-service-runtime-stale",
            reason: "the scheduled GC sweep service is pinned to one exact runtime, and an update selected another one; each tick verifies its runtime as the installation's current one and refuses, so scheduled sweeps have stopped",
            summary: "this repository's scheduled GC sweep service is bound to a runtime that is no longer the current one",
            evidence,
            commands: vec![
                REFRESH_COMMAND.into(),
                "aethyme broker gc service status --json".into(),
            ],
        }
    } else {
        RepairAdvice {
            id: "storage.gc-service-ticks-refusing",
            reason: "the scheduled GC sweep service's last tick refused before sweeping and no pass has finished since, so scheduled sweeps have stopped",
            summary: "this repository's scheduled GC sweep service refuses its ticks",
            evidence,
            commands: vec![
                REFRESH_COMMAND.into(),
                "aethyme broker gc service status --json".into(),
            ],
        }
    })
}

/// What `broker status` should say when the service runs but its passes
/// have reclaimed nothing, read from the plan's files (tests only: the
/// status path loads the plan itself).
#[cfg(test)]
pub(crate) fn reclaim_advice(home: &Path, uuid: &str) -> Option<RepairAdvice> {
    let (plan, _) = load(home, uuid).ok()?;
    reclaim_advice_for_plan(&plan)
}

/// What `broker status` should say for a plan already loaded.
fn reclaim_advice_for_plan(plan: &Plan) -> Option<RepairAdvice> {
    let receipt = read_last_pass(plan).ok().flatten()?;
    reclaim_advice_for(&receipt)
}

fn reclaim_advice_for(receipt: &LastPassReceipt) -> Option<RepairAdvice> {
    if receipt.passes_without_reclaim < UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
        return None;
    }
    let cause = receipt.reclaimed_nothing_because.as_deref()?;
    // Only causes a command can act on: a lane that yielded to the detached
    // worker or was disabled on purpose, and trash rows the proofs keep, are
    // explained in the receipt and need nobody.
    let (reason, command): (&'static str, &str) = match cause {
        "trash_not_draining" => (
            "confirmed checkout trash entries are waiting and the backlog has not shrunk between passes: the paced host deleter is not getting to them",
            "aethyme broker gc trash drain --json",
        ),
        "artifact_lane_budget_spent" => (
            "the artifact cache lane keeps stopping at its budget with work left and reclaims nothing",
            "aethyme broker gc sweep --json",
        ),
        _ => return None,
    };
    let mut evidence = vec![format!(
        "{} consecutive passes reclaimed nothing; recorded cause: {cause}",
        receipt.passes_without_reclaim
    )];
    if let Some(since) = receipt.unreclaimed_since_unix_ms {
        evidence.push(format!(
            "first empty pass started at (ms since epoch): {since}"
        ));
    }
    if let Some(trash) = receipt.trash {
        evidence.push(format!(
            "checkout trash: {} entries recorded, {} deletable, {} unconfirmed ({} stale); held back: {} identity changed, {} failing, {} in use; after a remount: {} rebound, {} refused, {} trash(es) whose rebound rows spanned more than one old device",
            trash.recorded,
            trash.deletable,
            trash.pending,
            trash.stale_pending,
            trash.identity_changed,
            trash.failing,
            trash.in_use,
            trash.rebound_this_pass,
            trash.rebind_refused_this_pass,
            trash.rebind_proven_old_devices_mixed_this_pass
        ));
    }
    if let Some(lane) = &receipt.artifact_lane {
        evidence.push(format!("artifact cache lane: {lane}"));
    }
    Some(RepairAdvice {
        id: "storage.gc-service-reclaiming-nothing",
        reason,
        summary: "this repository's scheduled GC sweep has reclaimed nothing for at least two hours while reclaimable storage remains",
        evidence,
        commands: vec![
            command.to_string(),
            "aethyme broker gc service status --json".into(),
        ],
    })
}

/// `gc service status` retries the bootstrap of a service whose last
/// activation or refresh was never confirmed, under the same proofs as the
/// automatic refresh (marker uuid, verified plan and unit, this repository,
/// runtime present) and only when launchd says the label is not loaded.
fn retry_unconfirmed_load_with(
    home: &Path,
    uuid: &str,
    marker_uuid: &str,
    repository: &Path,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    mut run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> io::Result<Option<Value>> {
    use crate::scheduled_service::launchd::{LabelState, Observation};
    if uuid != marker_uuid {
        return Ok(None);
    }
    let Ok((plan, bytes)) = load(home, uuid) else {
        return Ok(None);
    };
    if plan.repository != repository || !plan.router.exists() {
        return Ok(None);
    }
    if !read_control(&plan)
        .ok()
        .flatten()
        .is_some_and(|control| load_unconfirmed(&control))
    {
        return Ok(None);
    }
    let _span = crate::phase_telemetry::span("gc_service_load_retry");
    let _claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(home, uuid)?.1 != bytes {
        return Err(invalid(
            "GC service installation changed while claiming a retry",
        ));
    }
    let state = label_state(plan.uid, &plan.label).unwrap_or(LabelState::Unknown);
    let receipt = |scheduler_state: &str, operation_result: &str| -> io::Result<ControlReceipt> {
        Ok(ControlReceipt {
            schema: CONTROL_SCHEMA.to_string(),
            plan_digest: plan.digest.clone(),
            generation: plan.generation.clone(),
            action: "activate".to_string(),
            scheduler_state: scheduler_state.to_string(),
            operation_result: operation_result.to_string(),
            observed_at_unix_ms: now_unix_ms()?,
        })
    };
    match state {
        LabelState::Unknown => {
            return Ok(Some(
                json!({"retried": false, "scheduler_state": "unknown"}),
            ));
        }
        LabelState::Loaded => {
            // Loaded after all: record the observation so the advice clears.
            write_control(&plan, &receipt("loaded", "observed_loaded")?)?;
            return Ok(Some(json!({"retried": false, "scheduler_state": "loaded"})));
        }
        LabelState::NotLoaded => {}
    }
    write_control(&plan, &receipt("unknown", "attempting")?)?;
    let observation = run(&[
        "bootstrap".to_string(),
        format!("gui/{}", plan.uid),
        plan.unit_path.to_string_lossy().into_owned(),
    ])?;
    let (scheduler_state, operation_result) = match observation {
        Observation::Success => ("loaded", "acknowledged"),
        Observation::Refused => ("unknown", "refused"),
        Observation::Unknown => ("unknown", "unknown"),
    };
    write_control(&plan, &receipt(scheduler_state, operation_result)?)?;
    crate::phase_telemetry::add("gc_service_load_retried", Duration::ZERO);
    Ok(Some(json!({
        "retried": true,
        "scheduler_state": scheduler_state,
        "operation_result": operation_result
    })))
}

/// Record why a managed tick refused to run, beside `last-pass.json`, so a
/// failing service is not silent (its output goes to /dev/null).
#[cfg(target_os = "macos")]
pub(crate) fn record_tick_failure(error: &str) {
    let Ok(uuid) = std::env::var(SERVICE_ENV_UUID) else {
        return;
    };
    let generation = std::env::var(SERVICE_ENV_GENERATION).ok();
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    crate::warn_unrecorded(
        "record the GC service tick failure",
        write_tick_failure(&home, &uuid, uid, generation.as_deref(), error),
    );
}

/// Record that a managed tick started, before it touches the repository or
/// its pool volumes, so a tick that then blocks is visible (its output goes
/// to /dev/null and it may never get to write a pass or an error).
#[cfg(target_os = "macos")]
pub(crate) fn record_tick_started() {
    let Ok(uuid) = std::env::var(SERVICE_ENV_UUID) else {
        return;
    };
    let generation = std::env::var(SERVICE_ENV_GENERATION).ok();
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    crate::warn_unrecorded(
        "record the GC service tick start",
        write_tick_started(
            &home,
            &uuid,
            uid,
            generation.as_deref(),
            std::process::id(),
            crate::session_holder::own_start_epoch_ms(),
        ),
    );
}

fn write_tick_started(
    home: &Path,
    uuid: &str,
    uid: u32,
    generation: Option<&str>,
    pid: u32,
    process_started_at_unix_ms: Option<i64>,
) -> io::Result<()> {
    crate::store::repository_identity::validate_uuid_v4(uuid).map_err(io::Error::other)?;
    let home = absolute_directory(home)?;
    let directory = expected_directory(&home, uuid);
    crate::pr_watch_service_install::lifecycle::check_directories(&home, &directory, uid, true)?;
    let receipt = json!({
        "schema": STARTED_SCHEMA,
        "repository_uuid": uuid,
        "generation": generation.filter(|value| valid_hex_digest(value)),
        "pid": pid,
        "process_started_at_unix_ms": process_started_at_unix_ms,
        "started_at_unix_ms": now_unix_ms()?,
    });
    let bytes = serde_json::to_vec(&receipt).map_err(io::Error::other)?;
    write_bounded_receipt(&directory, TICK_STARTED_RECEIPT, &bytes)
}

fn write_tick_failure(
    home: &Path,
    uuid: &str,
    uid: u32,
    generation: Option<&str>,
    error: &str,
) -> io::Result<()> {
    crate::store::repository_identity::validate_uuid_v4(uuid).map_err(io::Error::other)?;
    let home = absolute_directory(home)?;
    let directory = expected_directory(&home, uuid);
    crate::pr_watch_service_install::lifecycle::check_directories(&home, &directory, uid, true)?;
    let receipt = json!({
        "schema": ERROR_SCHEMA,
        "repository_uuid": uuid,
        "generation": generation.filter(|value| valid_hex_digest(value)),
        "observed_at_unix_ms": now_unix_ms()?,
        "error": bounded_error(error),
    });
    let bytes = serde_json::to_vec(&receipt).map_err(io::Error::other)?;
    write_bounded_receipt(&directory, "last-error.json", &bytes)?;
    crate::phase_telemetry::add("gc_service_tick_refused", Duration::ZERO);
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn control_home() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("HOME is required for GC service control"))?;
    absolute_directory(&home)
}

#[cfg(target_os = "macos")]
pub(crate) fn uuid_for_current_repository() -> io::Result<String> {
    current_repository().map(|(_, uuid)| uuid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduled_service::launchd::Observation;
    use std::os::unix::fs::PermissionsExt;

    fn fixture() -> (tempfile::TempDir, Plan) {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let repo = temp.path().join("repo");
        let version_directory = temp
            .path()
            .join("install/.aethyme-managed/versions/v0.8.50-test");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&version_directory).unwrap();
        let router = version_directory.join("aethyme");
        let engine = version_directory.join("aethyme-engine-cli");
        fs::write(&router, b"router fixture").unwrap();
        fs::write(&engine, b"engine fixture").unwrap();
        fs::set_permissions(&router, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o700)).unwrap();
        let managed_root = temp.path().join("install/.aethyme-managed");
        let runtime = RuntimePair {
            managed_root,
            version_directory,
            runtime_version: "0.8.50".into(),
            runtime_build_identity: "0.8.50 (build_revision=fixture)".into(),
            router: router.clone(),
            engine: engine.clone(),
            router_sha256: binary_digest(&router).unwrap(),
            engine_sha256: binary_digest(&engine).unwrap(),
        };
        let plan = Plan::from_runtime(
            &repo,
            "123e4567-e89b-42d3-a456-426614174000",
            &home,
            // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
            unsafe { libc::geteuid() },
            &runtime,
        )
        .unwrap();
        (temp, plan)
    }

    fn install_fixture(plan: &Plan) {
        install_exact_plan_files(plan).unwrap();
    }

    #[test]
    fn the_sweep_runs_with_a_path_that_reaches_homebrew_jj() {
        // launchd's default search path has no Homebrew directory, so a
        // unit without its own PATH could not start `jj`, and every jj
        // cleanup lane failed with ENOENT when the scheduled sweep ran.
        let (_temp, plan) = fixture();
        let path = plan
            .unit
            .split("<key>PATH</key><string>")
            .nth(1)
            .and_then(|rest| rest.split("</string>").next())
            .expect("the unit sets PATH");
        let directories: Vec<&str> = path.split(':').collect();
        for required in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
            assert!(
                directories.contains(&required),
                "{required} missing from {path}"
            );
        }
    }

    #[test]
    fn plan_digest_binds_both_binaries_and_fixed_public_tick() {
        let (_temp, plan) = fixture();
        assert_eq!(plan.interval_seconds, 900);
        assert!(plan.unit.contains("<string>broker</string><string>gc</string><string>sweep</string><string>--json</string>"));
        assert!(plan.unit.contains("<key>RunAtLoad</key><false/>"));
        assert!(
            plan.unit
                .contains("<key>AETHYME_GC_SWEEP_SERVICE_GENERATION</key>")
        );
        assert_eq!(plan.router_sha256.len(), 64);
        assert_eq!(plan.engine_sha256.len(), 64);
        let encoded = serde_json::to_vec(&plan).unwrap();
        validate_plan(&plan, &encoded, &plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let mut changed = plan.clone();
        let replacement = if changed.engine_sha256.starts_with('0') {
            "1"
        } else {
            "0"
        };
        changed.engine_sha256.replace_range(0..1, replacement);
        assert!(
            validate_plan(
                &changed,
                &serde_json::to_vec(&changed).unwrap(),
                &plan.home,
                &plan.repository_uuid,
                plan.uid
            )
            .is_err()
        );
    }

    #[test]
    fn service_install_is_inert_and_uninstall_requires_acknowledged_deactivation() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let mut calls = 0;
        assert!(uninstall_loaded(&plan, &serde_json::to_vec(&plan).unwrap()).is_err());
        let result = control_with(
            &plan.home,
            &plan.repository_uuid,
            "deactivate",
            Some(&plan.digest),
            |args| {
                calls += 1;
                assert_eq!(args[0], "bootout");
                Ok(Observation::Success)
            },
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(result["scheduler_state"], "unloaded");
        let result = uninstall_loaded(&plan, &serde_json::to_vec(&plan).unwrap()).unwrap();
        assert_eq!(result["installed_files_removed"], true);
        assert!(!plan.unit_path.exists());
        assert!(!plan.directory.join("plan.json").exists());
    }

    #[test]
    fn unsafe_receipts_and_unacknowledged_deactivation_are_not_absence() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        assert!(read_control(&plan).unwrap().is_none());
        fs::create_dir(plan.directory.join("control.json")).unwrap();
        assert!(read_control(&plan).is_err());
        fs::remove_dir(plan.directory.join("control.json")).unwrap();
        let result = control_with(
            &plan.home,
            &plan.repository_uuid,
            "deactivate",
            Some(&plan.digest),
            |_| Ok(Observation::Unknown),
        )
        .unwrap();
        assert_eq!(result["scheduler_state"], "unknown");
        assert!(uninstall_loaded(&plan, &serde_json::to_vec(&plan).unwrap()).is_err());
        assert!(plan.unit_path.exists());
        assert!(install(&plan, "different-digest").is_err());
    }

    #[test]
    fn tick_receipts_are_bounded_and_do_not_claim_backlog_delivery() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_last_pass(&plan, 1, None, Some(&"x".repeat(32_768))).unwrap();
        assert!(fs::metadata(&plan.receipt_path).unwrap().len() <= MAX_RECEIPT_BYTES as u64);
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.outcome, "error");
        assert_eq!(receipt.error.unwrap().len(), 256);
        assert!(receipt.directories_reclaimed.is_none());
        let report = crate::ArtifactSweepReport {
            at_ms: 1,
            scope: "inline".into(),
            directories_reclaimed: 0,
            entries_reclaimed: 0,
            observed_logical_file_bytes: 0,
            preparation_cache_bytes_reclaimed: 0,
            bytes_accounting_complete: true,
            blockers: crate::ArtifactSweepBlockerSummary::default(),
            headroom_threshold_bytes: crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
            complete: false,
            budget_ms: 250,
            disk_pressured: false,
            legacy_unscoped_state: crate::ArtifactSweepLegacyUnscopedState::UnknownPending,
            artifact_lane: crate::ArtifactSweepLane::Ran,
            checkout_trash: crate::CheckoutTrashBacklog::default(),
            auto_cleanup: None,
        };
        write_last_pass(&plan, 2, Some(&report), None).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(
            receipt.legacy_unscoped_state.as_deref(),
            Some("unknown_pending")
        );
        assert_eq!(receipt.outcome, "sweep_paused");
    }

    fn empty_pass(
        lane: crate::ArtifactSweepLane,
        trash: crate::CheckoutTrashBacklog,
    ) -> crate::ArtifactSweepReport {
        crate::ArtifactSweepReport {
            at_ms: 1,
            scope: "drain".into(),
            directories_reclaimed: 0,
            entries_reclaimed: 0,
            observed_logical_file_bytes: 0,
            preparation_cache_bytes_reclaimed: 0,
            bytes_accounting_complete: true,
            blockers: crate::ArtifactSweepBlockerSummary::default(),
            headroom_threshold_bytes: crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
            complete: false,
            budget_ms: 5000,
            disk_pressured: false,
            legacy_unscoped_state: crate::ArtifactSweepLegacyUnscopedState::Clear,
            artifact_lane: lane,
            checkout_trash: trash,
            auto_cleanup: None,
        }
    }

    /// Entries that leave the deletable backlog by changing identity,
    /// reaching the failure cap or being in use are held back, never counted
    /// as drained: a backlog that only lost such entries is not draining,
    /// even when its oldest entry moved forward.
    #[test]
    fn entries_held_back_are_not_counted_as_drained() {
        let previous = trash(20, Some(5), 0);
        let held = crate::CheckoutTrashBacklog {
            identity_changed: 3,
            identity_changed_device: 3,
            failing: 2,
            in_use: 1,
            ..trash(14, Some(9), 0)
        };
        let drain = trash_drain_since(Some(&previous), &held).unwrap();
        assert_eq!(drain.entries, 0, "{drain:?}");
        assert_eq!(drain.held_back, 6, "{drain:?}");
        assert!(!drain.draining, "{drain:?}");

        let deleted_too = crate::CheckoutTrashBacklog {
            deletable: 10,
            ..held
        };
        let drain = trash_drain_since(Some(&previous), &deleted_too).unwrap();
        assert_eq!(drain.entries, 4, "{drain:?}");
        assert!(drain.draining);

        // Entries already held back at the previous pass are not new.
        let drain = trash_drain_since(Some(&held), &held).unwrap();
        assert_eq!((drain.entries, drain.held_back), (0, 0));
    }

    /// Confirmed entries whose identity changed neither count as deletable
    /// nor raise the stalled-deleter advice once everything else drained:
    /// the receipt names them as the cause and stays silent.
    #[test]
    fn identity_changed_entries_are_explained_but_never_advised() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let kept = crate::CheckoutTrashBacklog {
            recorded: 18,
            identity_changed: 18,
            identity_changed_device: 18,
            ..crate::CheckoutTrashBacklog::default()
        };
        let mut finished = empty_pass(crate::ArtifactSweepLane::Ran, kept);
        finished.complete = true;
        for pass in 0..=UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
            write_last_pass(&plan, 1 + pass, Some(&finished), None).unwrap();
        }
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert!(receipt.passes_without_reclaim > UNRECLAIMED_PASSES_ADVICE_THRESHOLD);
        assert_eq!(
            receipt.reclaimed_nothing_because.as_deref(),
            Some("trash_entries_identity_changed")
        );
        assert_eq!(receipt.trash.unwrap().identity_changed, 18);
        assert!(reclaim_advice(&plan.home, &plan.repository_uuid).is_none());
    }

    /// Every pass says per lane what it found, and a pass that reclaimed
    /// nothing records the one cause; the run of empty passes survives a
    /// failed pass and ends at the first pass that reclaims.
    #[test]
    fn receipts_explain_empty_passes_and_count_them() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let yielded = empty_pass(
            crate::ArtifactSweepLane::GcLockHeld,
            crate::CheckoutTrashBacklog::default(),
        );
        write_last_pass(&plan, 10, Some(&yielded), None).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.artifact_lane.as_deref(), Some("gc_lock_held"));
        assert_eq!(
            receipt.reclaimed_nothing_because.as_deref(),
            Some("artifact_lane_yielded_to_worker")
        );
        assert_eq!(receipt.passes_without_reclaim, 1);
        assert_eq!(receipt.unreclaimed_since_unix_ms, Some(10));

        let stuck = crate::CheckoutTrashBacklog {
            recorded: 200,
            pending: 180,
            stale_pending: 180,
            deletable: 20,
            ..crate::CheckoutTrashBacklog::default()
        };
        write_last_pass(
            &plan,
            20,
            Some(&empty_pass(crate::ArtifactSweepLane::Ran, stuck)),
            None,
        )
        .unwrap();
        write_last_pass(&plan, 30, None, Some("broker open failed")).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.outcome, "error");
        assert_eq!(
            receipt.passes_without_reclaim, 2,
            "a failed pass keeps the run"
        );
        assert_eq!(receipt.unreclaimed_since_unix_ms, Some(10));

        let confirming = crate::CheckoutTrashBacklog {
            confirmed_this_pass: 180,
            deletable: 200,
            ..crate::CheckoutTrashBacklog::default()
        };
        write_last_pass(
            &plan,
            40,
            Some(&empty_pass(crate::ArtifactSweepLane::Ran, confirming)),
            None,
        )
        .unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.passes_without_reclaim, 0);
        assert_eq!(receipt.unreclaimed_since_unix_ms, None);
        assert_eq!(receipt.reclaimed_nothing_because, None);
        assert_eq!(receipt.trash.unwrap().confirmed_this_pass, 180);
        assert!(fs::metadata(&plan.receipt_path).unwrap().len() <= MAX_RECEIPT_BYTES as u64);
    }

    fn trash(deletable: usize, oldest: Option<i64>, stale: usize) -> crate::CheckoutTrashBacklog {
        crate::CheckoutTrashBacklog {
            recorded: deletable + stale,
            deletable,
            pending: stale,
            stale_pending: stale,
            oldest_deletable_created_ms: oldest,
            ..crate::CheckoutTrashBacklog::default()
        }
    }

    /// `broker status` speaks only after the threshold of empty passes, for
    /// a deleter that is not getting through confirmed trash; that cause
    /// wins over a lane that yielded to the detached worker.
    #[test]
    fn status_advice_names_a_stalled_deleter_after_two_hours_of_empty_passes() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let stalled = trash(20, Some(5), 0);
        for pass in 0..UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
            assert!(
                reclaim_advice(&plan.home, &plan.repository_uuid).is_none(),
                "no advice before the threshold (pass {pass})"
            );
            write_last_pass(
                &plan,
                100 + pass,
                Some(&empty_pass(crate::ArtifactSweepLane::GcLockHeld, stalled)),
                None,
            )
            .unwrap();
        }
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(
            receipt.reclaimed_nothing_because.as_deref(),
            Some("trash_not_draining")
        );
        assert_eq!(receipt.trash_entries_drained, Some(0));
        let advice = reclaim_advice(&plan.home, &plan.repository_uuid).expect("advice");
        assert_eq!(advice.id, "storage.gc-service-reclaiming-nothing");
        assert_eq!(advice.commands[0], "aethyme broker gc trash drain --json");
    }

    /// Trash rows the proofs keep (identity changed, session in use) are
    /// never advised, and do not hide the lane that actually blocked.
    #[test]
    fn rows_the_proofs_keep_are_explained_but_never_advised() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let kept = trash(0, None, 30);
        write_last_pass(
            &plan,
            1,
            Some(&empty_pass(crate::ArtifactSweepLane::GcLockHeld, kept)),
            None,
        )
        .unwrap();
        assert_eq!(
            read_last_pass(&plan)
                .unwrap()
                .unwrap()
                .reclaimed_nothing_because
                .as_deref(),
            Some("artifact_lane_yielded_to_worker")
        );
        let mut finished = empty_pass(crate::ArtifactSweepLane::Ran, kept);
        finished.complete = true;
        for pass in 0..UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
            write_last_pass(&plan, 2 + pass, Some(&finished), None).unwrap();
        }
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert!(receipt.passes_without_reclaim > UNRECLAIMED_PASSES_ADVICE_THRESHOLD);
        assert_eq!(
            receipt.reclaimed_nothing_because.as_deref(),
            Some("trash_entries_kept_by_proofs")
        );
        assert!(reclaim_advice(&plan.home, &plan.repository_uuid).is_none());
    }

    /// While the paced deleter works through the backlog (fewer deletable
    /// entries, or the oldest one moving forward), passes count as
    /// reclaiming and nothing says the deleter is stalled.
    #[test]
    fn a_shrinking_backlog_counts_as_reclaim() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let mut deletable = 200;
        write_last_pass(
            &plan,
            1,
            Some(&empty_pass(
                crate::ArtifactSweepLane::GcLockHeld,
                trash(deletable, Some(10), 0),
            )),
            None,
        )
        .unwrap();
        for pass in 0..UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
            deletable -= 10;
            write_last_pass(
                &plan,
                2 + pass,
                Some(&empty_pass(
                    crate::ArtifactSweepLane::GcLockHeld,
                    trash(deletable, Some(10), 0),
                )),
                None,
            )
            .unwrap();
            let receipt = read_last_pass(&plan).unwrap().unwrap();
            assert_eq!(receipt.passes_without_reclaim, 0, "pass {pass}");
            assert_eq!(receipt.trash_entries_drained, Some(10));
            assert_eq!(receipt.reclaimed_nothing_because, None);
        }
        // Same count, but the oldest entry moved forward: still draining.
        write_last_pass(
            &plan,
            50,
            Some(&empty_pass(
                crate::ArtifactSweepLane::GcLockHeld,
                trash(deletable, Some(11), 0),
            )),
            None,
        )
        .unwrap();
        assert_eq!(
            read_last_pass(&plan)
                .unwrap()
                .unwrap()
                .passes_without_reclaim,
            0
        );
        assert!(reclaim_advice(&plan.home, &plan.repository_uuid).is_none());
    }

    /// A receipt an older binary wrote, without the per-lane fields, still
    /// reads.
    #[test]
    fn receipts_without_per_lane_fields_still_read() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let old = json!({
            "schema": RECEIPT_SCHEMA,
            "repository_uuid": plan.repository_uuid,
            "generation": plan.generation,
            "started_at_unix_ms": 1,
            "finished_at_unix_ms": 2,
            "outcome": "sweep_paused",
            "directories_reclaimed": 0,
            "budget_ms": 5000,
            "disk_pressured": false,
            "legacy_unscoped_state": "unknown_pending",
            "error": null
        });
        fs::write(&plan.receipt_path, serde_json::to_vec(&old).unwrap()).unwrap();
        fs::set_permissions(&plan.receipt_path, fs::Permissions::from_mode(0o600)).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.passes_without_reclaim, 0);
        assert!(receipt.trash.is_none());
        write_last_pass(
            &plan,
            3,
            Some(&empty_pass(
                crate::ArtifactSweepLane::GcLockHeld,
                crate::CheckoutTrashBacklog::default(),
            )),
            None,
        )
        .unwrap();
        assert_eq!(
            read_last_pass(&plan)
                .unwrap()
                .unwrap()
                .passes_without_reclaim,
            1
        );
    }

    use crate::scheduled_service::launchd::LabelState;

    /// Leave an older installation's record in place of `plan`'s: a plan
    /// file naming another digest and a runtime at `router`, and, when
    /// `unit` is set, a unit file with other content.
    fn stale_record(plan: &Plan, router: &Path, unit: bool) {
        install_fixture(plan);
        let old = json!({
            "schema": PLAN_SCHEMA,
            "digest": "0".repeat(64),
            "runtime_version": "0.8.65",
            "router": router,
        });
        let path = plan.directory.join("plan.json");
        fs::remove_file(&path).unwrap();
        fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::remove_file(&plan.unit_path).unwrap();
        if unit {
            fs::write(&plan.unit_path, b"<plist>old</plist>").unwrap();
            fs::set_permissions(&plan.unit_path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    fn archived_plans(plan: &Plan) -> Vec<PathBuf> {
        fs::read_dir(plan.directory.join(RECORD_ARCHIVE_DIRECTORY))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path().join("plan.json"))
                    .filter(|path| path.is_file())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn status_reports_a_record_whose_unit_and_runtime_are_gone() {
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let result =
            control_dead_record(&plan.home, &plan.repository_uuid, "status", None, |_, _| {
                Ok(LabelState::NotLoaded)
            })
            .unwrap()
            .unwrap();
        assert_eq!(result["installation_state"], "stale_record");
        assert_eq!(result["record"]["unit_file"], "missing");
        assert_eq!(result["record"]["recorded_runtime_present"], false);
        assert_eq!(result["record"]["recorded_runtime_version"], "0.8.65");
        assert_eq!(result["record"]["scheduler_state"], "not_loaded");
        assert_eq!(
            result["record"]["replaceable_because"],
            "unit_file_missing_and_label_not_loaded"
        );
        // An installation with its unit is not a stale record.
        let (_other, installed) = fixture();
        install_fixture(&installed);
        assert!(
            control_dead_record(
                &installed.home,
                &installed.repository_uuid,
                "status",
                None,
                |_, _| Ok(LabelState::NotLoaded),
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn install_replaces_only_a_provably_dead_record_and_archives_it() {
        // Unit gone, label unknown: no proof, the record stays.
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        assert!(install_replacing_dead_record(&plan, |_, _| Ok(LabelState::Unknown)).is_err());
        assert!(archived_plans(&plan).is_empty());
        // Unit gone, label not loaded: archived, then the new plan installed.
        let (created, archive) =
            install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).unwrap();
        assert!(archive.unwrap().join("plan.json").is_file());
        assert_eq!(archived_plans(&plan).len(), 1);
        assert!(created.contains(&plan.unit_path), "{created:?}");
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(&plan).unwrap()
        );

        // A loaded, different service is never replaced.
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), true);
        assert!(install_replacing_dead_record(&plan, |_, _| Ok(LabelState::Loaded)).is_err());
        assert_eq!(fs::read(&plan.unit_path).unwrap(), b"<plist>old</plist>");

        // Its unit in place but its runtime gone, and not loaded: the old
        // unit leaves LaunchAgents for the archive and the new one goes in.
        let (created, archive) =
            install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).unwrap();
        assert!(archive.unwrap().join("unit.plist").is_file());
        assert_eq!(fs::read(&plan.unit_path).unwrap(), plan.unit.as_bytes());
        assert!(created.contains(&plan.unit_path), "{created:?}");

        // Its unit and runtime in place, not loaded: not proven dead.
        let (_temp, plan) = fixture();
        stale_record(&plan, &plan.router, true);
        assert!(install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).is_err());
    }

    #[test]
    fn uninstall_finishes_removing_a_dead_record() {
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let old_digest = "0".repeat(64);
        // The exact recorded digest is required.
        assert!(
            control_dead_record(
                &plan.home,
                &plan.repository_uuid,
                "uninstall",
                Some(&plan.digest),
                |_, _| Ok(LabelState::NotLoaded),
            )
            .is_err()
        );
        // Launchd must confirm the label is not loaded.
        assert!(
            control_dead_record(
                &plan.home,
                &plan.repository_uuid,
                "uninstall",
                Some(&old_digest),
                |_, _| Ok(LabelState::Unknown),
            )
            .is_err()
        );
        assert!(plan.directory.join("plan.json").is_file());
        let result = control_dead_record(
            &plan.home,
            &plan.repository_uuid,
            "uninstall",
            Some(&old_digest),
            |_, _| Ok(LabelState::NotLoaded),
        )
        .unwrap()
        .unwrap();
        assert_eq!(result["installed_files_removed"], true);
        assert!(!plan.directory.join("plan.json").exists());
        assert_eq!(archived_plans(&plan).len(), 1);
    }

    #[test]
    fn plan_reports_a_replaceable_record() {
        let (temp, plan) = fixture();
        assert!(
            existing_installation_with(&plan, |_, _| Ok(LabelState::NotLoaded))
                .unwrap()
                .is_none()
        );
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let existing = existing_installation_with(&plan, |_, _| Ok(LabelState::NotLoaded))
            .unwrap()
            .unwrap();
        assert_eq!(existing["replaceable"], true);
        assert_eq!(existing["recorded_plan_digest"], "0".repeat(64));
    }

    #[test]
    fn label_state_maps_print_exits_and_needs_both_domains_for_not_loaded() {
        use crate::scheduled_service::launchd::{combine_domains, print_exit_state};
        assert_eq!(print_exit_state(Some(0)), LabelState::Loaded);
        assert_eq!(print_exit_state(Some(113)), LabelState::NotLoaded);
        assert_eq!(print_exit_state(Some(1)), LabelState::Unknown);
        assert_eq!(print_exit_state(Some(5)), LabelState::Unknown);
        assert_eq!(print_exit_state(None), LabelState::Unknown);
        let states = [
            LabelState::Loaded,
            LabelState::NotLoaded,
            LabelState::Unknown,
        ];
        for gui in states {
            for user in states {
                let expected = if gui == LabelState::Loaded || user == LabelState::Loaded {
                    LabelState::Loaded
                } else if gui == LabelState::NotLoaded && user == LabelState::NotLoaded {
                    LabelState::NotLoaded
                } else {
                    LabelState::Unknown
                };
                assert_eq!(combine_domains(gui, user), expected, "{gui:?} {user:?}");
            }
        }
    }

    /// The wedge a crash between the unit and plan moves used to leave: a
    /// unit with no plan. Status reports it, install replaces it, and
    /// uninstall removes it with the unit's digest, once launchd says the
    /// label is not loaded.
    #[test]
    fn a_unit_without_its_plan_is_a_recoverable_stale_record() {
        let (_temp, plan) = fixture();
        stale_record(&plan, &plan.router, true);
        fs::remove_file(plan.directory.join("plan.json")).unwrap();
        let result =
            control_dead_record(&plan.home, &plan.repository_uuid, "status", None, |_, _| {
                Ok(LabelState::NotLoaded)
            })
            .unwrap()
            .unwrap();
        assert_eq!(result["installation_state"], "stale_record");
        assert_eq!(result["record"]["plan_file"], "missing");
        assert_eq!(
            result["record"]["replaceable_because"],
            "plan_missing_and_label_not_loaded"
        );
        let unit_digest = digest(b"<plist>old</plist>");
        assert_eq!(result["record"]["recorded_unit_digest"], unit_digest);
        // Unknown: nothing moves.
        assert!(
            control_dead_record(
                &plan.home,
                &plan.repository_uuid,
                "uninstall",
                Some(&unit_digest),
                |_, _| Ok(LabelState::Unknown),
            )
            .is_err()
        );
        assert!(plan.unit_path.is_file());
        // Install replaces it once launchd confirms the label is unloaded.
        let (created, archive) =
            install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).unwrap();
        assert!(archive.unwrap().join("unit.plist").is_file());
        assert!(created.contains(&plan.unit_path), "{created:?}");

        // Uninstall finishes removing the same wedge, confirmed by unit digest.
        let (_temp, plan) = fixture();
        stale_record(&plan, &plan.router, true);
        fs::remove_file(plan.directory.join("plan.json")).unwrap();
        assert!(
            control_dead_record(
                &plan.home,
                &plan.repository_uuid,
                "uninstall",
                Some(&"0".repeat(64)),
                |_, _| Ok(LabelState::NotLoaded),
            )
            .is_err()
        );
        let result = control_dead_record(
            &plan.home,
            &plan.repository_uuid,
            "uninstall",
            Some(&unit_digest),
            |_, _| Ok(LabelState::NotLoaded),
        )
        .unwrap()
        .unwrap();
        assert_eq!(result["installed_files_removed"], true);
        assert!(!plan.unit_path.exists());
    }

    #[test]
    fn install_decides_under_the_installer_claim() {
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let held =
            crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid).unwrap();
        let mut asked = false;
        let error = install_replacing_dead_record(&plan, |_, _| {
            asked = true;
            Ok(LabelState::NotLoaded)
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
        assert!(!asked, "launchd must not be asked before the claim is held");
        assert!(archived_plans(&plan).is_empty());
        drop(held);
        install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).unwrap();
        assert_eq!(archived_plans(&plan).len(), 1);
    }

    #[test]
    fn archives_are_pruned_to_the_newest_five_numeric_names() {
        let (temp, plan) = fixture();
        let archives = plan.directory.join(RECORD_ARCHIVE_DIRECTORY);
        install_fixture(&plan);
        fs::create_dir(&archives).unwrap();
        for stamp in [10_u64, 20, 30, 40, 50] {
            fs::create_dir(archives.join(stamp.to_string())).unwrap();
        }
        fs::create_dir(archives.join("notes")).unwrap();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let newest = archive_record(&record).unwrap();
        let mut names: Vec<String> = fs::read_dir(&archives)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let newest = newest.file_name().unwrap().to_string_lossy().into_owned();
        let mut expected = vec!["20", "30", "40", "50", "notes", newest.as_str()];
        expected.sort();
        assert_eq!(names, expected);
    }

    #[test]
    fn archiving_refuses_a_symlinked_archive_directory_or_unit() {
        use std::os::unix::fs::symlink;
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let elsewhere = temp.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        symlink(&elsewhere, plan.directory.join(RECORD_ARCHIVE_DIRECTORY)).unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert!(archive_record(&record).is_err());
        assert!(plan.directory.join("plan.json").is_file());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);

        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let target = temp.path().join("foreign.plist");
        fs::write(&target, b"foreign").unwrap();
        symlink(&target, &plan.unit_path).unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert!(record.unit_present);
        assert!(archive_record(&record).is_err());
        assert!(plan.directory.join("plan.json").is_file());
        assert_eq!(fs::read(&target).unwrap(), b"foreign");
    }

    #[test]
    fn a_cross_volume_unit_move_copies_syncs_then_removes() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("unit.plist");
        let destination = temp.path().join("archived.plist");
        fs::write(&source, b"unit bytes").unwrap();
        move_file_with(&source, &destination, |_, _| {
            Err(io::Error::from_raw_os_error(libc::EXDEV))
        })
        .unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(&destination).unwrap(), b"unit bytes");
        // Any other rename failure leaves the source where it was.
        fs::write(&source, b"unit bytes").unwrap();
        assert!(
            move_file_with(&source, &temp.path().join("other"), |_, _| {
                Err(io::Error::from_raw_os_error(libc::EACCES))
            })
            .is_err()
        );
        assert!(source.is_file());
    }

    /// A newer runtime pair beside the fixture's, as an update installs it.
    fn newer_runtime(plan: &Plan) -> RuntimePair {
        let version_directory = plan.managed_root.join("versions/v0.8.51-test");
        fs::create_dir_all(&version_directory).unwrap();
        let router = version_directory.join("aethyme");
        let engine = version_directory.join("aethyme-engine-cli");
        fs::write(&router, b"newer router fixture").unwrap();
        fs::write(&engine, b"newer engine fixture").unwrap();
        fs::set_permissions(&router, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o700)).unwrap();
        RuntimePair {
            managed_root: plan.managed_root.clone(),
            version_directory,
            runtime_version: "0.8.51".into(),
            runtime_build_identity: "0.8.51 (build_revision=fixture)".into(),
            router_sha256: binary_digest(&router).unwrap(),
            engine_sha256: binary_digest(&engine).unwrap(),
            router,
            engine,
        }
    }

    fn refreshed_plan(plan: &Plan, runtime: &RuntimePair) -> Plan {
        Plan::from_runtime(
            &plan.repository,
            &plan.repository_uuid,
            &plan.home,
            plan.uid,
            runtime,
        )
        .unwrap()
    }

    fn assert_unchanged(plan: &Plan) {
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(plan).unwrap()
        );
        assert_eq!(fs::read(&plan.unit_path).unwrap(), plan.unit.as_bytes());
        assert!(archived_plans(plan).is_empty());
    }

    #[test]
    fn refresh_of_a_loaded_service_republishes_and_rebootstraps_it() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let fresh = refreshed_plan(&plan, &runtime);
        let mut calls: Vec<Vec<String>> = Vec::new();
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, label| {
                assert_eq!(label, plan.label);
                Ok(LabelState::Loaded)
            },
            |args| {
                calls.push(args.to_vec());
                Ok(Observation::Success)
            },
        );
        assert_eq!(outcome.outcome, "refreshed_and_reloaded", "{outcome:?}");
        assert_eq!(outcome.scheduler_state, "loaded");
        assert!(!outcome.keep_previous_runtime);
        assert_eq!(outcome.plan_digest.as_deref(), Some(fresh.digest.as_str()));
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0],
            [
                "bootout".to_string(),
                format!("gui/{}/{}", plan.uid, plan.label)
            ]
        );
        assert_eq!(calls[1][0], "bootstrap");
        assert_eq!(calls[1][2], fresh.unit_path.to_string_lossy());
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(&fresh).unwrap()
        );
        assert_eq!(fs::read(&plan.unit_path).unwrap(), fresh.unit.as_bytes());
        let archive = outcome.archived_to.clone().unwrap();
        assert_eq!(
            fs::read(archive.join("plan.json")).unwrap(),
            serde_json::to_vec(&plan).unwrap()
        );
        assert_eq!(
            fs::read(archive.join("unit.plist")).unwrap(),
            plan.unit.as_bytes()
        );
        let control = read_control(&fresh).unwrap().unwrap();
        assert_eq!(control.action, "refresh");
        assert_eq!(control.scheduler_state, "loaded");
        assert_eq!(control.operation_result, "acknowledged");
        let receipt =
            read_bounded_json(&plan.directory.join("last-refresh.json"), plan.uid).unwrap();
        assert_eq!(receipt["outcome"], "refreshed_and_reloaded");
        // The refreshed record loads and is current: a second refresh is a no-op.
        let again = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| panic!("launchd is not asked about a current record"),
            |_| panic!("launchctl is not run for a current record"),
        );
        assert_eq!(again.outcome, "already_current");
    }

    #[test]
    fn refresh_of_an_unloaded_service_republishes_without_launchctl() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let fresh = refreshed_plan(&plan, &runtime);
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded", "{outcome:?}");
        assert!(!outcome.keep_previous_runtime);
        assert_eq!(fs::read(&plan.unit_path).unwrap(), fresh.unit.as_bytes());
        assert_eq!(archived_plans(&plan).len(), 1);
        assert!(read_control(&fresh).unwrap().is_none());
    }

    #[test]
    fn refresh_with_an_unknown_label_changes_nothing_and_keeps_the_old_bundle() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.51-test"),
            || Ok(runtime.clone()),
            |_, _| Ok(LabelState::Unknown),
            |_| panic!("nothing is run without launchd's answer"),
        );
        assert_eq!(report.outcomes.len(), 1);
        assert_eq!(report.outcomes[0].outcome, "label_state_unknown");
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
        // The attempt is recorded beside the plan.
        let receipt =
            read_bounded_json(&plan.directory.join("last-refresh.json"), plan.uid).unwrap();
        assert_eq!(receipt["outcome"], "label_state_unknown");
    }

    #[test]
    fn update_refresh_skips_services_bound_to_the_bundle_it_selected() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        // Reinstalling the bundle the service already runs: nothing to do.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.50-test"),
            || panic!("no runtime is resolved when no service needs it"),
            |_, _| panic!("launchd is not asked"),
            |_| panic!("launchctl is not run"),
        );
        assert!(report.outcomes.is_empty());
        assert!(report.protected_bundles.is_empty());
        // Another installation's services are never touched.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.home.join("other-install/.aethyme-managed"),
            std::ffi::OsStr::new("v0.8.51-test"),
            || panic!("no runtime is resolved for another installation"),
            |_, _| panic!("launchd is not asked"),
            |_| panic!("launchctl is not run"),
        );
        assert!(report.outcomes.is_empty());
        assert_unchanged(&plan);
    }

    #[test]
    fn a_refresh_failure_is_reported_and_never_fails_the_update() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let active = std::ffi::OsStr::new("v0.8.51-test");
        // The new pair cannot be verified and launchd says the job is loaded:
        // nothing changes, the error is reported, the old bundle is kept.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            active,
            || Err(io::Error::other("new runtime pair is not verifiable")),
            |_, _| Ok(LabelState::Loaded),
            |_| panic!("launchctl is not run when the refresh failed"),
        );
        let outcome = &report.outcomes[0];
        assert_eq!(outcome.outcome, "refresh_failed");
        assert!(
            outcome
                .error
                .as_deref()
                .is_some_and(|error| error.contains("not verifiable"))
        );
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
        // Not loaded: nothing can run the old bundle, so it is not kept.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            active,
            || Err(io::Error::other("new runtime pair is not verifiable")),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("launchctl is not run"),
        );
        assert_eq!(report.outcomes[0].outcome, "refresh_failed");
        assert!(report.protected_bundles.is_empty());
        // A launchctl that cannot be run is an error in the outcome too.
        let runtime = newer_runtime(&plan);
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            active,
            || Ok(runtime.clone()),
            |_, _| Err(io::Error::other("launchctl unavailable")),
            |_| panic!("launchctl is not run"),
        );
        assert_eq!(report.outcomes[0].outcome, "label_state_unknown");
        assert!(report.outcomes[0].error.is_some());
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
    }

    #[test]
    fn a_service_mid_tick_keeps_its_bundle_and_is_left_alone() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        // A running tick holds the installer claim for its whole pass.
        let tick =
            crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid).unwrap();
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.51-test"),
            || Ok(runtime.clone()),
            |_, _| panic!("launchd is not asked without the claim"),
            |_| panic!("launchctl is not run without the claim"),
        );
        drop(tick);
        assert_eq!(report.outcomes[0].outcome, "refresh_failed");
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
    }

    #[test]
    fn a_failed_publish_puts_the_previous_record_back() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        // A directory where the publisher's scratch file goes makes every
        // publish fail after the record was archived.
        fs::create_dir(plan.directory.join(".install.pending")).unwrap();
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::Loaded),
            |_| panic!("nothing is reloaded after a failed publish"),
        );
        assert_eq!(outcome.outcome, "refresh_failed_restored", "{outcome:?}");
        assert!(outcome.error.is_some());
        assert!(outcome.keep_previous_runtime, "the old job is still loaded");
        assert_unchanged(&plan);
        load(&plan.home, &plan.repository_uuid).unwrap();
    }

    #[test]
    fn an_unrestored_refresh_is_advised_and_repaired_by_refresh() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let fresh = refreshed_plan(&plan, &runtime);
        let mut out = RefreshOutcome::new(&plan.repository_uuid);
        {
            let claim = crate::pr_watch_service_install::claim_service_directory(
                &plan.home,
                &plan.directory,
                plan.uid,
            )
            .unwrap();
            let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
            let archive = archive_record(&record).unwrap();
            fs::create_dir(plan.directory.join(".install.pending")).unwrap();
            let error = publish_or_restore(
                &fresh,
                &record,
                &archive,
                &claim,
                |_, _, _, _| Err(io::Error::other("injected restore failure")),
                &mut out,
            )
            .unwrap_err();
            assert!(error.to_string().contains("injected restore failure"));
            assert_eq!(out.outcome, "refresh_failed_unrestored");
            out.archived_to = Some(archive);
            write_refresh_receipt(&plan.home, &plan.repository_uuid, &out).unwrap();
        }
        assert!(!plan.directory.join("plan.json").exists());
        assert!(!plan.unit_path.exists());
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-record-interrupted");
        assert_eq!(advice.commands, vec![REFRESH_COMMAND.to_string()]);
        let status =
            control_dead_record(&plan.home, &plan.repository_uuid, "status", None, |_, _| {
                panic!("status of an interrupted refresh needs no launchd answer")
            })
            .unwrap()
            .unwrap();
        assert_eq!(status["installation_state"], "refresh_interrupted");
        assert_eq!(status["next_action"], REFRESH_COMMAND);
        // `refresh` puts the record back, then refreshes it.
        fs::remove_dir(plan.directory.join(".install.pending")).unwrap();
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is not bootstrapped"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded", "{outcome:?}");
        assert_eq!(fs::read(&plan.unit_path).unwrap(), fresh.unit.as_bytes());
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
    }

    fn write_private(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn restoring_keeps_a_newer_receipt_and_still_restores_the_unit() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_private(&plan.directory.join("last-error.json"), b"{\"older\":true}");
        let mut out = RefreshOutcome::new(&plan.repository_uuid);
        {
            let _claim = crate::pr_watch_service_install::claim_service_directory(
                &plan.home,
                &plan.directory,
                plan.uid,
            )
            .unwrap();
            let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
            let archive = archive_record(&record).unwrap();
            assert!(archive.join("last-error.json").is_file());
            out.outcome = "refresh_failed_unrestored";
            out.archived_to = Some(archive);
            write_refresh_receipt(&plan.home, &plan.repository_uuid, &out).unwrap();
        }
        // The still-loaded job's tick fails without a plan and leaves a
        // newer error receipt, without the installer claim.
        write_private(&plan.directory.join("last-error.json"), b"{\"newer\":true}");
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&newer_runtime(&plan)),
            |_, _| Ok(LabelState::Unknown),
            |_| panic!("nothing is run without launchd's answer"),
        );
        assert_eq!(outcome.outcome, "label_state_unknown", "{outcome:?}");
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(&plan).unwrap()
        );
        assert_eq!(fs::read(&plan.unit_path).unwrap(), plan.unit.as_bytes());
        assert_eq!(
            fs::read(plan.directory.join("last-error.json")).unwrap(),
            b"{\"newer\":true}"
        );
        let archive = out.archived_to.unwrap();
        assert_eq!(
            fs::read(archive.join("last-error.json")).unwrap(),
            b"{\"older\":true}"
        );
        load(&plan.home, &plan.repository_uuid).unwrap();
    }

    #[test]
    fn a_plan_without_its_unit_is_advised() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        fs::remove_file(&plan.unit_path).unwrap();
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-unit-missing");
    }

    fn unconfirmed_control(plan: &Plan) {
        write_control(
            plan,
            &ControlReceipt {
                schema: CONTROL_SCHEMA.to_string(),
                plan_digest: plan.digest.clone(),
                generation: plan.generation.clone(),
                action: "refresh".to_string(),
                scheduler_state: "unknown".to_string(),
                operation_result: "refused".to_string(),
                observed_at_unix_ms: 1,
            },
        )
        .unwrap();
    }

    #[test]
    fn an_unconfirmed_load_is_advised_and_retried_by_status() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
        unconfirmed_control(&plan);
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-load-unconfirmed");
        assert!(advice.commands.contains(&format!(
            "aethyme broker gc service activate --confirm {}",
            plan.digest
        )));
        // Another repository's marker: no retry, no launchd call.
        assert!(
            retry_unconfirmed_load_with(
                &plan.home,
                &plan.repository_uuid,
                "00000000-0000-4000-8000-000000000000",
                &plan.repository,
                |_, _| panic!("launchd is not asked"),
                |_| panic!("launchctl is not run"),
            )
            .unwrap()
            .is_none()
        );
        // Unknown: nothing is run and the advice stays.
        let retry = retry_unconfirmed_load_with(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            |_, _| Ok(LabelState::Unknown),
            |_| panic!("launchctl is not run without launchd's answer"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(retry["retried"], false);
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_some());
        // Not loaded: bootstrapped once, and the acknowledgement clears it.
        let mut calls = Vec::new();
        let retry = retry_unconfirmed_load_with(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            |_, _| Ok(LabelState::NotLoaded),
            |args| {
                calls.push(args.to_vec());
                Ok(Observation::Success)
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(retry["retried"], true);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0][0], "bootstrap");
        assert_eq!(
            read_control(&plan).unwrap().unwrap().operation_result,
            "acknowledged"
        );
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
        // Loaded after all: the observation clears the advice without a call.
        unconfirmed_control(&plan);
        retry_unconfirmed_load_with(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            |_, _| Ok(LabelState::Loaded),
            |_| panic!("a loaded job is not bootstrapped again"),
        )
        .unwrap()
        .unwrap();
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
    }

    #[test]
    fn the_update_walk_stops_at_its_budget_and_keeps_the_bundle() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let report = refresh_for_update_within(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.51-test"),
            std::time::Instant::now(),
            || panic!("no runtime is resolved past the budget"),
            |_, _| panic!("launchd is not asked past the budget"),
            |_| panic!("launchctl is not run past the budget"),
        );
        let outcome = &report.outcomes[0];
        assert_eq!(outcome.outcome, "label_state_unknown");
        assert_eq!(outcome.kept_bundle.as_deref(), Some("v0.8.50-test"));
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
        let receipt =
            read_bounded_json(&plan.directory.join("last-refresh.json"), plan.uid).unwrap();
        assert_eq!(receipt["outcome"], "label_state_unknown");
    }

    #[test]
    fn a_refused_bootout_keeps_the_old_bundle() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let mut calls = 0;
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::Loaded),
            |_| {
                calls += 1;
                Ok(Observation::Refused)
            },
        );
        assert_eq!(calls, 1, "no bootstrap after a refused bootout");
        assert_eq!(outcome.outcome, "refreshed_reload_unconfirmed");
        assert!(outcome.keep_previous_runtime);
    }

    #[test]
    fn a_unit_that_differs_from_its_plan_is_never_repaired_automatically() {
        let (temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let missing = temp.path().join("gone");
        // Bind the record to a runtime that is gone, as two updates leave it.
        let mut stale = RuntimePair {
            managed_root: plan.managed_root.clone(),
            version_directory: plan.managed_root.join("versions/v0.8.40-gone"),
            runtime_version: plan.runtime_version.clone(),
            runtime_build_identity: plan.runtime_build_identity.clone(),
            router: PathBuf::new(),
            engine: PathBuf::new(),
            router_sha256: plan.router_sha256.clone(),
            engine_sha256: plan.engine_sha256.clone(),
        };
        stale.router = stale.version_directory.join("aethyme");
        stale.engine = stale.version_directory.join("aethyme-engine-cli");
        let stale_plan = refreshed_plan(&plan, &stale);
        fs::remove_file(plan.directory.join("plan.json")).unwrap();
        fs::remove_file(&plan.unit_path).unwrap();
        install_fixture(&stale_plan);
        select_current(&plan, "v0.8.51-test");
        automatic_refresh_proof(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            &runtime.router,
        )
        .unwrap();
        // Only the current selection may rebind it by itself.
        assert_eq!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                &plan.router,
            ),
            Err("running_runtime_is_not_the_current_selection")
        );
        // Another repository's marker, or another repository: advice only.
        assert!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                "00000000-0000-4000-8000-000000000000",
                &plan.repository,
                &runtime.router,
            )
            .is_err()
        );
        assert!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &missing,
                &runtime.router,
            )
            .is_err()
        );
        assert!(
            repair_advice(&plan.home, &plan.repository_uuid, plan.uid)
                .unwrap()
                .evidence
                .iter()
                .any(|line| line.contains("no longer installed"))
        );
        // The unit no longer matches the plan's rendered unit.
        fs::remove_file(&stale_plan.unit_path).unwrap();
        fs::write(&stale_plan.unit_path, b"<plist>edited</plist>").unwrap();
        fs::set_permissions(&stale_plan.unit_path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                &runtime.router,
            ),
            Err("recorded_plan_or_unit_not_verified")
        );
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| panic!("launchd is not asked about an unverified record"),
            |_| panic!("launchctl is not run for an unverified record"),
        );
        assert_eq!(outcome.outcome, "not_verifiable");
        assert_eq!(
            fs::read(&stale_plan.unit_path).unwrap(),
            b"<plist>edited</plist>"
        );
        assert!(archived_plans(&plan).is_empty());
    }

    /// The fixture's plan as 0.8.251 and earlier rendered it: the same
    /// runtime, a unit without `PATH`.
    fn previous_template_plan(plan: &Plan) -> Plan {
        let mut old = plan.clone();
        old.unit = render_unit_with(plan, UnitTemplate::WithoutPath).unwrap();
        old.digest.clear();
        old.digest = digest(&serde_json::to_vec(&old).unwrap());
        old
    }

    fn runtime_of(plan: &Plan) -> RuntimePair {
        RuntimePair {
            managed_root: plan.managed_root.clone(),
            version_directory: plan.version_directory.clone(),
            runtime_version: plan.runtime_version.clone(),
            runtime_build_identity: plan.runtime_build_identity.clone(),
            router: plan.router.clone(),
            engine: plan.engine.clone(),
            router_sha256: plan.router_sha256.clone(),
            engine_sha256: plan.engine_sha256.clone(),
        }
    }

    fn reinstall(installed: &Plan, next: &Plan) {
        fs::remove_file(installed.directory.join("plan.json")).unwrap();
        fs::remove_file(&installed.unit_path).unwrap();
        install_fixture(next);
    }

    #[test]
    fn a_unit_from_the_previous_template_verifies_and_a_refresh_rerenders_it() {
        let (_temp, plan) = fixture();
        let old = previous_template_plan(&plan);
        assert!(!old.unit.contains("<key>PATH</key>"));
        install_fixture(&old);
        // Ticks, status and refresh all start from `load`: it must verify.
        load(&old.home, &old.repository_uuid).unwrap();
        assert!(unit_template_outdated(&old));
        assert!(!unit_template_outdated(&plan));
        // The same runtime is not "already current" while the unit is old.
        let runtime = runtime_of(&plan);
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded", "{outcome:?}");
        assert_eq!(fs::read(&plan.unit_path).unwrap(), plan.unit.as_bytes());
        let again = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("a current service is left alone"),
        );
        assert_eq!(again.outcome, "already_current", "{again:?}");
    }

    #[test]
    fn a_unit_from_no_known_template_still_never_verifies() {
        let (_temp, plan) = fixture();
        let mut forged = plan.clone();
        forged.unit = plan
            .unit
            .replace(SERVICE_PATH, "/private/tmp/elsewhere:/usr/bin");
        assert_ne!(forged.unit, plan.unit);
        forged.digest.clear();
        forged.digest = digest(&serde_json::to_vec(&forged).unwrap());
        install_fixture(&forged);
        assert!(load(&plan.home, &plan.repository_uuid).is_err());
    }

    #[test]
    fn an_outdated_unit_on_the_current_runtime_is_refreshed_automatically() {
        let (_temp, plan) = fixture();
        let old = previous_template_plan(&plan);
        install_fixture(&old);
        let bundle = plan
            .version_directory
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        select_current(&plan, bundle);
        let proof = |running: &Path| {
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                running,
            )
        };
        proof(&plan.router).unwrap();
        let schedule = || {
            let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
            schedule_refresh_with(
                &record,
                record_binding(&record),
                plan.uid,
                || Ok(plan.router.clone()),
                1_800_000_000_000,
                |_| Ok(()),
            )
        };
        assert!(
            matches!(schedule(), ServiceCheck::Refresh(ScheduledRefresh::Started)),
            "an outdated unit on the current runtime schedules a refresh"
        );
        // Once re-rendered, the current runtime has nothing left to do.
        reinstall(&old, &plan);
        assert_eq!(proof(&plan.router), Err("recorded_runtime_current"));
        assert!(matches!(schedule(), ServiceCheck::BindingCurrent));
    }

    /// Point the fixture installation's `current` selector at `bundle`.
    fn select_current(plan: &Plan, bundle: &str) {
        let link = plan.managed_root.join("current");
        match fs::symlink_metadata(&link) {
            Ok(_) => fs::remove_file(&link).unwrap(),
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
        }
        std::os::unix::fs::symlink(PathBuf::from("versions").join(bundle), &link).unwrap();
    }

    #[test]
    fn update_refresh_rebinds_a_service_bound_to_the_bundle_kept_as_previous() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let fresh = refreshed_plan(&plan, &runtime);
        // The update selected v0.8.51 as `current` and kept v0.8.50 as
        // `previous`: the bundle stays, but ticks refuse a runtime that is
        // not the current selection, so the service is rebound now.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.51-test"),
            || Ok(runtime.clone()),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(report.outcomes.len(), 1);
        assert_eq!(report.outcomes[0].outcome, "refreshed_not_loaded");
        assert!(report.protected_bundles.is_empty());
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(&fresh).unwrap()
        );
        assert!(
            plan.router.exists(),
            "the previous bundle itself is untouched"
        );
    }

    #[test]
    fn update_refresh_candidates_are_every_other_or_missing_bundle() {
        let a = std::ffi::OsStr::new("v0.8.51-a");
        let b = std::ffi::OsStr::new("v0.8.50-b");
        assert!(!needs_update_refresh(a, a, true));
        assert!(needs_update_refresh(a, a, false));
        assert!(needs_update_refresh(b, a, true));
        assert!(needs_update_refresh(b, a, false));
    }

    #[test]
    fn runtime_binding_follows_the_current_selector() {
        let (_temp, plan) = fixture();
        // No selector: nothing is proven either way.
        assert_eq!(
            runtime_binding(&plan.router, &plan.managed_root),
            RuntimeBinding::Unknown
        );
        select_current(&plan, "v0.8.50-test");
        assert_eq!(
            runtime_binding(&plan.router, &plan.managed_root),
            RuntimeBinding::Current
        );
        assert!(running_is_current_selection(
            &plan.router,
            &plan.managed_root
        ));
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        assert_eq!(
            runtime_binding(&plan.router, &plan.managed_root),
            RuntimeBinding::Stale
        );
        assert!(!running_is_current_selection(
            &plan.router,
            &plan.managed_root
        ));
        assert!(running_is_current_selection(
            &runtime.router,
            &plan.managed_root
        ));
        fs::remove_file(&plan.router).unwrap();
        assert_eq!(
            runtime_binding(&plan.router, &plan.managed_root),
            RuntimeBinding::Gone
        );
        assert!(RuntimeBinding::Gone.needs_refresh());
        assert!(RuntimeBinding::Stale.needs_refresh());
        assert!(!RuntimeBinding::Current.needs_refresh());
        assert!(!RuntimeBinding::Unknown.needs_refresh());
    }

    #[test]
    fn a_stale_binding_is_advised_and_refreshed_only_from_the_current_runtime() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.50-test");
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
        assert_eq!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                &plan.router,
            ),
            Err("recorded_runtime_current")
        );
        // The update selected a newer pair; the bound one stays installed.
        select_current(&plan, "v0.8.51-test");
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-runtime-stale");
        assert_eq!(advice.commands[0], REFRESH_COMMAND);
        assert!(advice.evidence[0].contains("0.8.50"));
        automatic_refresh_proof(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            &runtime.router,
        )
        .unwrap();
        assert_eq!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                &plan.router,
            ),
            Err("running_runtime_is_not_the_current_selection")
        );
        // `gc service status` names the refresh until it lands.
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Unknown)
        })
        .unwrap();
        assert_eq!(status["runtime_binding"], "stale");
        assert_eq!(status["next_action"], REFRESH_COMMAND);
        // An unknown launchd answer changes nothing and the advice stays.
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::Unknown),
            |_| panic!("nothing is run without launchd's answer"),
        );
        assert_eq!(outcome.outcome, "label_state_unknown");
        assert_unchanged(&plan);
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_some());
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::Loaded),
            |_| Ok(Observation::Success),
        );
        assert_eq!(outcome.outcome, "refreshed_and_reloaded");
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
        let fresh = refreshed_plan(&plan, &runtime);
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        assert_eq!(status["plan_digest"], fresh.digest);
        assert_eq!(status["runtime_binding"], "current");
    }

    /// A job launchd reports not loaded whose newest acknowledged control
    /// (here archived by a refresh, behind a newer refused one) left it
    /// loaded gets the exact activation as its next action; a loaded
    /// observation, no acknowledged control, or an acknowledged deactivation
    /// gets none, and a needed refresh is named first. Status only observes.
    #[test]
    fn an_unloaded_service_meant_to_be_loaded_names_its_activation() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let activate = format!(
            "aethyme broker gc service activate --confirm {}",
            plan.digest
        );
        let next = |not_loaded: bool| {
            status_next_action(
                false,
                not_loaded,
                || last_acknowledged_scheduler_state(&plan),
                &plan.digest,
            )
        };
        assert_eq!(last_acknowledged_scheduler_state(&plan), None);
        assert_eq!(next(true), None, "no acknowledged control");
        let receipt = |directory: &Path,
                       generation: &str,
                       action: &str,
                       state: &str,
                       result: &str,
                       at: u64| {
            fs::create_dir_all(directory).unwrap();
            write_private(
                &directory.join("control.json"),
                &serde_json::to_vec(&ControlReceipt {
                    schema: CONTROL_SCHEMA.into(),
                    plan_digest: plan.digest.clone(),
                    generation: generation.into(),
                    action: action.into(),
                    scheduler_state: state.into(),
                    operation_result: result.into(),
                    observed_at_unix_ms: at,
                })
                .unwrap(),
            );
        };
        let archives = plan.directory.join(RECORD_ARCHIVE_DIRECTORY);
        let older = "e".repeat(64);
        receipt(
            &archives.join("1000"),
            &older,
            "activate",
            "loaded",
            "acknowledged",
            1_000,
        );
        receipt(
            &archives.join("2000"),
            &older,
            "refresh",
            "unknown",
            "refused",
            2_000,
        );
        assert_eq!(next(true), Some(activate.clone()));
        assert_eq!(next(false), None, "launchd has it loaded");
        assert_eq!(
            status_next_action(true, true, || Some("loaded".into()), &plan.digest),
            Some(REFRESH_COMMAND.to_string()),
            "a needed refresh comes first"
        );
        // Through `status`: launchd is only asked to print the label.
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |args| {
            assert_eq!(args[0], "print", "status only observes");
            Ok(Observation::Refused)
        })
        .unwrap();
        assert!(status["next_action"].is_string(), "{status}");
        receipt(
            &plan.directory,
            &plan.generation,
            "deactivate",
            "unloaded",
            "acknowledged",
            3_000,
        );
        assert_eq!(next(true), None, "deactivated on purpose");
    }

    #[test]
    fn refusing_ticks_are_advised_until_a_pass_finishes() {
        assert!(tick_refusing(Some(2), Some(1)));
        assert!(tick_refusing(Some(2), None));
        assert!(!tick_refusing(Some(1), Some(1)));
        assert!(!tick_refusing(Some(1), Some(2)));
        assert!(!tick_refusing(None, Some(2)));
        assert!(!tick_refusing(None, None));
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_private(
            &plan.directory.join("last-error.json"),
            &serde_json::to_vec(&json!({
                "schema": ERROR_SCHEMA,
                "repository_uuid": plan.repository_uuid,
                "generation": plan.generation,
                "observed_at_unix_ms": 2_000,
                "error": "managed GC tick preflight refused: fixture",
            }))
            .unwrap(),
        );
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-ticks-refusing");
        assert_eq!(advice.commands[0], REFRESH_COMMAND);
        assert!(advice.evidence.iter().any(|line| line.contains("fixture")));
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        assert_eq!(status["next_action"], REFRESH_COMMAND);
        // A pass that finished after the error clears it.
        write_private(
            &plan.receipt_path,
            &serde_json::to_vec(&json!({
                "schema": RECEIPT_SCHEMA,
                "repository_uuid": plan.repository_uuid,
                "generation": plan.generation,
                "started_at_unix_ms": 2_500,
                "finished_at_unix_ms": 3_000,
                "outcome": "sweep_complete",
                "directories_reclaimed": 0,
                "budget_ms": 1,
                "disk_pressured": false,
                "legacy_unscoped_state": "clear",
                "error": null,
            }))
            .unwrap(),
        );
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
    }

    #[test]
    fn status_starts_one_background_refresh_with_backoff_from_the_current_runtime() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let record = || read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let never = |_: &Path| -> io::Result<()> { panic!("no refresh is started") };
        let router = || -> Result<PathBuf, ServiceCheck> { Ok(runtime.router.clone()) };
        // No selector, or a current binding: nothing, and the running
        // executable is not even asked for.
        let unasked = || -> Result<PathBuf, ServiceCheck> { panic!("current_exe is not needed") };
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                unasked,
                1,
                never
            ),
            ServiceCheck::BindingUnknown
        );
        select_current(&plan, "v0.8.50-test");
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                unasked,
                1,
                never
            ),
            ServiceCheck::BindingCurrent
        );
        select_current(&plan, "v0.8.51-test");
        // Stale, but the caller is not the current runtime: nothing.
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                || Ok::<_, ServiceCheck>(plan.router.clone()),
                1,
                never
            ),
            ServiceCheck::NotCurrentRouter
        );
        // Another caller holding the claim decides: this one starts nothing.
        let now = 10_000_000;
        {
            let _held = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)
                .unwrap();
            assert_eq!(
                schedule_refresh_with(
                    &record(),
                    record_binding(&record()),
                    plan.uid,
                    router,
                    now,
                    never
                ),
                ServiceCheck::Refresh(ScheduledRefresh::Contended)
            );
        }
        let mut started = Vec::new();
        let scheduled = schedule_refresh_with(
            &record(),
            record_binding(&record()),
            plan.uid,
            router,
            now,
            |running| {
                started.push(running.to_path_buf());
                Ok(())
            },
        );
        assert_eq!(scheduled, ServiceCheck::Refresh(ScheduledRefresh::Started));
        assert_eq!(started, vec![runtime.router.clone()]);
        let receipt =
            read_bounded_json(&plan.directory.join(SCHEDULED_REFRESH_RECEIPT), plan.uid).unwrap();
        assert_eq!(receipt["observed_at_unix_ms"], now);
        assert_eq!(receipt["attempts"], 1);
        assert_eq!(receipt["current_bundle"], "v0.8.51-test");
        // The callers that lost the race see the receipt under the claim.
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                now + 1,
                never
            ),
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        // The first attempt left it stale: the second waits 15 minutes, the
        // third 30.
        let interval = SERVICE_INTERVAL_SECONDS * 1000;
        let ok = |_: &Path| -> io::Result<()> { Ok(()) };
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                now + interval - 1,
                never
            ),
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        let second = now + interval;
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                second,
                ok
            ),
            ServiceCheck::Refresh(ScheduledRefresh::Started)
        );
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                second + 2 * interval - 1,
                never
            ),
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        let third = second + 2 * interval;
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                third,
                ok
            ),
            ServiceCheck::Refresh(ScheduledRefresh::Started)
        );
        let receipt =
            read_bounded_json(&plan.directory.join(SCHEDULED_REFRESH_RECEIPT), plan.uid).unwrap();
        assert_eq!(receipt["attempts"], 3);
        // A new current bundle resets the backoff.
        let newest = plan.managed_root.join("versions/v0.8.52-test");
        fs::create_dir_all(&newest).unwrap();
        fs::write(newest.join("aethyme"), b"newest router fixture").unwrap();
        select_current(&plan, "v0.8.52-test");
        let newest_router = || -> Result<PathBuf, ServiceCheck> { Ok(newest.join("aethyme")) };
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                newest_router,
                third + 1,
                |_| Err(io::Error::other("spawn refused"))
            ),
            ServiceCheck::Refresh(ScheduledRefresh::StartFailed)
        );
        let receipt =
            read_bounded_json(&plan.directory.join(SCHEDULED_REFRESH_RECEIPT), plan.uid).unwrap();
        assert_eq!(receipt["attempts"], 1);
        assert_eq!(receipt["current_bundle"], "v0.8.52-test");
        for outcome in [
            ScheduledRefresh::Started,
            ScheduledRefresh::BackingOff,
            ScheduledRefresh::Contended,
            ScheduledRefresh::ReceiptUnwritable,
            ScheduledRefresh::StartFailed,
        ] {
            assert!(!outcome.describe().is_empty());
        }
        assert_unchanged(&plan);
    }

    /// The counts `phase_telemetry` accumulated, by name.
    fn counted(
        recorder: &crate::phase_telemetry::Recorder,
    ) -> std::collections::BTreeMap<String, u64> {
        recorder.totals().1
    }

    #[test]
    fn every_status_look_counts_exactly_one_outcome() {
        let (_temp, plan) = fixture();
        let never = |_: &Path| -> io::Result<()> { panic!("no refresh is started") };
        let unasked = || -> Result<PathBuf, ServiceCheck> { panic!("current_exe is not needed") };
        let look = |running: &dyn Fn() -> Result<PathBuf, ServiceCheck>,
                    start: &dyn Fn(&Path) -> io::Result<()>| {
            let recorder = crate::phase_telemetry::Recorder::default();
            let (check, advice) = {
                let _installed = crate::phase_telemetry::install(recorder.clone());
                status_service_check(
                    &plan.home,
                    &plan.repository_uuid,
                    plan.uid,
                    running,
                    10_000_000,
                    start,
                    true,
                )
            };
            let counts = counted(&recorder);
            let outcomes: Vec<_> = counts
                .keys()
                .filter(|name| {
                    name.starts_with("gc_service_status_")
                        || name.starts_with("gc_service_refresh_")
                })
                .filter(|name| name.as_str() != "gc_service_refresh_schedule")
                .cloned()
                .collect();
            assert_eq!(outcomes, vec![check.counter().to_string()], "{counts:?}");
            assert_eq!(counts[check.counter()], 1);
            (check, advice)
        };
        // Nothing recorded: not installed, and the decision is still counted.
        assert_eq!(look(&unasked, &never).0, ServiceCheck::NotInstalled);
        install_fixture(&plan);
        // No selector: the binding proves nothing.
        assert_eq!(look(&unasked, &never).0, ServiceCheck::BindingUnknown);
        select_current(&plan, "v0.8.50-test");
        assert_eq!(look(&unasked, &never), (ServiceCheck::BindingCurrent, None));
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        // Stale: the running executable decides, and a reason it cannot be
        // asked is that look's outcome.
        for blocked in [
            ServiceCheck::Latched,
            ServiceCheck::Sandboxed,
            ServiceCheck::RunningUnknown,
            ServiceCheck::ReadOnly,
        ] {
            let (check, advice) = look(
                &move || -> Result<PathBuf, ServiceCheck> { Err(blocked) },
                &never,
            );
            assert_eq!(check, blocked);
            assert_eq!(advice.unwrap().id, "storage.gc-service-runtime-stale");
        }
        let previous = plan.router.clone();
        assert_eq!(
            look(
                &move || -> Result<PathBuf, ServiceCheck> { Ok(previous.clone()) },
                &never
            )
            .0,
            ServiceCheck::NotCurrentRouter
        );
        let current = runtime.router.clone();
        let (check, advice) = look(
            &move || -> Result<PathBuf, ServiceCheck> { Ok(current.clone()) },
            &|_: &Path| -> io::Result<()> { Ok(()) },
        );
        assert_eq!(check, ServiceCheck::Refresh(ScheduledRefresh::Started));
        let advice = advice.unwrap();
        assert_eq!(advice.id, "storage.gc-service-runtime-stale");
        assert!(
            advice
                .evidence
                .iter()
                .any(|line| line == ScheduledRefresh::Started.describe())
        );
        let current = runtime.router.clone();
        assert_eq!(
            look(
                &move || -> Result<PathBuf, ServiceCheck> { Ok(current.clone()) },
                &never
            )
            .0,
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        // A plan without its unit file is not rebound by `broker status`.
        fs::remove_file(&plan.unit_path).unwrap();
        let (check, advice) = look(&unasked, &never);
        assert_eq!(check, ServiceCheck::RecordIncomplete);
        assert_eq!(advice.unwrap().id, "storage.gc-service-unit-missing");
        // A service path that is not a directory cannot be read at all.
        fs::remove_dir_all(&plan.directory).unwrap();
        fs::write(&plan.directory, b"not a directory").unwrap();
        assert_eq!(
            look(&unasked, &never),
            (ServiceCheck::RecordUnreadable, None)
        );
    }

    /// The session view hashes its advice into `--since-revision` tokens: a
    /// tick blocked for hours must not change it every minute, and neither
    /// may what each look did about the stale binding.
    #[test]
    fn advice_for_a_revisioned_view_is_stable_across_looks() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        let now = now_unix_ms().unwrap();
        write_private(
            &plan.directory.join(TICK_STARTED_RECEIPT),
            &serde_json::to_vec(&json!({
                "schema": STARTED_SCHEMA,
                "repository_uuid": plan.repository_uuid,
                "generation": plan.generation,
                "pid": std::process::id(),
                "started_at_unix_ms": now - TICK_BLOCKED_AFTER_MS - 120_000,
            }))
            .unwrap(),
        );
        let look = |at: u64, outcome_evidence: bool| {
            let current = runtime.router.clone();
            status_service_check(
                &plan.home,
                &plan.repository_uuid,
                plan.uid,
                move || -> Result<PathBuf, ServiceCheck> { Ok(current) },
                at,
                |_: &Path| -> io::Result<()> { Ok(()) },
                outcome_evidence,
            )
        };
        let (first_check, first) = look(now, false);
        let (second_check, second) = look(now + 60_000, false);
        // The looks did different things (started, then backing off) ...
        assert_eq!(
            first_check,
            ServiceCheck::Refresh(ScheduledRefresh::Started)
        );
        assert_eq!(
            second_check,
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        // ... and a minute passed, yet the advice is the same bytes.
        let first = first.unwrap();
        assert_eq!(first.id, "storage.gc-service-tick-blocked");
        assert_eq!(Some(first.clone()), second);
        assert!(
            !first
                .evidence
                .iter()
                .any(|line| line.contains("minutes ago"))
        );
        // The full form still says what this look did.
        let (_, full) = look(now + 120_000, true);
        assert!(
            full.unwrap()
                .evidence
                .iter()
                .any(|line| line == ScheduledRefresh::BackingOff.describe())
        );
    }

    #[test]
    fn service_check_counters_are_distinct_fixed_names() {
        let all = [
            ServiceCheck::IdentityUnavailable,
            ServiceCheck::RecordUnreadable,
            ServiceCheck::NotInstalled,
            ServiceCheck::RecordIncomplete,
            ServiceCheck::BindingCurrent,
            ServiceCheck::BindingUnknown,
            ServiceCheck::Latched,
            ServiceCheck::Sandboxed,
            ServiceCheck::RunningUnknown,
            ServiceCheck::ReadOnly,
            ServiceCheck::NotCurrentRouter,
            ServiceCheck::Refresh(ScheduledRefresh::Started),
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff),
            ServiceCheck::Refresh(ScheduledRefresh::Contended),
            ServiceCheck::Refresh(ScheduledRefresh::LockUnavailable),
            ServiceCheck::Refresh(ScheduledRefresh::ReceiptUnwritable),
            ServiceCheck::Refresh(ScheduledRefresh::StartFailed),
        ];
        let names: std::collections::BTreeSet<_> = all.iter().map(|c| c.counter()).collect();
        assert_eq!(names.len(), all.len());
        for name in names {
            assert!(name.starts_with("gc_service_"), "{name}");
            assert!(
                name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{name}"
            );
        }
        // A lock this process cannot open is counted and said nowhere.
        assert_eq!(
            ServiceCheck::Refresh(ScheduledRefresh::LockUnavailable).evidence(),
            None
        );
        assert_eq!(ServiceCheck::NotCurrentRouter.evidence(), None);
        assert!(
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
                .evidence()
                .is_some()
        );
    }

    /// The installation as a person's shell reaches it: a link on PATH to
    /// `<managed>/current/aethyme`, `current` a relative link to the bundle,
    /// and the installation itself reached through a directory alias.
    #[test]
    fn the_running_router_is_compared_through_links_both_ways() {
        let (temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        let root = &plan.managed_root;
        let bin = temp.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        // PATH link -> `current/aethyme` (unresolved through `current`).
        let on_path = bin.join("aethyme");
        std::os::unix::fs::symlink(root.join("current").join("aethyme"), &on_path).unwrap();
        // A relative PATH link, as `ln -s ../install/...` makes it.
        let relative = bin.join("aethyme-relative");
        std::os::unix::fs::symlink(
            PathBuf::from("../install/.aethyme-managed/current/aethyme"),
            &relative,
        )
        .unwrap();
        // The installation reached through a directory alias.
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(temp.path().join("install"), &alias).unwrap();
        let aliased_root = alias.join(".aethyme-managed");
        // A link that names the bundle kept as previous.
        let to_previous = bin.join("aethyme-previous");
        std::os::unix::fs::symlink(&plan.router, &to_previous).unwrap();
        let dangling = bin.join("aethyme-dangling");
        std::os::unix::fs::symlink(root.join("versions/v0.8.99-test/aethyme"), &dangling).unwrap();

        for running in [
            on_path.clone(),
            relative.clone(),
            root.join("current").join("aethyme"),
            runtime.router.clone(),
            aliased_root.join("current").join("aethyme"),
            aliased_root.join("versions/v0.8.51-test/aethyme"),
        ] {
            assert!(
                running_is_current_selection(&running, root),
                "{}",
                running.display()
            );
            assert!(
                running_is_current_selection(&running, &aliased_root),
                "{}",
                running.display()
            );
        }
        for running in [to_previous, dangling, plan.router.clone(), root.clone()] {
            assert!(
                !running_is_current_selection(&running, root),
                "{}",
                running.display()
            );
        }
        // The recorded side through links too: a router recorded through the
        // alias is the same file, so the binding classifies by file identity.
        assert_eq!(
            runtime_binding(&aliased_root.join("versions/v0.8.51-test/aethyme"), root),
            RuntimeBinding::Current
        );
        assert_eq!(
            runtime_binding(&plan.router, &aliased_root),
            RuntimeBinding::Stale
        );
        // `broker status` run through the PATH link schedules the refresh and
        // starts it with the path it was given.
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let mut started = Vec::new();
        let check = schedule_refresh_with(
            &record,
            record_binding(&record),
            plan.uid,
            || Ok::<_, ServiceCheck>(on_path.clone()),
            10_000_000,
            |running| {
                started.push(running.to_path_buf());
                Ok(())
            },
        );
        assert_eq!(check, ServiceCheck::Refresh(ScheduledRefresh::Started));
        assert_eq!(started, vec![on_path]);
    }

    #[test]
    fn scheduled_refresh_backoff_doubles_to_six_hours() {
        let interval = SERVICE_INTERVAL_SECONDS * 1000;
        assert_eq!(scheduled_refresh_backoff_ms(0), interval);
        assert_eq!(scheduled_refresh_backoff_ms(1), 2 * interval);
        assert_eq!(scheduled_refresh_backoff_ms(4), 16 * interval);
        assert_eq!(
            scheduled_refresh_backoff_ms(5),
            SCHEDULED_REFRESH_MAX_BACKOFF_MS
        );
        assert_eq!(
            scheduled_refresh_backoff_ms(u64::MAX),
            SCHEDULED_REFRESH_MAX_BACKOFF_MS
        );
    }

    #[test]
    fn plan_replaced_during_a_failed_open_records_no_foreign_pass() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let bytes = serde_json::to_vec(&plan).unwrap();
        // The tick released its claim for the open; a refresh published a
        // new generation meanwhile; then the open failed.
        let runtime = newer_runtime(&plan);
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded");
        let claim = record_open_failure_with(&plan, 1, "broker open failed: fixture", || {
            reverify_claim(&plan, &bytes, Duration::ZERO, |_| Ok(()))
        })
        .unwrap();
        assert!(claim.is_none());
        assert!(
            !plan.receipt_path.exists(),
            "no last pass of the old generation"
        );
        let error = read_bounded_json(&plan.directory.join("last-error.json"), plan.uid).unwrap();
        assert!(error["error"].as_str().unwrap().contains("plan changed"));
        let fresh = refreshed_plan(&plan, &runtime);
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        assert_eq!(status["plan_digest"], fresh.digest);
        // Unchanged plan: recorded as this generation's pass, claim held.
        let fresh_bytes = serde_json::to_vec(&fresh).unwrap();
        let claim = record_open_failure_with(&fresh, 1, "broker open failed: fixture", || {
            reverify_claim(&fresh, &fresh_bytes, Duration::ZERO, |_| Ok(()))
        })
        .unwrap();
        assert!(claim.is_some());
        assert_eq!(read_last_pass(&fresh).unwrap().unwrap().outcome, "error");
    }

    #[test]
    fn another_generations_last_pass_reads_as_none_and_is_overwritten() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let mut other = plan.clone();
        other.generation = "f".repeat(64);
        write_last_pass(&other, 1, None, Some("old generation")).unwrap();
        assert!(read_last_pass(&plan).unwrap().is_none());
        control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        write_last_pass(&plan, 2, None, Some("this generation")).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.generation, plan.generation);
        // Another service's receipt is still refused.
        let mut foreign = plan.clone();
        foreign.repository_uuid = "00000000-0000-4000-8000-000000000000".into();
        assert!(read_last_pass(&foreign).is_err());
    }

    #[test]
    fn a_deactivated_service_never_reports_a_blocked_tick() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_tick_started(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            None,
            4242,
            None,
        )
        .unwrap();
        write_control(
            &plan,
            &ControlReceipt {
                schema: CONTROL_SCHEMA.to_string(),
                plan_digest: plan.digest.clone(),
                generation: plan.generation.clone(),
                action: "deactivate".to_string(),
                scheduler_state: "unloaded".to_string(),
                operation_result: "acknowledged".to_string(),
                observed_at_unix_ms: 1,
            },
        )
        .unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let later = now_unix_ms().unwrap() + TICK_BLOCKED_AFTER_MS + 60_000;
        assert!(blocked_tick_advice(&record, plan.uid, later, |_, _| TickProcess::Alive).is_none());
        // A pid that cannot be signalled, and no start time to look up in the
        // native listing, is unverified: never blocked, never ended.
        assert_eq!(tick_process(0, None), TickProcess::Unverified);
    }

    #[test]
    fn a_tick_that_never_answers_is_reported_as_blocked() {
        let interval = TICK_BLOCKED_AFTER_MS;
        assert!(tick_unanswered(10, None, None, 10 + interval));
        assert!(!tick_unanswered(10, None, None, 10 + interval - 1));
        assert!(!tick_unanswered(10, Some(10), None, 10 + interval));
        assert!(!tick_unanswered(10, None, Some(11), 10 + interval));
        assert!(tick_unanswered(10, Some(9), Some(9), 10 + interval));
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        // The uuid comes from the environment: it must name an installed namespace.
        assert!(write_tick_started(&plan.home, "../escape", plan.uid, None, 1, None).is_err());
        let other = "00000000-0000-4000-8000-000000000000";
        assert!(write_tick_started(&plan.home, other, plan.uid, None, 1, None).is_err());
        assert!(!expected_directory(&plan.home, other).exists());
        write_tick_started(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Some(&plan.generation),
            4242,
            Some(77_000),
        )
        .unwrap();
        let receipt =
            read_bounded_json(&plan.directory.join(TICK_STARTED_RECEIPT), plan.uid).unwrap();
        assert_eq!(receipt["schema"], STARTED_SCHEMA);
        assert_eq!(receipt["pid"], 4242);
        let started = receipt["started_at_unix_ms"].as_u64().unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        // Young, it is a running tick: nothing to say.
        assert!(
            blocked_tick_advice(&record, plan.uid, started + 1, |_, _| TickProcess::Alive)
                .is_none()
        );
        let later = started + interval + 60_000;
        let advice = blocked_tick_advice(&record, plan.uid, later, |pid, process_started| {
            assert_eq!(process_started, Some(77_000));
            assert_eq!(pid, 4242);
            TickProcess::Alive
        })
        .unwrap();
        assert_eq!(advice.id, "storage.gc-service-tick-blocked");
        assert!(advice.reason.contains("privacy consent"));
        assert!(
            advice
                .evidence
                .iter()
                .any(|line| line.contains("Privacy & Security"))
        );
        // A process known to be gone is not blocked, and not advised.
        assert!(blocked_tick_advice(&record, plan.uid, later, |_, _| TickProcess::Gone).is_none());
        let ended =
            unanswered_tick(&plan.directory, plan.uid, later, |_, _| TickProcess::Gone).unwrap();
        assert_eq!(ended.describe(later)["state"], "tick_ended_without_receipt");
        assert!(ended.describe(later)["person_action"].is_null());
        let blocked =
            unanswered_tick(&plan.directory, plan.uid, later, |_, _| TickProcess::Alive).unwrap();
        let described = blocked.describe(later);
        assert_eq!(described["state"], "tick_blocked");
        assert_eq!(
            described["minutes_since_start"],
            (interval + 60_000) / 60_000
        );
        assert_eq!(described["person_action"], TICK_BLOCKED_ACTION);
        // An error written after the start answers it.
        write_private(
            &plan.directory.join("last-error.json"),
            &serde_json::to_vec(&json!({
                "schema": ERROR_SCHEMA,
                "observed_at_unix_ms": started + 5,
                "error": "fixture",
            }))
            .unwrap(),
        );
        assert!(
            unanswered_tick(&plan.directory, plan.uid, later, |_, _| TickProcess::Alive).is_none()
        );
        // This process exists; a pid that cannot exist does not.
        assert_eq!(signal_probe(std::process::id()), SignalAnswer::Exists);
        assert_eq!(signal_probe(0), SignalAnswer::Unanswered);
        assert_eq!(signal_probe(u32::MAX), SignalAnswer::Unanswered);
        assert_eq!(
            signal_probe(u32::try_from(i32::MAX).unwrap()),
            SignalAnswer::NoSuchProcess
        );
    }

    #[test]
    fn status_reports_a_blocked_tick_and_a_refresh_archives_its_receipt() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let long_ago = now_unix_ms().unwrap() - TICK_BLOCKED_AFTER_MS - 120_000;
        write_private(
            &plan.directory.join(TICK_STARTED_RECEIPT),
            &serde_json::to_vec(&json!({
                "schema": STARTED_SCHEMA,
                "repository_uuid": plan.repository_uuid,
                "generation": plan.generation,
                "pid": std::process::id(),
                "started_at_unix_ms": long_ago,
            }))
            .unwrap(),
        );
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        assert_eq!(status["unanswered_tick"]["state"], "tick_blocked");
        assert_eq!(status["tick_started"]["started_at_unix_ms"], long_ago);
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-tick-blocked");
        // A refresh archives the started receipt with the other receipts.
        let runtime = newer_runtime(&plan);
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded");
        assert!(!plan.directory.join(TICK_STARTED_RECEIPT).exists());
        assert!(
            outcome
                .archived_to
                .unwrap()
                .join(TICK_STARTED_RECEIPT)
                .is_file()
        );
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
    }

    #[test]
    fn an_unanswered_signal_lets_the_native_table_decide_or_reports_unverified() {
        use SignalAnswer::*;
        let never = |_: i64| -> Option<bool> { panic!("the table is not needed") };
        assert_eq!(
            decide_tick_process(NoSuchProcess, Some(1), never),
            TickProcess::Gone
        );
        // EPERM: the table decides.
        assert_eq!(
            decide_tick_process(Unanswered, Some(1), |_| Some(false)),
            TickProcess::Alive
        );
        assert_eq!(
            decide_tick_process(Unanswered, Some(1), |_| Some(true)),
            TickProcess::Gone
        );
        // Neither can answer: unverified, never blocked or ended.
        assert_eq!(
            decide_tick_process(Unanswered, Some(1), |_| None),
            TickProcess::Unverified
        );
        assert_eq!(
            decide_tick_process(Unanswered, None, never),
            TickProcess::Unverified
        );
        // The pid exists: a reused pid is caught by the table, else alive.
        assert_eq!(
            decide_tick_process(Exists, Some(1), |_| Some(true)),
            TickProcess::Gone
        );
        assert_eq!(
            decide_tick_process(Exists, Some(1), |_| None),
            TickProcess::Alive
        );
        assert_eq!(decide_tick_process(Exists, None, never), TickProcess::Alive);
        // The native-only listing never falls back to a child: off macOS it
        // has no source at all.
        #[cfg(not(target_os = "macos"))]
        assert!(crate::session_holder::ProcessTable::observe_native().is_none());
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_tick_started(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            None,
            4242,
            Some(1),
        )
        .unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let later = now_unix_ms().unwrap() + TICK_BLOCKED_AFTER_MS + 60_000;
        let advice =
            blocked_tick_advice(&record, plan.uid, later, |_, _| TickProcess::Unverified).unwrap();
        assert_eq!(advice.id, "storage.gc-service-tick-unverified");
        assert!(advice.reason.contains("could not be checked"));
        let tick = unanswered_tick(&plan.directory, plan.uid, later, |_, _| {
            TickProcess::Unverified
        })
        .unwrap();
        let described = tick.describe(later);
        assert_eq!(described["state"], "tick_unverified");
        assert_eq!(described["process"], "unverified");
        assert_eq!(described["person_action"], TICK_UNVERIFIED_ACTION);
    }

    #[test]
    fn a_scheduled_refresh_receipt_from_the_future_has_expired() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        let record = || read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let router = || -> Result<PathBuf, ServiceCheck> { Ok(runtime.router.clone()) };
        let now = 10_000_000;
        for name in [SCHEDULED_REFRESH_RECEIPT, "last-refresh.json"] {
            write_private(
                &plan.directory.join(name),
                &serde_json::to_vec(&json!({
                    "observed_at_unix_ms": now + 3_600_000,
                    "current_bundle": "v0.8.51-test",
                    "attempts": 1,
                }))
                .unwrap(),
            );
        }
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                now,
                |_| Ok(())
            ),
            ServiceCheck::Refresh(ScheduledRefresh::Started)
        );
    }

    #[test]
    fn a_refused_tick_leaves_a_bounded_last_error() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_tick_failure(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Some("not-a-digest"),
            &"x".repeat(32_768),
        )
        .unwrap();
        let path = plan.directory.join("last-error.json");
        assert!(fs::metadata(&path).unwrap().len() <= MAX_RECEIPT_BYTES as u64);
        let receipt = read_bounded_json(&path, plan.uid).unwrap();
        assert_eq!(receipt["schema"], ERROR_SCHEMA);
        assert!(receipt["generation"].is_null());
        assert_eq!(receipt["error"].as_str().unwrap().len(), 256);
        // The uuid comes from the environment: it must name a namespace.
        assert!(write_tick_failure(&plan.home, "../escape", plan.uid, None, "error").is_err());
        // An uninstalled repository gets no directory created for it.
        let other = "00000000-0000-4000-8000-000000000000";
        assert!(write_tick_failure(&plan.home, other, plan.uid, None, "error").is_err());
        assert!(!expected_directory(&plan.home, other).exists());
    }

    #[test]
    fn activation_freshness_compares_the_full_produced_plan_bytes() {
        let (_temp, plan) = fixture();
        let bytes = serde_json::to_vec(&plan).unwrap();
        assert!(matches_fresh_generation(&plan, &bytes).unwrap());
        let mut changed_runtime = plan.clone();
        let replacement = if changed_runtime.engine_sha256.starts_with('0') {
            "1"
        } else {
            "0"
        };
        changed_runtime
            .engine_sha256
            .replace_range(0..1, replacement);
        assert!(!matches_fresh_generation(&changed_runtime, &bytes).unwrap());
    }
}
