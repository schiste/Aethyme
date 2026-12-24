//! One archiving pass: scan, link, judge, then (with `apply`) archive the
//! eligible transcripts largest first, so space comes back early. Plus the
//! status and restore entry points the CLI shares.

use super::agents::{self, AgentProbe, ClaudeProcess, SystemAgents};
use super::archive::{self, ArchiveContext, Hooks, NoHooks, RestorePlan, Restored};
use super::config::EnabledSource;
use super::eligibility::{self, Facts, Linkage, SkipReason};
use super::first_run::{self, FirstRunStatus, Gate};
use super::index::{ArchiveRow, Index};
use super::linkage::{self, BrokerDbs};
use super::open_files::{OpenFileProbe, OpenFiles, SystemProbe};
use super::pacing::{self, Pacer};
use super::providers::{self, Provider, Transcript};
use super::safe_fs::{self, Root};
use super::{Environment, LaneLock, TranscriptsConfig};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod cadence;
mod counters;
mod discovery;
mod eligible;
mod health;
mod housekeeping;
mod liveness;
mod pass;
mod removals;
mod report;
mod restore;
mod roots;
mod status;
mod views;
mod worker;

use cadence::record_worker_pass;
use cadence::worker_pass_due;
use discovery::full_discovery_due;
use discovery::kept_by_known_links;
#[cfg(test)]
pub(crate) use health::linkage_advice_from;
pub(crate) use health::linkage_degraded_advice;
use health::pass_health;
use health::record_pass_health;
use housekeeping::append_run_log;
use housekeeping::archive_present;
use housekeeping::last_run;
use housekeeping::reconcile_index;
use liveness::agent_check;
use liveness::claude_check;
use liveness::open_state;
pub(crate) use pass::run_pass;
pub(crate) use restore::restore;
pub(crate) use status::archived_rows;
pub(crate) use status::status;
pub(crate) use worker::acknowledge_manual_apply;
pub(crate) use worker::run_worker_lane;
#[cfg(test)]
pub(crate) use worker::worker_pass;

pub const RUN_SCHEMA: &str = "aethyme.transcripts-archive/v1";

pub const STATUS_SCHEMA: &str = "aethyme.transcripts-status/v1";

/// How long one host-wide open-file observation serves the transcripts a
/// pass judges, including the check right before an original is removed;
/// an older observation is replaced before it is used again. Each costs
/// most of a second on a busy host, so one per transcript dominated a pass.
pub(crate) const OPEN_LISTING_MAX_AGE: Duration = Duration::from_secs(30);

/// Published copies whose originals are removed together, judged against
/// one open-file observation taken after the last of them was verified;
/// a batch is also flushed once its first copy is this old, when space
/// runs out, and at the end of every pass.
pub(crate) const REMOVAL_BATCH_FILES: usize = 200;

pub(crate) const REMOVAL_BATCH_AGE: Duration = Duration::from_secs(60);

/// Wall time one background-worker pass may spend; the next pass resumes.
pub(crate) const WORKER_RUN_BUDGET: Duration = Duration::from_secs(10 * 60);

/// Every repository's detached worker runs the transcripts lane, and the
/// lane's work is host-wide. After a worker pass that found nothing to
/// archive and finished within its budget, the next worker pass on this
/// host waits this long: transcripts become eligible after days of
/// inactivity, so a quarter of an hour changes no verdict. On the busiest
/// host 189 worker passes ran in 10.7 h (median gap 113 s, 24,011 s in
/// all) and 184 of them found nothing eligible.
pub(crate) const WORKER_PASS_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// The last worker pass's outcome, in the transcripts host directory.
const LAST_WORKER_PASS_FILE: &str = "last-worker-pass.json";

/// What the next worker pass needs to know about the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
struct LastWorkerPass {
    at_ms: i64,
    /// It found nothing to archive and was not cut short by its budget.
    idle: bool,
}

/// Examples of skipped transcripts a report lists (all are counted).
const MAX_SKIPPED_EXAMPLES: usize = 50;

/// The run log rotates past this size.
const RUN_LOG_MAX_BYTES: u64 = 1024 * 1024;

pub(crate) const RUN_LOG: &str = "runs.jsonl";

/// How one pass runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Options {
    /// Archive, rather than only report what would be archived.
    pub apply: bool,
    /// Stop starting new files after this long.
    pub budget: Option<Duration>,
}

/// One transcript in a report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TranscriptView {
    pub provider: Provider,
    pub path: PathBuf,
    pub destination: PathBuf,
    pub agent_session_id: Option<String>,
    pub bytes: u64,
}

/// One archived transcript in a report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchivedView {
    pub provider: Provider,
    pub path: PathBuf,
    pub destination: PathBuf,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub sha256: String,
    pub resumed: bool,
}

/// One skipped transcript in a report. Interactive output shows the path;
/// the run log keeps only the session id and the reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedView {
    pub path: PathBuf,
    pub agent_session_id: Option<String>,
    pub reason: SkipReason,
    pub detail: String,
}

/// Why a pass could not trust "unlinked": counts and flags only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct LinkageIssues {
    /// Broker databases that could not be read.
    pub unreadable_databases: u64,
    /// The worktree registry could not be read completely.
    pub registry_incomplete: bool,
    /// The transcript index could not be read.
    pub index_unreadable: bool,
    /// Live session holders or their open files could not all be listed.
    pub live_holders_incomplete: bool,
}

/// Index meta keys for pass health.
const META_DEGRADED_PASSES: &str = "consecutive_degraded_passes";

const META_LAST_ISSUES: &str = "last_linkage_issues";

/// Consecutive degraded passes before `broker status` advises.
pub(crate) const DEGRADED_PASSES_FOR_ADVICE: u64 = 3;

/// When a pass last read every source of links, in milliseconds.
const META_LAST_FULL_DISCOVERY: &str = "last_full_link_discovery_ms";

/// A pass with nothing left to judge still reads every source of links this
/// often, so a new repository's database is known before its sessions end.
pub(crate) const FULL_DISCOVERY_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// What one pass found and did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunReport {
    pub schema: &'static str,
    pub enabled: bool,
    /// `default` (no explicit `archive` setting) or `settings`.
    pub enabled_source: EnabledSource,
    /// The first-run gate this pass saw: `open`, or for a background pass
    /// on a default-on host `notice_pending`/`waiting` (nothing was done).
    pub first_run_gate: Gate,
    pub apply: bool,
    /// `acquired`, `busy` (another run holds it; nothing was done) or
    /// `not_taken` (a dry run reads only).
    pub lock: &'static str,
    pub examined: u64,
    /// Transcript tails read for their last record's timestamp (only for
    /// transcripts whose modification time was old enough).
    pub record_tails_read: u64,
    /// Old transcripts the links already in the index kept, before any tail
    /// read or link discovery.
    pub kept_by_known_links: u64,
    /// Old transcripts a process kept (it has them open, or its agent may
    /// still run), before any link discovery.
    pub kept_by_processes: u64,
    /// `full` (every source of links was read), `live_holders_only` (nothing
    /// was left to judge) or `not_run`.
    pub link_discovery: &'static str,
    /// Directory entries the scan listed and the ones it stated.
    pub scan_entries_listed: u64,
    pub scan_entries_stated: u64,
    pub eligible: Vec<TranscriptView>,
    pub eligible_bytes: u64,
    pub archived: Vec<ArchivedView>,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub resumed: u64,
    pub verify_failures: u64,
    pub skipped: BTreeMap<String, u64>,
    pub skipped_examples: Vec<SkippedView>,
    pub leftover_temps_removed: u64,
    /// Index rows whose archive had been moved away (for example by
    /// `codex unarchive`), dropped so totals never overcount.
    pub reconciled_missing: u64,
    pub unreadable_entries: u64,
    pub scan_truncated: bool,
    pub broker_databases: u64,
    pub links_added: u64,
    /// True when a broker database or a live-holder listing could not be
    /// read this pass: unlinked transcripts were then all skipped.
    pub linkage_degraded: bool,
    /// What could not be read, by kind (counts and flags; no paths).
    pub linkage_issues: LinkageIssues,
    /// Host-wide open-file observations taken (one serves every provider
    /// root and every transcript judged while it is young enough).
    pub open_listings: u64,
    /// Observations taken because the previous one outgrew
    /// [`OPEN_LISTING_MAX_AGE`].
    pub open_observation_refreshes: u64,
    /// Open-state judgements served by an observation, in total and at most
    /// by one observation.
    pub open_files_judged: u64,
    pub open_files_judged_max_per_observation: u64,
    /// Batches of removals, each judged against its own observation.
    pub removal_batches: u64,
    /// Originals kept at removal, and their copies discarded: open in the
    /// batch observation (also `open_by_process`), the batch observation
    /// incomplete (also `open_check_unavailable`), or changed in size, mtime
    /// or identity since compression (also `modified_during_compression`).
    pub removals_refused_open: u64,
    pub removals_refused_unobserved: u64,
    pub removals_refused_changed: u64,
    /// Full syncs that fell back to `fsync` (macOS file systems refusing
    /// `F_FULLFSYNC`).
    pub full_sync_fallbacks: u64,
    pub paced_bytes_per_second: Option<u64>,
    pub pacing_slept_ms: u64,
    pub budget_exhausted: bool,
    /// Set when no remaining eligible transcript fits in the free space of
    /// its archive volume (`size/3 + 256 MiB`): the pass stopped.
    pub insufficient_space: bool,
    pub phases_ms: BTreeMap<String, u64>,
    pub warnings: Vec<String>,
}

/// The validated roots one pass works beneath.
struct Roots {
    /// The Codex home: Codex sources and their archives.
    codex: Option<Root>,
    /// `archived_sessions` when it is a symbolic link to elsewhere: Codex
    /// archives then live beneath this root instead of the Codex home.
    codex_archive: Option<Root>,
    /// Claude Code's `projects/` directory: Claude sources.
    claude: Option<Root>,
    /// Aethyme's transcript state: Claude archives.
    state: Option<Root>,
}

/// Probes one pass reads the host through.
pub(crate) struct Probes<'a, P> {
    pub open_files: &'a mut OpenFiles<P>,
    pub agents: &'a mut dyn AgentProbe,
}

/// What the archiving half of a pass shares.
struct Pass<'a> {
    environment: &'a Environment,
    config: &'a TranscriptsConfig,
    options: Options,
    index: &'a Index,
    layout: &'a providers::Layout,
    roots: &'a Roots,
    now_ms: i64,
}

/// `transcripts status`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusReport {
    pub schema: &'static str,
    pub enabled: bool,
    /// `default` (no explicit `archive` setting) or `settings`.
    pub enabled_source: EnabledSource,
    /// Whether the background worker may archive yet (default-on hosts wait
    /// 24 hours after the `broker status` notice).
    pub first_run: FirstRunStatus,
    pub settings_file: PathBuf,
    pub config: TranscriptsConfig,
    pub archived_files: u64,
    /// Bytes the archived transcripts took before compression.
    pub archived_bytes_before: u64,
    /// Bytes they take now.
    pub archived_bytes_after: u64,
    /// Bytes an archive pass could move right now (empty when disabled).
    pub reclaimable_now_bytes: u64,
    pub eligible_now: u64,
    pub skipped_now: BTreeMap<String, u64>,
    pub counters: BTreeMap<String, u64>,
    pub lock_holder: Option<String>,
    pub last_run: Option<serde_json::Value>,
    /// Whether session links could be read, now and over recent passes.
    pub linkage: LinkageStatus,
    /// Sources kept because their copy could not be made durable.
    pub durability: DurabilityStatus,
    pub warnings: Vec<String>,
}

/// Linkage health in `transcripts status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LinkageStatus {
    pub degraded_now: bool,
    pub issues_now: LinkageIssues,
    /// Applied passes in a row that were degraded.
    pub consecutive_degraded_passes: u64,
    pub last_pass_issues: Option<LinkageIssues>,
}

/// Durability health in `transcripts status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DurabilityStatus {
    /// Transcripts left in place because a sync of their copy failed.
    pub sources_kept_sync_failed: u64,
    /// Full syncs that fell back to `fsync` (`F_FULLFSYNC` unsupported).
    pub full_sync_fallbacks: u64,
    /// Restores that published and have not finished removing their archive
    /// (the next `restore` of the same transcript finishes them).
    pub restore_intents_pending: u64,
}

#[cfg(test)]
mod worker_cadence_tests {
    use super::*;

    fn report(eligible: usize, budget_exhausted: bool) -> RunReport {
        let mut report = RunReport::new(&TranscriptsConfig::default(), true);
        report.first_run_gate = Gate::Open;
        report.budget_exhausted = budget_exhausted;
        report.eligible = (0..eligible)
            .map(|index| TranscriptView {
                provider: Provider::Claude,
                path: PathBuf::from(format!("transcript-{index}.jsonl")),
                destination: PathBuf::from(format!("archive-{index}.jsonl.zst")),
                agent_session_id: None,
                bytes: 1,
            })
            .collect();
        report
    }

    #[test]
    fn an_idle_pass_defers_the_next_worker_pass_on_the_host() {
        let dir = tempfile::tempdir().unwrap();
        let interval = i64::try_from(WORKER_PASS_INTERVAL.as_millis()).unwrap();
        let at = 1_800_000_000_000_i64;
        // No record: due.
        assert!(worker_pass_due(dir.path(), at));
        record_worker_pass(dir.path(), &report(0, false), at);
        assert!(!worker_pass_due(dir.path(), at + 1));
        assert!(!worker_pass_due(dir.path(), at + interval - 1));
        assert!(worker_pass_due(dir.path(), at + interval));
        // A clock that went back runs the pass.
        assert!(worker_pass_due(dir.path(), at - 1));
        // A pass that found work, or ran out of budget, does not defer.
        record_worker_pass(dir.path(), &report(1, false), at);
        assert!(worker_pass_due(dir.path(), at + 1));
        record_worker_pass(dir.path(), &report(0, true), at);
        assert!(worker_pass_due(dir.path(), at + 1));
        // An unreadable record runs the pass.
        std::fs::write(dir.path().join(LAST_WORKER_PASS_FILE), b"{").unwrap();
        assert!(worker_pass_due(dir.path(), at + 1));
    }
}
