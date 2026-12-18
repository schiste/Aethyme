//! The host janitor: tiered cleanup of regenerable host caches and idle agent
//! scratch that is not Aethyme's (`aethyme storage janitor`).
//!
//! The storage ledger ([`crate::storage_ledger`]) only ever deletes classes
//! Aethyme itself created. The janitor is its sibling for what the rest of a
//! developer machine regenerates on demand: files in `~/Library/Caches/*`,
//! Xcode DerivedData, Cargo downloads and extracted sources, idle Claude Code
//! scratchpads and background-task output, and package-manager caches (brew,
//! npm, pip, go, simulators). It replaces a per-user shell script with the
//! same validated policy and these differences:
//!
//! - **Two cadences.** A scheduled tick costs one `statvfs` and one small
//!   receipt read. The full tier 0 routine runs at most once per
//!   `routine_interval_hours` (24); below a free-space threshold every tick
//!   escalates at once to that tier's rules ([`policy::decide_tick`]).
//! - **Every repository gets a turn.** Recorded repositories without a service
//!   of their own run their own broker's cleanup ([`repositories`]).
//! - **Never Aethyme's data.** `~/Library/Caches/Aethyme` and every host cache
//!   directory a process could resolve are excluded; a scratchpad holding an
//!   `ae<uid>` alias container, a session scratch container or any other
//!   `.aethyme-*` entry, or containing a live session scratch directory, is
//!   kept ([`scratch`]).
//! - **Bounded and safe.** One pass holds a heartbeat lock
//!   (`<host state>/host-janitor/janitor.lock`), stops at its time budget,
//!   runs every child process bounded, never follows a link, re-checks
//!   recency just before each removal and renames whole entries aside first
//!   ([`rules`]). Extracted Cargo sources go only as whole crate
//!   directories: unlinking old files inside one (as the script did) leaves a
//!   `.cargo-ok` marker over a gutted crate that Cargo will not re-extract.
//! - **A receipt** per applied pass and tick ([`receipt`]), and an opt-in,
//!   digest-confirmed launchd service ([`service`]).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::json;

pub mod policy;
pub mod receipt;
pub mod repositories;
pub mod rules;
pub mod scratch;
/// The launchd service installs, plans and rebinds only where its shared
/// service modules exist; elsewhere `service` has no schedule to manage.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub mod service;
#[cfg(not(any(target_os = "macos", all(test, unix))))]
mod service {
    use serde::Serialize;

    #[derive(Serialize)]
    pub(super) struct LegacyService {
        pub advice: String,
    }

    pub(super) fn legacy_service() -> Option<LegacyService> {
        None
    }

    pub(super) fn verify_scheduled_tick() -> std::io::Result<()> {
        Ok(())
    }

    pub(super) fn cli(_args: &[String]) -> u8 {
        eprintln!("Error: the janitor service is a macOS LaunchAgent and is unavailable here");
        crate::exit_status::REFUSED
    }
}
pub mod toolchains;
pub mod toolgc;

use policy::{Policy, TickDecision, Tier};
use receipt::{Consumer, PassReport, Receipt, TickRecord};
use rules::{Candidate, Discovery, RuleId};
use scratch::Cwds;

/// The roots one pass reads, every one an exact path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    pub home: PathBuf,
    pub agent_temp: PathBuf,
    pub volume: PathBuf,
    /// Aethyme host cache directories (excluded wherever they lie).
    pub host_caches: Vec<PathBuf>,
    /// The user every directory under the agent temp root must belong to
    /// (this process's effective user).
    pub owner_uid: u32,
}

fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    unsafe { libc::geteuid() }
}

/// The agent temp root Claude Code uses for this user.
pub fn default_agent_temp(uid: u32) -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from(format!("/private/tmp/claude-{uid}"))
    } else {
        PathBuf::from(format!("/tmp/claude-{uid}"))
    }
}

impl Roots {
    pub fn resolve(policy: &Policy) -> Result<Self, String> {
        let home = match &policy.roots.home {
            Some(home) => home.clone(),
            None => std::env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(PathBuf::from)
                .ok_or("HOME is not set and janitor.toml names no [roots] home")?,
        };
        if !home.is_absolute() {
            return Err("the janitor's home root must be absolute".into());
        }
        let (_, caches) = crate::host_state::host_directory_candidates();
        let mut host_caches: Vec<PathBuf> = caches
            .into_iter()
            .chain(crate::host_state::default_host_cache_dir())
            .map(|path| std::fs::canonicalize(&path).unwrap_or(path))
            .collect();
        host_caches.sort();
        host_caches.dedup();
        Ok(Self {
            agent_temp: policy
                .roots
                .agent_temp
                .clone()
                .unwrap_or_else(|| default_agent_temp(uid())),
            volume: policy
                .roots
                .volume
                .clone()
                .unwrap_or_else(|| PathBuf::from("/")),
            home,
            host_caches,
            owner_uid: uid(),
        })
    }

    pub fn caches(&self) -> PathBuf {
        self.home.join("Library/Caches")
    }

    pub fn derived_data(&self) -> PathBuf {
        self.home.join("Library/Developer/Xcode/DerivedData")
    }

    pub fn cargo(&self) -> PathBuf {
        self.home.join(".cargo")
    }

    /// Why the agent temp root's scratchpad directory `s/` (with the root
    /// above it) may not be trusted, if it may not; `missing` included.
    fn scratch_root_distrust(&self) -> Option<&'static str> {
        scratch::untrusted_directory(&self.agent_temp, self.owner_uid)
            .or_else(|| scratch::untrusted_directory(&self.agent_temp.join("s"), self.owner_uid))
    }

    fn is_host_cache(&self, path: &Path) -> bool {
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.host_caches.contains(&real)
    }
}

/// How far a pass goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Propose only (`janitor plan`).
    Plan,
    /// Propose and list tool steps, remove nothing (`run --dry-run`).
    DryRun,
    /// Remove, run tools, notify, write the receipt.
    Apply,
}

/// Everything a pass reads from the outside world, replaceable in tests.
pub struct Seams<'a> {
    pub now_ms: u64,
    pub free: &'a mut dyn FnMut(&Path) -> Option<u64>,
    pub cwds: &'a mut dyn FnMut() -> Cwds,
    pub tool: &'a mut toolgc::Runner<'a>,
    pub notify: &'a mut dyn FnMut(&str) -> bool,
    /// Runs `aethyme` in one repository ([`repositories::serve`]).
    pub repository: &'a mut repositories::Runner<'a>,
    /// Whether host memory is critical: no repository child starts then.
    pub memory_critical: &'a mut dyn FnMut() -> bool,
    pub live_scratch: Vec<PathBuf>,
    /// What could need an old toolchain, read by the given time.
    pub toolchain_evidence: &'a mut dyn FnMut(Instant) -> toolchains::Evidence,
    /// Where package-manager tools are looked up ([`toolgc::search_path`]).
    pub tool_path: Vec<PathBuf>,
}

/// One pass's inputs.
pub struct PassInputs<'a> {
    pub host_state: &'a Path,
    pub policy: &'a Policy,
    pub roots: &'a Roots,
    pub mode: Mode,
    pub scheduled: bool,
}

/// Why a pass did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PassError {
    /// Another pass holds the janitor lock.
    Busy(String),
    Failed(String),
}

impl std::fmt::Display for PassError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

fn discover(
    inputs: &PassInputs<'_>,
    tier: Tier,
    seams: &mut Seams<'_>,
    deadline: Instant,
) -> (Discovery, Cwds) {
    let _span = crate::phase_telemetry::span("host_janitor_discover");
    let roots = inputs.roots;
    let ages = inputs.policy.ages(tier);
    let now = seams.now_ms;
    let mut out = Discovery::default();
    // No scratch root, nothing to protect: skip the process listing.
    let cwds = if roots.scratch_root_distrust().is_none() {
        (seams.cwds)()
    } else {
        Cwds::Known(Vec::new())
    };
    scratch::discover(
        &roots.agent_temp,
        roots.owner_uid,
        ages.scratch_idle_hours,
        now,
        deadline,
        &cwds,
        &seams.live_scratch,
        &mut out,
    );
    let derived = roots.derived_data();
    rules::whole_entries(
        RuleId::DerivedData,
        &derived,
        std::slice::from_ref(&derived),
        rules::days_ago(now, ages.derived_data_days),
        deadline,
        &mut out,
    );
    let caches = roots.caches();
    rules::old_files_per_child(
        RuleId::UserCaches,
        &caches,
        rules::days_ago(now, ages.cache_days),
        deadline,
        &|name, path| {
            if rules::cache_excluded(name) {
                Some("excluded_cache")
            } else if roots.is_host_cache(path) {
                Some("aethyme_host_cache")
            } else {
                None
            }
        },
        &mut out,
    );
    let cargo = roots.cargo();
    let cargo_cutoff = rules::days_ago(now, ages.cargo_days);
    rules::old_files_per_child(
        RuleId::CargoRegistryCache,
        &cargo.join("registry/cache"),
        cargo_cutoff,
        deadline,
        &|_, _| None,
        &mut out,
    );
    for (rule, root) in [
        (RuleId::CargoRegistrySrc, cargo.join("registry/src")),
        (RuleId::CargoGitCheckouts, cargo.join("git/checkouts")),
    ] {
        rules::whole_entries(
            rule,
            &root,
            &rules::second_level(&root),
            cargo_cutoff,
            deadline,
            &mut out,
        );
    }
    let evidence_deadline = deadline.min(Instant::now() + Duration::from_secs(120));
    toolchains::discover(
        &roots.home,
        rules::days_ago(now, ages.toolchain_days),
        deadline,
        &mut || (seams.toolchain_evidence)(evidence_deadline),
        &mut out,
    );
    rules::task_outputs(
        &roots.agent_temp,
        rules::days_ago(now, ages.task_output_days),
        deadline,
        &scratch::aethyme_owned_name,
        &|path| scratch::untrusted_directory(path, roots.owner_uid),
        &mut out,
    );
    (out, cwds)
}

/// Re-judge a whole entry just before it is renamed aside.
fn recheck(
    candidate: &Candidate,
    owner_uid: u32,
    cwds: &Cwds,
    live_scratch: &[PathBuf],
    now_ms: u64,
    deadline: Instant,
) -> Option<String> {
    match candidate.rule {
        RuleId::AgentScratch => {
            let idle_hours = now_ms.saturating_sub(candidate.cutoff_ms) / (60 * 60 * 1000);
            scratch::judge(
                &candidate.root,
                &candidate.path,
                owner_uid,
                idle_hours.max(1),
                now_ms,
                deadline,
                cwds,
                live_scratch,
            )
            .err()
        }
        _ => match rules::shallow_recency(&candidate.path) {
            Some(recency) if recency < candidate.cutoff_ms => None,
            Some(_) => Some("changed since discovery".into()),
            None => Some("gone".into()),
        },
    }
}

/// The largest directories a developer can act on, each measured within
/// its own small budget.
fn top_consumers(roots: &Roots, deadline: Instant) -> Vec<Consumer> {
    let _span = crate::phase_telemetry::span("host_janitor_top_consumers");
    let mut paths: Vec<PathBuf> =
        rules::child_directories(&roots.home.join("Library/Application Support"))
            .into_iter()
            .map(|(_, path)| path)
            .collect();
    paths.push(roots.caches());
    paths.push(roots.home.join("Library/Developer"));
    // Scratchpads count only under a trusted agent temp root, and each
    // only when it is trusted itself.
    if roots.scratch_root_distrust().is_none() {
        paths.extend(
            rules::child_directories(&roots.agent_temp.join("s"))
                .into_iter()
                .map(|(_, path)| path)
                .filter(|path| scratch::untrusted_directory(path, roots.owner_uid).is_none()),
        );
    }
    let mut measured: Vec<Consumer> = Vec::new();
    for path in paths {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let each = deadline.min(now + Duration::from_secs(10));
        if let Some(usage) = crate::disk_headroom::directory_usage_bounded(&path, each) {
            measured.push(Consumer {
                path,
                bytes: usage.bytes,
            });
        }
    }
    measured.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    measured.truncate(5);
    measured
}

/// Run one pass.
pub fn pass(inputs: PassInputs<'_>, seams: &mut Seams<'_>) -> Result<PassReport, PassError> {
    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());
    let _span = crate::phase_telemetry::span("host_janitor_pass");
    pass_recorded(&inputs, seams, &recorder)
}

fn pass_recorded(
    inputs: &PassInputs<'_>,
    seams: &mut Seams<'_>,
    recorder: &crate::phase_telemetry::Recorder,
) -> Result<PassReport, PassError> {
    let policy = inputs.policy;
    let roots = inputs.roots;
    let apply = inputs.mode == Mode::Apply;
    let started = Instant::now();
    let deadline = started + policy.pass_budget;
    let free_before = (seams.free)(&roots.volume);
    let tier = policy.tier(free_before);
    let mut receipt = receipt::read(inputs.host_state);
    let decision = if inputs.scheduled {
        let _span = crate::phase_telemetry::span("host_janitor_tick");
        policy::decide_tick(policy, tier, receipt.last_routine_unix_ms, seams.now_ms)
    } else {
        TickDecision::Routine
    };
    let mut report = PassReport {
        schema: receipt::PASS_SCHEMA.into(),
        started_at_unix_ms: seams.now_ms,
        dry_run: !apply,
        trigger: match (inputs.mode, inputs.scheduled) {
            (Mode::Plan, _) => "plan",
            (_, true) => "scheduled",
            (_, false) => "manual",
        }
        .into(),
        decision: Some(decision),
        tier: Some(tier),
        free_before_bytes: free_before,
        ..PassReport::default()
    };
    let tick = TickRecord {
        at_unix_ms: seams.now_ms,
        decision,
        tier,
        free_bytes: free_before,
    };
    let recorded = if policy.repositories {
        repositories::recorded(inputs.host_state)
    } else {
        Vec::new()
    };
    let due = repositories::due(
        recorded,
        &repositories::served_by_own_service(
            &inputs.host_state.join("gc-sweep-services"),
            seams.now_ms,
        ),
        &receipt.repositories_served_unix_ms,
        tier,
        seams.now_ms,
    );
    // An idle tick with a repository due runs that turn and nothing else.
    let rules_due = decision != TickDecision::Idle;
    if !rules_due && due.is_empty() {
        crate::phase_telemetry::add("host_janitor_tick_idle", Duration::ZERO);
        report.free_after_bytes = free_before;
        report.finished_at_unix_ms = crate::storage_ledger::now_ms().max(seams.now_ms);
        report.phase_timings_ms = recorder.totals().0;
        if apply {
            receipt.last_tick = Some(tick);
            receipt::write(inputs.host_state, &mut receipt).map_err(|error| {
                PassError::Failed(format!("write the janitor receipt: {error}"))
            })?;
        }
        return Ok(report);
    }

    let mut lock = if apply {
        let directory = receipt::directory(inputs.host_state);
        std::fs::create_dir_all(&directory).map_err(|error| {
            PassError::Failed(format!("create {}: {error}", directory.display()))
        })?;
        Some(
            crate::storage_ledger::check::WorkerLock::acquire_at(
                &directory.join(receipt::LOCK_FILE),
                "host janitor",
            )
            .map_err(PassError::Busy)?,
        )
    } else {
        None
    };
    if apply {
        crate::storage_ledger::check::lower_priority();
    }
    let lost = std::cell::Cell::new(false);
    let mut beat = || {
        if let Some(lock) = lock.as_mut()
            && !lock.beat()
        {
            lost.set(true);
        }
    };
    if apply && rules_due {
        let cargo = roots.cargo();
        let mut parents = vec![
            roots.derived_data(),
            roots.home.join(".rustup/toolchains"),
            roots.home.join(".volta/tools/image/node"),
        ];
        // Interrupted scratchpad evictions are swept only from a trusted `s/`.
        if roots.scratch_root_distrust().is_none() {
            parents.push(roots.agent_temp.join("s"));
        }
        parents.extend(rules::second_level(&cargo.join("registry/src")));
        parents.extend(rules::second_level(&cargo.join("git/checkouts")));
        for parent in parents {
            rules::sweep_aside(&parent, &mut beat, deadline);
        }
    }

    // The rules and tools may spend half the pass while a repository waits;
    // under pressure they could otherwise use all of it on every tick.
    let rules_deadline = if due.is_empty() {
        deadline
    } else {
        started + policy.pass_budget / 2
    };
    let (discovery, cwds) = if rules_due {
        discover(inputs, tier, seams, rules_deadline)
    } else {
        (Discovery::default(), Cwds::Known(Vec::new()))
    };
    report.budget_exhausted |= discovery.deadline_hit;
    report.candidates_total = discovery.candidates.len() as u64;
    for skip in &discovery.skipped {
        receipt::rule(&mut report, skip.rule).kept += 1;
    }
    report.skipped_total = discovery.skipped.len() as u64;
    report.skipped = discovery.skipped;
    for candidate in &discovery.candidates {
        let totals = receipt::rule(&mut report, candidate.rule);
        totals.candidates += 1;
        totals.candidate_bytes = totals.candidate_bytes.saturating_add(candidate.bytes);
    }
    report.candidates = discovery.candidates.iter().map(Candidate::view).collect();

    if apply {
        for candidate in &discovery.candidates {
            if lost.get() {
                report
                    .errors
                    .push("the janitor lock was taken over; pass stopped".into());
                break;
            }
            if Instant::now() >= rules_deadline {
                report.budget_exhausted = true;
                break;
            }
            if matches!(candidate.rule, RuleId::RustToolchain | RuleId::NodeImage) {
                let until = deadline.min(Instant::now() + Duration::from_secs(120));
                let evidence = (seams.toolchain_evidence)(until);
                let mut kept = toolchains::needed(
                    candidate.rule,
                    &candidate.path,
                    candidate.cutoff_ms,
                    &evidence,
                );
                // rustup compares this hash when the version is installed
                // again, so it must not outlive the files. Going first is
                // safe: without it rustup only downloads again.
                if kept.is_none()
                    && candidate.rule == RuleId::RustToolchain
                    && let Some(name) = candidate.path.file_name()
                    && let Err(error) =
                        std::fs::remove_file(roots.home.join(".rustup/update-hashes").join(name))
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    kept = Some(format!("update_hash_kept: {error}"));
                }
                if let Some(reason) = kept {
                    receipt::rule(&mut report, candidate.rule).refused_at_removal += 1;
                    report
                        .errors
                        .push(format!("kept {}: {reason}", candidate.path.display()));
                    continue;
                }
            }
            let removed = rules::remove(
                candidate,
                &|candidate| {
                    recheck(
                        candidate,
                        roots.owner_uid,
                        &cwds,
                        &seams.live_scratch,
                        seams.now_ms,
                        rules_deadline,
                    )
                },
                &mut beat,
                rules_deadline,
            );
            let totals = receipt::rule(&mut report, candidate.rule);
            match removed {
                Ok(removed) => {
                    totals.removed += u64::from(removed.files > 0 || removed.bytes > 0);
                    totals.bytes_reclaimed = totals.bytes_reclaimed.saturating_add(removed.bytes);
                    totals.refused_at_removal += removed.refused;
                    report.bytes_reclaimed = report.bytes_reclaimed.saturating_add(removed.bytes);
                    report.budget_exhausted |= removed.interrupted;
                }
                Err(error) => report.errors.push(error),
            }
        }
    }

    if policy.tool_gc {
        let steps = toolgc::steps_for(tier, decision == TickDecision::Routine);
        let path = seams.tool_path.clone();
        let volume = roots.volume.clone();
        let free = &mut *seams.free;
        report.tools = toolgc::run_steps(
            &steps,
            &path,
            !apply,
            rules_deadline,
            &mut || free(&volume),
            &mut *seams.tool,
        );
    }

    report.repositories = {
        let memory_critical = &mut *seams.memory_critical;
        repositories::serve(
            &due,
            !apply,
            deadline,
            &mut || {
                beat();
                lost.get() || memory_critical()
            },
            &mut *seams.repository,
        )
    };

    let free_after = if apply {
        (seams.free)(&roots.volume)
    } else {
        free_before
    };
    report.free_after_bytes = free_after;
    let still_critical = free_after.is_some_and(|free| free < policy.tier2_below_bytes);
    if tier == Tier::Critical && still_critical {
        let top = top_consumers(
            roots,
            deadline.min(Instant::now() + Duration::from_secs(60)),
        );
        let due = receipt.last_notified_unix_ms.is_none_or(|last| {
            seams.now_ms < last || seams.now_ms - last >= policy.notify_interval_ms
        });
        if apply && policy.notify && due {
            let named: Vec<(String, u64)> = top
                .iter()
                .map(|consumer| {
                    let name = consumer
                        .path
                        .file_name()
                        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                    (name, consumer.bytes)
                })
                .collect();
            report.notified = (seams.notify)(&toolgc::notification_text(free_after, &named));
            if report.notified {
                receipt.last_notified_unix_ms = Some(seams.now_ms);
            }
        }
        report.top_consumers = Some(top);
    }
    if report.budget_exhausted {
        crate::phase_telemetry::add("host_janitor_budget_exhausted", Duration::ZERO);
    }
    report.finished_at_unix_ms = crate::storage_ledger::now_ms().max(seams.now_ms);
    crate::phase_telemetry::attach(
        "host_janitor_pass",
        json!({
            "tier": tier.number(),
            "decision": decision,
            "candidates": report.candidates_total,
            "kept": report.skipped_total,
            "bytes_reclaimed": report.bytes_reclaimed,
            "budget_exhausted": report.budget_exhausted,
            "repositories_due": due.len(),
            "repositories_served": report.repositories.len(),
        }),
    );
    report.phase_timings_ms = recorder.totals().0;
    if apply {
        receipt.last_tick = inputs.scheduled.then_some(tick).or(receipt.last_tick);
        if decision == TickDecision::Routine {
            // Even a pass the budget cut short counts: retrying the whole
            // routine every tick is the cost this cadence exists to avoid.
            receipt.last_routine_unix_ms = Some(seams.now_ms);
        }
        let served = &mut receipt.repositories_served_unix_ms;
        // Not `recorded`: a repository on an unmounted volume keeps its place.
        let known = repositories::ever_recorded(inputs.host_state);
        served.retain(|path, _| known.contains(path));
        for turn in &report.repositories {
            // A failed turn counts too, so one broken repository cannot keep
            // the others waiting; its outcome is in the receipt.
            // A refused drain is asked again on the next tick instead.
            if turn.counts() {
                served.insert(turn.repository.clone(), seams.now_ms);
            }
        }
        receipt.last_pass = Some(report.clone());
        receipt.last_error = None;
        receipt::write(inputs.host_state, &mut receipt)
            .map_err(|error| PassError::Failed(format!("write the janitor receipt: {error}")))?;
    }
    drop(lock);
    Ok(report)
}

/// Record a pass that could not start (an invalid configuration, a refused
/// service tick) so `status` shows it.
fn record_error(host_state: &Path, error: &str) {
    let mut receipt: Receipt = receipt::read(host_state);
    receipt.last_error = Some(error.to_string());
    crate::warn_unrecorded(
        "record the host janitor error",
        receipt::write(host_state, &mut receipt),
    );
}

const USAGE: &str = "aethyme storage janitor — tiered cleanup of regenerable host caches and
idle agent scratch, and a cleanup turn for each recorded repository
without a cleanup service of its own

  janitor plan [--json]           what a pass would remove now, per rule (no deletion)
  janitor run [--dry-run] [--scheduled] [--json]
                                  one pass; --scheduled applies the cheap-tick
                                  cadence (the service runs this)
  janitor status [--json]         the receipt: last tick, last pass, cadence state
  janitor service plan|status [--json]
  janitor service install --confirm <digest> [--json]
  janitor service activate|deactivate|uninstall --confirm <digest> [--json]
  janitor service refresh [--json]
                                  the opt-in macOS LaunchAgent com.aethyme.host-janitor
                                  (every 1800 s), pinned to the installer-managed runtime

Policy: defaults, overridden by <host state>/janitor.toml.
";

fn print_json(value: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
    );
}

/// The CLI shows at most this many candidates and skips (totals stay exact).
const CLI_LIST_LIMIT: usize = 200;

fn human(bytes: u64) -> String {
    crate::storage_ledger::check::human(bytes)
}

fn optional_human(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "unknown".into(), human)
}

fn print_pass(report: &PassReport) {
    let tier = report.tier.map_or(0, Tier::number);
    let decision = report.decision.map_or("unknown".to_string(), |decision| {
        serde_json::to_value(decision)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default()
    });
    println!(
        "host janitor{}: tier {tier}, {decision}; free {} -> {}; reclaimed {}{}",
        if report.dry_run { " (dry run)" } else { "" },
        optional_human(report.free_before_bytes),
        optional_human(report.free_after_bytes),
        human(report.bytes_reclaimed),
        if report.budget_exhausted {
            "; stopped at its time budget"
        } else {
            ""
        }
    );
    for (rule, totals) in &report.rules {
        println!(
            "  {rule}: {} candidates ({}), removed {} ({}), kept {}",
            totals.candidates,
            human(totals.candidate_bytes),
            totals.removed,
            human(totals.bytes_reclaimed),
            totals.kept
        );
    }
    for tool in &report.tools {
        println!("  tool {}: {}", tool.step, tool.outcome);
    }
    for turn in &report.repositories {
        println!(
            "  repository {}: sweep {}{}",
            turn.repository.display(),
            turn.sweep,
            turn.drain
                .as_ref()
                .map_or_else(String::new, |drain| format!(", trash drain {drain}"))
        );
    }
    let mut largest = report.candidates.clone();
    largest.sort_by_key(|candidate| std::cmp::Reverse(candidate.bytes));
    for candidate in largest.iter().take(10) {
        println!(
            "  {} {} {}",
            if report.dry_run {
                "would remove"
            } else {
                "removed"
            },
            human(candidate.bytes),
            candidate.path.display()
        );
    }
    if let Some(top) = &report.top_consumers {
        println!("  free space is critical; largest directories:");
        for consumer in top {
            println!("    {} {}", human(consumer.bytes), consumer.path.display());
        }
    }
    for error in &report.errors {
        println!("  Error: {error}");
    }
}

fn pass_json(report: &PassReport) -> serde_json::Value {
    let mut report = report.clone();
    report.candidates.truncate(CLI_LIST_LIMIT);
    report.skipped.truncate(CLI_LIST_LIMIT);
    serde_json::to_value(report).unwrap_or_default()
}

fn production_pass(
    host_state: &Path,
    mode: Mode,
    scheduled: bool,
) -> Result<PassReport, PassError> {
    let policy = Policy::load(host_state).map_err(PassError::Failed)?;
    let roots = Roots::resolve(&policy).map_err(PassError::Failed)?;
    let uid = uid();
    let home = roots.home.clone();
    let mut free = |path: &Path| crate::disk_headroom::available_bytes(path);
    let mut cwds = || scratch::process_cwds(uid, Duration::from_secs(30));
    let mut tool = |program: &Path, args: &[&str], timeout: Duration| {
        toolgc::run_bounded(program, args, timeout, &home)
    };
    let mut notify = |text: &str| toolgc::notify(text);
    // The service runs the installer-managed pair, so children match it.
    let own = std::env::current_exe()
        .map_err(|error| PassError::Failed(format!("resolve this executable: {error}")))?;
    let mut repository = |path: &Path, args: &[&str], timeout: Duration| {
        toolgc::run_bounded_in(&own, args, timeout, &home, Some(path))
    };
    let mut toolchain_evidence = |deadline: Instant| toolchains::Evidence {
        pins: match toolgc::resolve("git", &toolgc::search_path(&home)) {
            Some(git) => {
                let ever: Vec<PathBuf> = repositories::ever_recorded(host_state)
                    .into_iter()
                    .collect();
                let recorded = repositories::recorded(host_state);
                toolchains::pins(&home, &recorded, &ever, &git, deadline)
            }
            None => Err("git was not found".into()),
        },
        open: scratch::process_paths(uid, "cwd,txt,mem", Duration::from_secs(30)),
    };
    let mut memory_critical = || crate::checkout_trash::sample_host_pressure().memory_critical;
    let mut seams = Seams {
        now_ms: crate::storage_ledger::now_ms(),
        free: &mut free,
        cwds: &mut cwds,
        tool: &mut tool,
        notify: &mut notify,
        repository: &mut repository,
        memory_critical: &mut memory_critical,
        live_scratch: scratch::live_aethyme_scratch(),
        toolchain_evidence: &mut toolchain_evidence,
        tool_path: toolgc::search_path(&roots.home),
    };
    pass(
        PassInputs {
            host_state,
            policy: &policy,
            roots: &roots,
            mode,
            scheduled,
        },
        &mut seams,
    )
}

fn status(host_state: &Path, json_output: bool) -> u8 {
    let receipt = receipt::read(host_state);
    let policy = Policy::load(host_state);
    let legacy = service::legacy_service();
    if json_output {
        print_json(&json!({
            "schema": "aethyme.host-janitor-status/v1",
            "receipt": receipt,
            "config": {
                "path": host_state.join(policy::CONFIG_FILE),
                "valid": policy.is_ok(),
                "error": policy.as_ref().err(),
                "policy": policy.as_ref().ok(),
            },
            "legacy_service": legacy,
        }));
        return crate::exit_status::SUCCESS;
    }
    match &receipt.last_tick {
        Some(tick) => println!(
            "last tick: {} ms ago, tier {}, {:?}",
            crate::storage_ledger::now_ms().saturating_sub(tick.at_unix_ms),
            tick.tier.number(),
            tick.decision
        ),
        None => println!("last tick: none recorded"),
    }
    match receipt.last_routine_unix_ms {
        Some(at) => println!(
            "last routine: {} h ago",
            crate::storage_ledger::now_ms().saturating_sub(at) / 3_600_000
        ),
        None => println!("last routine: never"),
    }
    if let Some(pass) = &receipt.last_pass {
        print_pass(pass);
    }
    if let Some(error) = &receipt.last_error {
        println!("Error (last attempt): {error}");
    }
    if let Err(error) = &policy {
        println!("Error: janitor.toml is invalid, passes refuse to run: {error}");
    }
    if let Some(legacy) = legacy {
        println!("Warning: {}", legacy.advice);
    }
    crate::exit_status::SUCCESS
}

/// `aethyme storage janitor ...`
pub fn cli(args: &[String]) -> u8 {
    let json_output = args.iter().any(|arg| arg == "--json");
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{USAGE}");
        return crate::exit_status::SUCCESS;
    }
    let Some(host_state) = crate::host_state::default_host_state_dir() else {
        eprintln!("Error: the host state directory cannot be resolved");
        return crate::exit_status::ENVIRONMENT;
    };
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    match args.first().map(String::as_str) {
        Some("plan") | Some("run") => {
            let plan = args[0] == "plan";
            let mode = if plan {
                Mode::Plan
            } else if flag("--dry-run") {
                Mode::DryRun
            } else {
                Mode::Apply
            };
            let scheduled = flag("--scheduled");
            if scheduled
                && mode == Mode::Apply
                && let Err(error) = service::verify_scheduled_tick()
            {
                let message = format!("refused service tick: {error}");
                record_error(&host_state, &message);
                eprintln!("Error: {message}");
                return crate::exit_status::REFUSED;
            }
            match production_pass(&host_state, mode, scheduled) {
                Ok(report) => {
                    if json_output {
                        print_json(&pass_json(&report));
                    } else {
                        print_pass(&report);
                    }
                    crate::exit_status::SUCCESS
                }
                Err(PassError::Busy(message)) => {
                    eprintln!("another janitor pass is running: {message}");
                    if scheduled {
                        crate::exit_status::SUCCESS
                    } else {
                        crate::exit_status::REFUSED
                    }
                }
                Err(PassError::Failed(message)) => {
                    if mode == Mode::Apply {
                        record_error(&host_state, &message);
                    }
                    eprintln!("Error: {message}");
                    crate::exit_status::FAILED
                }
            }
        }
        Some("status") => status(&host_state, json_output),
        Some("service") => service::cli(&args[1..]),
        None | Some("help") => {
            print!("{USAGE}");
            if args.is_empty() {
                crate::exit_status::USAGE
            } else {
                crate::exit_status::SUCCESS
            }
        }
        Some(other) => {
            eprintln!("Error: unknown janitor command {other:?}\n\n{USAGE}");
            crate::exit_status::USAGE
        }
    }
}

#[cfg(test)]
mod repositories_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod toolchains_tests;
