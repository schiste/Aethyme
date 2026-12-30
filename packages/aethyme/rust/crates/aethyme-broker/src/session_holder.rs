//! Which agent process holds a session (#393).
//!
//! A session id used to be a bearer token: any process that knew `694` could
//! submit, push or force-push for session 694. The holder is the long-lived
//! agent process that started or adopted the session, identified by its pid
//! and start time so a recycled pid is not mistaken for it.
//!
//! An environment token cannot carry this. Agent harnesses run every command
//! in a fresh shell, so nothing exported by one command reaches the next. What
//! does persist is the process tree: each of those shells is a child of the
//! same agent runtime. The caller is therefore the nearest ancestor that is a
//! known agent runtime (`claude`, `codex`), or the process named by
//! `AETHYME_AGENT_PID`.
//!
//! A caller with no such ancestor -- an operator script reparented to launchd,
//! a CI job -- is unidentified. It is let through: refusing it would break
//! every unattended script, and it cannot be told apart from a second agent
//! anyway.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

mod binding;
mod caller;
mod descendants;
mod foreign;
mod holder_queries;
mod kinfo_retries;
mod lease_expiry;
mod lease_reads;
mod lineage;
mod lstart;
mod native_listing;
mod observation_memory;
mod observe;
mod observe_budget;
mod open_files;
mod pass_due_marks;
mod pass_keep_reason;
mod pass_listing;
mod pass_open_files;
mod pass_probe_marks;
mod pass_refresh;
mod pass_rescue_marks;
mod pass_snapshot;
mod provenance;
mod runtime_names;
mod snapshot;
mod start_times;
mod table_queries;
mod task_lease_types;

use binding::abbreviate;
pub use binding::admit;
pub use binding::bind;
pub use caller::caller;
pub use caller::caller_in;
pub use foreign::find_foreign;
pub(crate) use foreign::foreign_process_advice;
#[cfg(not(target_os = "linux"))]
pub(crate) use foreign::working_directories;
pub(crate) use holder_queries::held_by_caller;
pub(crate) use holder_queries::recorded_holder_is;
pub(crate) use holder_queries::recorded_holder_liveness;
#[cfg(any(target_os = "macos", all(test, unix)))]
use kinfo_retries::list_kinfo_with_retries;
pub(crate) use lease_expiry::task_lease_expired;
pub(crate) use lease_expiry::task_lease_renewal_due;
pub use lease_reads::recorded_holder;
pub(crate) use lease_reads::task_lease;
pub(crate) use lease_reads::task_lease_binding_present;
#[cfg(test)]
pub(crate) use lease_reads::task_lease_from_payload;
pub(crate) use lstart::lstart_epoch_ms;
#[cfg(any(target_os = "macos", all(test, unix)))]
use native_listing::assemble_native_table;
#[cfg(any(target_os = "macos", all(test, unix)))]
use native_listing::kinfo_listing_outcome;
#[cfg(target_os = "macos")]
use native_listing::native_process_args;
#[cfg(not(target_os = "macos"))]
use native_listing::native_process_args;
use observation_memory::note_process_table_observation;
pub(crate) use observation_memory::take_last_process_table_observation;
pub(crate) use open_files::retirement_run_process_use_snapshot;
pub(crate) use open_files::retirement_run_process_use_snapshot_with_limit;
#[cfg(not(test))]
pub(crate) use open_files::trash_deleter_process_use_snapshot;
#[cfg(test)]
pub(crate) use open_files::trash_deleter_process_use_snapshot;
#[cfg(test)]
use provenance::operation_agent_identity;
pub(crate) use provenance::operation_agent_provenance;
use runtime_names::is_agent_runtime;
pub(crate) use runtime_names::is_shared_agent_service;
#[cfg(any(target_os = "linux", test))]
#[cfg(test)]
use start_times::linux_start_seconds;
pub(crate) use start_times::own_start_epoch_ms;
pub(crate) use start_times::starts_differ;

pub(crate) const PROCESS_TABLE_TIMEOUT: Duration = Duration::from_secs(2);

const PROCESS_TABLE_STREAM_LIMIT: usize = 4 * 1024 * 1024;

/// Environment override for the caller's agent process: a pid, or `0`/`none`
/// to declare the caller unidentified.
pub const AGENT_PID_ENV: &str = "AETHYME_AGENT_PID";

/// The finite holder lease written by current broker builds. Expiry is only
/// actionable when the repository explicitly enables the task-lease policy.
pub(crate) const TASK_LEASE_VERSION: u32 = 1;

pub(crate) const TASK_LEASE_DURATION_MS: i64 = 24 * 60 * 60 * 1_000;

pub(crate) const TASK_LEASE_RENEWAL_INTERVAL_MS: i64 = 5 * 60 * 1_000;

/// How long one open-file observation answers for every retirement candidate
/// of a pass. It equals the re-take interval, so a pass is covered by one
/// observation at a time (at most four per pass) instead of each of hundreds
/// of candidates asking for a system-wide `lsof`. A close resting on an
/// observation up to this old deletes nothing; checkout removal checks
/// process use again before it removes anything.
pub(crate) const TASK_CLOSE_PROCESS_USE_SNAPSHOT_MAX_AGE: Duration = Duration::from_secs(10);

/// A pass takes another open-file observation for a later retirement
/// candidate only while at least this much of its deadline remains.
const PROCESS_USE_RESNAPSHOT_MIN_BUDGET: Duration = Duration::from_secs(3);

/// At most one open-file observation per this interval within a pass.
const PROCESS_USE_RESNAPSHOT_MIN_INTERVAL: Duration = Duration::from_secs(10);

/// At most this many open-file observations per pass.
const PROCESS_USE_MAX_SNAPSHOTS_PER_PASS: usize = 4;

/// A failed process-table snapshot is retried at once, then again only after
/// this interval: a `ps` that timed out once on a loaded host usually answers
/// a few seconds later, and one failure must not leave a whole pass unknown.
pub(crate) const PROCESS_TABLE_RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// At most this many process-table retries per pass.
pub(crate) const PROCESS_TABLE_MAX_RETRIES_PER_PASS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaskLease {
    pub version: u32,
    pub duration_ms: i64,
}

/// Outcome of an explicit same-holder task-lease heartbeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskLeaseHeartbeat {
    /// The five-minute renewal interval elapsed and a new holder event landed.
    Renewed,
    /// The current binding is still fresh; only session activity was touched.
    Current,
    /// A valid legacy binding was upgraded by its current holder under guard.
    Upgraded,
    /// The current process is not the exact recorded holder.
    NotHolder,
    /// The holder event or lease version is malformed or unsupported.
    LegacyProtected,
}

/// Whether an unsupported command safely removed age-expiry authority before
/// it was allowed to act for the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskLeaseDowngrade {
    NotFinite,
    Downgraded,
    NotHolder,
}

/// One agent process, as identified by `ps`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentProcess {
    pub pid: i64,
    /// `ps -o lstart` text. Paired with the pid so a recycled pid is a
    /// different process.
    pub started: String,
    pub command: String,
}

/// Who is running this broker command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    Agent(AgentProcess),
    Unidentified,
}

#[derive(Debug, Clone)]
struct ProcessRow {
    ppid: i64,
    started: String,
    /// The command line, as `ps -o args` prints it with whitespace runs
    /// collapsed. A native listing reads it only when it is first needed.
    args: std::sync::OnceLock<String>,
    /// The short command name a native listing shows, `(name)` like `ps`,
    /// when the command line itself cannot be read.
    comm: String,
    /// The start in epoch seconds as the kernel reported it (a native
    /// listing); `None` for a `ps` row, whose `started` text is parsed.
    started_epoch_s: Option<i64>,
}

/// One snapshot of the process table: a single `ps` call, walked in memory.
#[derive(Debug, Default)]
pub struct ProcessTable {
    rows: HashMap<i64, ProcessRow>,
}

/// How one attempt to snapshot the process table ended.
#[derive(Debug)]
pub(crate) enum ProcessTableObservation {
    Complete(ProcessTable),
    /// The host refused to list processes to this caller (typically a
    /// sandboxed command). Retrying within the same command cannot help.
    Denied,
    /// Timed out, truncated, or failed for another reason; a later retry may
    /// succeed.
    Failed,
}

/// How far apart two readings of one process's start may be and still name
/// the same process (see [`ProcessTable::proves_gone`]).
pub(crate) const START_MATCH_TOLERANCE_MS: i64 = 2_000;

/// A `ps` start text read back in the repeated daylight-saving hour is off
/// by exactly this much.
const DST_SHIFT_MS: i64 = 3_600_000;

const LSTART_WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

const LSTART_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Why a native process listing is not a complete observation.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(crate) enum NativeListingFailure {
    /// The kernel refused the listing, or a read of a listed process, to
    /// this caller.
    Denied,
    Failed,
}

/// One listed process as a native read returns it.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(crate) struct NativeProcess {
    ppid: i64,
    started: String,
    comm: String,
    started_epoch_s: Option<i64>,
}

/// Fetch attempts one `KERN_PROC_ALL` listing makes at most.
#[cfg(any(target_os = "macos", all(test, unix)))]
const KINFO_FETCH_ATTEMPTS: usize = 5;

/// The process table listed natively instead of by a `ps` child: a sandboxed
/// caller may be refused the spawn, and each refusal used to leave a whole
/// retirement pass judging every holder unknown.
#[cfg(target_os = "macos")]
mod native_process_table;

/// Why a holder was bound, as recorded in the `session.holder_bound` payload.
pub mod reason {
    /// `start` or `start --adopt` created the session from this agent.
    pub const REGISTERED: &str = "registered";
    /// The session had no recorded holder; its first identified caller binds.
    pub const FIRST_USE: &str = "first_use";
    /// The recorded holder is no longer running.
    pub const HOLDER_GONE: &str = "holder_gone";
    /// `--take-over` moved the session from a live holder.
    pub const TAKE_OVER: &str = "take_over";
}

/// What a holder check concluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HolderCheck {
    /// The caller held the session already.
    Held,
    /// The caller now holds it; the payload's `reason` says why.
    Bound { reason: &'static str },
    /// The caller is not an identifiable agent and was let through unbound.
    Unidentified,
    /// The latest holder event is malformed or uses an unknown task-lease
    /// protocol. The command remains admissible under the existing policy,
    /// but this event is never replaced by an age-expiring binding.
    UnknownBinding,
}

/// Whether a PID-less session's recorded task holder is still the same
/// process. Missing and shared-service holders provide no task-specific
/// liveness evidence; incomplete observations remain unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordedHolderLiveness {
    Unbound,
    Alive,
    Gone,
    Unknown,
}

#[cfg(test)]
thread_local! {
    /// The open-file observation retirement passes on this test thread use
    /// instead of running `lsof`.
    static TEST_PROCESS_USE_SNAPSHOT: std::cell::RefCell<Option<crate::reclaim::OpenFileSnapshot>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Observations taken, in order, before falling back to the fixed one.
    static TEST_PROCESS_USE_QUEUE: std::cell::RefCell<std::collections::VecDeque<crate::reclaim::OpenFileSnapshot>> =
        const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    /// Treat every held observation as aged and unthrottled, so the next
    /// request takes a new one.
    static TEST_FORCE_PROCESS_USE_RESNAPSHOT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Queue observations retirement passes on this test thread take in order,
/// and whether a held observation is always re-taken.
#[cfg(test)]
pub(crate) fn queue_process_use_snapshots_for_tests(
    snapshots: Vec<crate::reclaim::OpenFileSnapshot>,
    force_resnapshot: bool,
) {
    TEST_PROCESS_USE_QUEUE.with(|queue| *queue.borrow_mut() = snapshots.into());
    TEST_FORCE_PROCESS_USE_RESNAPSHOT.with(|force| force.set(force_resnapshot));
}

/// Make retirement passes on this test thread observe `snapshot` instead of
/// running `lsof`; `None` restores the real observation.
#[cfg(test)]
pub(crate) fn set_process_use_snapshot_for_tests(
    snapshot: Option<crate::reclaim::OpenFileSnapshot>,
) {
    TEST_PROCESS_USE_SNAPSHOT.with(|cell| *cell.borrow_mut() = snapshot);
}

thread_local! {
    /// What the process-table observations on this thread since the last
    /// [`take_last_process_table_observation`] saw: `Some(true)` once any was
    /// complete, `Some(false)` when every one was refused.
    static LAST_PROCESS_TABLE_OBSERVATION: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    static DENY_PROCESS_TABLES_FOR_TEST: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Every process listing on this thread is refused, as in a sandbox, until
/// called again with `false`.
#[cfg(test)]
pub(crate) fn deny_process_tables_for_test(deny: bool) {
    DENY_PROCESS_TABLES_FOR_TEST.with(|denied| denied.set(deny));
}

/// The process snapshot is valid only for the holder event it observed.
/// Holder events are append-only identities, so a rebind forces a fresh
/// snapshot instead of reusing a process table captured for another owner.
#[derive(Default)]
pub(crate) struct RecordedHolderProcessTable {
    prefetched_event_ids: HashMap<i64, i64>,
    observed_event_ids: HashMap<i64, i64>,
    snapshot: Option<Option<ProcessTable>>,
    /// A failed process-table snapshot (`ps` timed out or failed) is retried
    /// at once, then after [`PROCESS_TABLE_RETRY_INTERVAL`], at most
    /// [`PROCESS_TABLE_MAX_RETRIES_PER_PASS`] times per pass, instead of
    /// answering "unknown" for every later holder.
    snapshot_retries: usize,
    snapshot_failed_at: Option<Instant>,
    /// The host refused this command the process listing (sandboxed); no
    /// snapshot is retried for the rest of the pass.
    process_listing_denied: bool,
    /// Why the last automatic close judged with this table kept its session
    /// (`AbandonmentKeepReason`); the table is the one per-pass context every
    /// exit of the close path can reach.
    keep_reason: std::cell::Cell<Option<crate::broker::AbandonmentKeepReason>>,
    /// When the last session kept for recent activity can first be due: its
    /// newest activity plus the window it was judged against.
    not_due_before_ms: std::cell::Cell<Option<i64>>,
    /// The session being judged passed the early-close safety rule
    /// (`abandonment_safety`) before its class window.
    early_safe_close: std::cell::Cell<bool>,
    /// Rescue pushes this pass has started (`session_rescue`), which bounds
    /// how many a pass may make.
    rescues_started: std::cell::Cell<u32>,
    /// The session being judged was rescued (its head verified on the
    /// remote) and is going to close.
    rescued_close: std::cell::Cell<bool>,
    /// The first activity look of the session being judged timed out.
    first_look_timed_out: std::cell::Cell<bool>,
    /// The session being judged has a checkout whose first activity probe is
    /// put off and has not run (telemetry only).
    probe_put_off: std::cell::Cell<bool>,
    process_use_snapshot: Option<(Instant, crate::reclaim::OpenFileSnapshot)>,
    /// Open-file observations this pass took, when the last one started, and
    /// whether the last request was refused by the per-pass throttle.
    process_use_snapshots_taken: usize,
    process_use_last_taken: Option<Instant>,
    process_use_throttled: bool,
    #[cfg(test)]
    snapshots_taken: usize,
    /// The next process-table snapshot, instead of running `ps`.
    #[cfg(test)]
    next_process_table_for_test: Option<Option<ProcessTable>>,
    /// The next process-table snapshot is refused, as in a sandbox.
    #[cfg(test)]
    next_process_table_denied_for_test: bool,
    /// Runs immediately before the landed lane's last HEAD and activity
    /// re-read, so a test can interleave an agent's commit there.
    #[cfg(test)]
    before_landed_close: Option<Box<dyn FnMut()>>,
}

impl RecordedHolderProcessTable {
    /// Record a failed process-table snapshot, already retried or not.
    #[cfg(test)]
    pub(crate) fn fail_process_table_for_test(
        &mut self,
        session_id: i64,
        event_id: i64,
        retried: bool,
    ) {
        self.observed_event_ids.insert(session_id, event_id);
        self.snapshot = Some(None);
        self.snapshot_retries = usize::from(retried);
        self.snapshot_failed_at = Some(Instant::now());
    }

    /// Pretend the last process-table failure happened `age` ago.
    #[cfg(test)]
    pub(crate) fn age_process_table_failure_for_test(&mut self, age: Duration) {
        self.snapshot_failed_at = self
            .snapshot_failed_at
            .and_then(|failed| failed.checked_sub(age));
    }

    /// Make the next process-table snapshot this table takes answer
    /// `snapshot` instead of running `ps`.
    #[cfg(test)]
    pub(crate) fn queue_process_table_for_test(&mut self, snapshot: Option<ProcessTable>) {
        self.next_process_table_for_test = Some(snapshot);
    }

    /// Make the next process-table snapshot this table takes be refused, as
    /// it is for a sandboxed caller.
    #[cfg(test)]
    pub(crate) fn queue_denied_process_table_for_test(&mut self) {
        self.next_process_table_denied_for_test = true;
    }

    #[cfg(test)]
    pub(crate) fn snapshots_taken_for_test(&self) -> usize {
        self.snapshots_taken
    }

    #[cfg(test)]
    pub(crate) fn install_process_use_snapshot_for_test(
        &mut self,
        snapshot: crate::reclaim::OpenFileSnapshot,
    ) {
        self.process_use_snapshot = Some((Instant::now(), snapshot));
    }

    #[cfg(test)]
    pub(crate) fn install_before_landed_close_for_test(&mut self, hook: Box<dyn FnMut()>) {
        self.before_landed_close = Some(hook);
    }

    #[cfg(test)]
    pub(crate) fn run_before_landed_close_for_test(&mut self) {
        if let Some(hook) = self.before_landed_close.as_mut() {
            hook();
        }
    }

    /// A complete process listing for the pass, as if one had been taken.
    #[cfg(test)]
    pub(crate) fn install_process_table_for_test(&mut self, snapshot: ProcessTable) {
        self.snapshot = Some(Some(snapshot));
    }

    #[cfg(test)]
    pub(crate) fn install_holder_process_table_for_test(
        &mut self,
        session_id: i64,
        event_id: i64,
        snapshot: ProcessTable,
    ) {
        self.prefetched_event_ids.insert(session_id, event_id);
        self.observed_event_ids.insert(session_id, event_id);
        self.snapshot = Some(Some(snapshot));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RecordedHolderAssessment {
    pub binding_event_id: Option<i64>,
    pub liveness: RecordedHolderLiveness,
}

/// How long `status` may spend asking `lsof` for agent working directories.
/// Past the budget the check is reported as deferred rather than slowing
/// every status call.
pub const FOREIGN_SCAN_BUDGET: std::time::Duration = std::time::Duration::from_millis(500);

/// Agent processes working in a session's worktree that do not hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignAgents {
    pub session_id: i64,
    pub holder: Option<AgentProcess>,
    pub foreign: Vec<AgentProcess>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "\
    1     0 Fri Oct  2 15:19:49 2026     /sbin/launchd
 1160     1 Fri Oct  2 15:22:48 2026     /Applications/Chau7.app/Contents/MacOS/Chau7
 1297  1160 Fri Oct  2 15:22:54 2026     /bin/zsh
 1977  1297 Fri Oct  2 15:22:59 2026     claude --resume 621c2bfc
88836  1977 Mon Oct  5 21:56:54 2026     /bin/zsh -c source snapshot
88900 88836 Mon Oct  5 21:56:55 2026     aethyme broker submit --session 7
 2000     1 Fri Oct  2 15:30:00 2026     node /usr/local/bin/codex -c x
 2023  2000 Fri Oct  2 15:30:01 2026     /opt/codex/vendor/codex-darwin-arm64 exec
 2100  2023 Fri Oct  2 15:31:00 2026     /bin/bash -lc git status
 3000     1 Fri Oct  2 15:40:00 2026     /usr/bin/nohup zsh queue.sh
";

    #[test]
    fn finite_task_lease_is_versioned_and_uses_newer_activity_as_its_clock() {
        let holder = AgentProcess {
            pid: 3731,
            started: "Fri Oct 23 08:42:41 2026".into(),
            command: "/opt/codex exec task".into(),
        };
        let payload = crate::events::session_holder_task_lease_bound_payload(
            &holder,
            "task_lease_enabled",
            None,
        );
        let event = crate::Event {
            id: 1,
            schema_version: 1,
            ts: 10_000,
            kind: crate::events::SESSION_HOLDER_BOUND.into(),
            session_id: Some(7),
            payload_json: Some(payload),
        };
        let event_timestamp_deadline = 10_000 + TASK_LEASE_DURATION_MS;
        assert_eq!(task_lease(&event), Some(TaskLease::current()));
        assert_eq!(
            task_lease_expired(&event, 1_000, event_timestamp_deadline - 1),
            Some(false),
            "a newer holder event timestamp extends the deadline"
        );
        assert_eq!(
            task_lease_expired(&event, 1_000, event_timestamp_deadline),
            Some(true)
        );
        let activity_newer_event = crate::Event {
            ts: 1_000,
            ..event.clone()
        };
        let activity_deadline = 10_000 + TASK_LEASE_DURATION_MS;
        assert_eq!(
            task_lease_expired(&activity_newer_event, 10_000, activity_deadline - 1),
            Some(false),
            "newer session activity also extends the deadline"
        );
        assert_eq!(
            task_lease_expired(&activity_newer_event, 10_000, activity_deadline),
            Some(true)
        );
        assert!(!task_lease_renewal_due(
            &event,
            event.ts + TASK_LEASE_RENEWAL_INTERVAL_MS - 1
        ));
        assert!(task_lease_renewal_due(
            &event,
            event.ts + TASK_LEASE_RENEWAL_INTERVAL_MS
        ));

        let legacy = crate::events::session_holder_bound_payload(&holder, "registered", None);
        assert_eq!(task_lease_from_payload(&legacy), None);
        for malformed in [
            r#"{"pid":1,"started":"s","command":"c","task_lease":{"version":2,"duration_ms":86400000}}"#,
            r#"{"pid":1,"started":"s","command":"c","task_lease":{"version":1,"duration_ms":86400000,"future":true}}"#,
            r#"{"pid":1,"started":"s","command":"c","task_lease":null}"#,
        ] {
            assert_eq!(task_lease_from_payload(malformed), None, "{malformed}");
        }
    }

    #[test]
    fn malformed_lease_extension_does_not_discard_live_holder_protection() {
        let temporary = tempfile::tempdir().unwrap();
        let mut store = crate::BrokerStore::open(&temporary.path().join("broker.db")).unwrap();
        let session_id = register_holder_test_session(&mut store);
        let table = ProcessTable::parse(
            "3731 1 Fri Oct 23 08:42:41 2026 /opt/codex agent --session 7\n\
             5000 1 Fri Oct 23 09:01:00 2026 /opt/codex agent --session 8\n",
        );
        let holder = table.process(3731).unwrap();
        let caller = Caller::Agent(table.process(5000).unwrap());
        let mut payload: serde_json::Value = serde_json::from_str(
            &crate::events::session_holder_bound_payload(&holder, "registered", None),
        )
        .unwrap();
        payload["task_lease"] = serde_json::json!({"version": 9, "duration_ms": 86_400_000});
        store
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session_id),
                Some(&payload.to_string()),
            )
            .unwrap();

        assert!(matches!(
            admit(&mut store, session_id, &caller, &table, false),
            Err(crate::BrokerOpError::SessionHeldByAnotherAgent {
                holder_pid: 3731,
                ..
            })
        ));
        assert_eq!(recorded_holder(&store, session_id).unwrap(), Some(holder));
    }

    #[cfg(unix)]
    fn snapshot_command(stdout: &str, stderr: &str, status: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            "printf '%s' \"$1\"; printf '%s' \"$2\" >&2; exit \"$3\"",
            "process-fixture",
            stdout,
            stderr,
            status,
        ]);
        command
    }

    #[cfg(unix)]
    #[test]
    fn process_snapshot_requires_complete_success_within_each_stream_budget() {
        let observe = |stdout: &str, stderr: &str, status: &str| {
            ProcessTable::snapshot_with_budget(
                &mut snapshot_command(stdout, stderr, status),
                Duration::from_secs(2),
                TABLE.len(),
            )
        };
        let complete = observe(TABLE, "", "0").expect("exact-cap complete snapshot");
        assert_eq!(
            complete.process(1977).unwrap().command,
            "claude --resume 621c2bfc"
        );
        assert!(complete.is_alive(&complete.process(1977).unwrap()));
        assert!(observe(&format!("{TABLE} "), "", "0").is_none());
        assert!(observe(TABLE, &"x".repeat(TABLE.len() + 1), "0").is_none());
        assert!(observe(TABLE, "", "7").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn process_snapshot_deadline_and_spawn_failure_are_unavailable() {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            "printf '%s' \"$1\"; exec /bin/sleep 5",
            "process-fixture",
            TABLE,
        ]);
        assert!(
            ProcessTable::snapshot_with_budget(
                &mut command,
                Duration::from_millis(20),
                TABLE.len(),
            )
            .is_none()
        );
        let owner = tempfile::tempdir().unwrap();
        assert!(
            ProcessTable::snapshot_with_budget(
                &mut Command::new(owner.path().join("missing-command")),
                Duration::from_secs(1),
                TABLE.len(),
            )
            .is_none()
        );
    }

    #[test]
    fn operation_provenance_never_keeps_a_token_shaped_program_name() {
        for command in [
            "token=ghp_secretvalue --flag",
            "/tmp/a$(id) arg",
            "/usr/bin/name-with-a-very-long-suffix-that-goes-on-and-on-past-sixty-four-chars",
        ] {
            let identity = operation_agent_identity(&AgentProcess {
                pid: 7,
                started: "Mon Oct 5 12:34:56 2026".into(),
                command: command.into(),
            });
            assert_eq!(identity["program"], "unknown", "{command}");
        }
    }

    #[test]
    fn operation_provenance_keeps_only_the_agent_program_name() {
        let identity = operation_agent_identity(&AgentProcess {
            pid: 42,
            started: "Mon Oct 5 12:34:56 2026".into(),
            command: "/usr/local/bin/codex --token secret-value".into(),
        });
        assert_eq!(identity["pid"], 42);
        assert_eq!(identity["program"], "codex");
        let json = identity.to_string();
        assert!(!json.contains("secret-value"), "{json}");
        assert!(!json.contains("--token"), "{json}");
    }

    #[test]
    fn operation_provenance_lineage_stops_at_agent_root_and_redacts_arguments() {
        let table = ProcessTable::parse(
            "1 0 Mon Oct 5 12:00:00 2026 launchd\n300 1 Mon Oct 5 12:01:00 2026 node /opt/codex --api-key hidden\n400 300 Mon Oct 5 12:02:00 2026 /bin/zsh -l\n500 400 Mon Oct 5 12:03:00 2026 aethyme broker submit\n",
        );
        let lineage = table.lineage_to_agent_root(500).expect("agent ancestry");
        assert_eq!(
            lineage
                .iter()
                .map(|process| process.pid)
                .collect::<Vec<_>>(),
            [500, 400, 300]
        );
        let persisted = lineage
            .iter()
            .map(operation_agent_identity)
            .collect::<Vec<_>>();
        let json = serde_json::Value::Array(persisted).to_string();
        assert!(!json.contains("--api-key"), "{json}");
        assert!(!json.contains("hidden"), "{json}");
    }

    #[test]
    fn the_caller_is_the_nearest_agent_ancestor() {
        let table = ProcessTable::parse(TABLE);
        let root = table.agent_root(88900).unwrap();
        assert_eq!(root.pid, 1977);
        assert_eq!(root.started, "Fri Oct 2 15:22:59 2026");
        assert_eq!(
            table.agent_root(2100).unwrap().pid,
            2000,
            "Codex's native child belongs to its node wrapper"
        );
    }

    #[test]
    fn an_agent_started_from_another_agents_shell_is_its_own_agent() {
        let table = ProcessTable::parse(&format!(
            "{TABLE} 4000 88836 Mon Oct  5 22:00:00 2026     /usr/local/bin/codex exec review\n"
        ));
        assert_eq!(table.agent_root(4000).unwrap().pid, 4000);
    }

    #[test]
    fn a_script_reparented_to_launchd_is_unidentified() {
        let table = ProcessTable::parse(TABLE);
        assert_eq!(table.agent_root(3000), None);
    }

    #[test]
    fn the_override_names_or_clears_the_agent() {
        let table = ProcessTable::parse(TABLE);
        assert_eq!(caller_in(&table, Some("0")), Caller::Unidentified);
        assert_eq!(caller_in(&table, Some("none")), Caller::Unidentified);
        let Caller::Agent(agent) = caller_in(&table, Some("2000")) else {
            panic!("override names pid 2000");
        };
        assert_eq!(agent.pid, 2000);
        assert_eq!(caller_in(&table, Some("424242")), Caller::Unidentified);
    }

    #[test]
    fn a_recycled_pid_is_not_alive() {
        let table = ProcessTable::parse(TABLE);
        let mut holder = table.process(1977).unwrap();
        assert!(table.is_alive(&holder));
        holder.started = "Thu Oct  1 09:00:00 2026".into();
        assert!(!table.is_alive(&holder));
    }

    #[test]
    fn shared_app_server_is_not_a_task_holder_or_agent_root() {
        let text = "3731 1 Fri Oct 23 08:42:41 2026 /opt/codex app-server --listen local --managed-daemon\n4000 3731 Fri Oct 23 09:00:00 2026 /bin/zsh\n5000 3731 Fri Oct 23 09:01:00 2026 /opt/codex exec task\n6000 1 Fri Oct 23 09:02:00 2026 node /opt/codex app-server\n";
        let table = ProcessTable::parse(text);
        assert!(!table.agent_pids().contains(&3731));
        assert!(!table.agent_pids().contains(&6000));
        assert_eq!(table.agent_root(4000), None);
        assert_eq!(table.agent_root(5000).unwrap().pid, 5000);
        assert_eq!(caller_in(&table, Some("3731")), Caller::Unidentified);
        assert!(matches!(caller_in(&table, Some("5000")), Caller::Agent(_)));
        assert!(is_agent_runtime("codex exec app-server"));
        assert!(is_agent_runtime("claude app-server"));
    }

    fn register_holder_test_session(store: &mut crate::BrokerStore) -> i64 {
        store
            .register_session(&crate::NewSession {
                worktree_path: "/tmp/holder-admission-fixture".into(),
                branch: "agent/holder-admission-fixture".into(),
                origin: crate::SessionOrigin::Adopted,
                task: Some("holder admission fixture".into()),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap()
            .id
    }

    fn bind_test_holder(store: &mut crate::BrokerStore, session_id: i64, holder: &AgentProcess) {
        store
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session_id),
                Some(&crate::events::session_holder_bound_payload(
                    holder,
                    reason::REGISTERED,
                    None,
                )),
            )
            .unwrap();
    }

    #[test]
    fn abandonment_refresh_preserves_other_primed_and_observed_bindings() {
        let mut table = RecordedHolderProcessTable::default();
        table.prefetched_event_ids.insert(8, 12);
        table.observed_event_ids.insert(9, 13);
        assert!(
            table
                .install_refreshed_snapshot(7, 11, Some(ProcessTable::default()))
                .is_some()
        );
        for (id, binding) in [(7, 11), (8, 12), (9, 13)] {
            assert!(
                table.get_or_snapshot(id, binding, false).is_some(),
                "a fresh global snapshot covers each unchanged binding without another ps"
            );
        }
        assert!(
            table.get_or_snapshot(8, 99, false).is_none(),
            "a rebound session cannot borrow an older binding's observation"
        );
        assert!(table.install_refreshed_snapshot(7, 11, None).is_none());
        assert!(
            table.get_or_snapshot(8, 12, false).is_none(),
            "a failed fresh snapshot cannot reuse old process rows"
        );
    }

    #[cfg(unix)]
    #[test]
    fn first_process_snapshot_is_not_repeated_for_a_rebound_candidate() {
        let mut table = RecordedHolderProcessTable::default();
        table.prefetched_event_ids.insert(7, 11);

        let _ = table.get_or_snapshot(7, 12, true);

        assert_eq!(table.snapshots_taken, 1);
        assert_eq!(table.observed_event_ids.get(&7), Some(&12));
    }

    #[test]
    fn abandonment_refresh_declined_does_not_reuse_cached_process_evidence() {
        let mut table = RecordedHolderProcessTable {
            snapshot: Some(Some(ProcessTable::default())),
            ..Default::default()
        };
        table.observed_event_ids.insert(7, 11);
        assert!(table.table_for(7, 11).is_some());
        assert!(table.refresh_for_binding(7, 11, false).is_none());
    }

    #[test]
    fn dead_shared_app_server_holder_is_rebound_without_takeover() {
        let temporary = tempfile::tempdir().unwrap();
        let mut store = crate::BrokerStore::open(&temporary.path().join("broker.db")).unwrap();
        let session_id = register_holder_test_session(&mut store);
        let table = ProcessTable::parse("5000 1 Fri Oct 23 09:01:00 2026 /opt/codex exec task\n");
        let holder = AgentProcess {
            pid: 3731,
            started: "Fri Oct 23 08:42:41 2026".into(),
            command: "/opt/codex app-server --listen local --managed-daemon".into(),
        };
        let caller_process = AgentProcess {
            pid: 5000,
            started: "Fri Oct 23 09:01:00 2026".into(),
            command: "/opt/codex exec task".into(),
        };
        let caller = Caller::Agent(caller_process.clone());
        bind_test_holder(&mut store, session_id, &holder);

        assert_eq!(
            admit(&mut store, session_id, &caller, &table, false).unwrap(),
            HolderCheck::Bound {
                reason: reason::HOLDER_GONE,
            },
            "a dead shared service is no longer a live holder"
        );
        assert_eq!(
            recorded_holder(&store, session_id).unwrap(),
            Some(caller_process)
        );
    }

    #[test]
    fn live_shared_app_server_holder_still_requires_explicit_takeover() {
        let temporary = tempfile::tempdir().unwrap();
        let mut store = crate::BrokerStore::open(&temporary.path().join("broker.db")).unwrap();
        let session_id = register_holder_test_session(&mut store);
        let table = ProcessTable::parse(
            "3731 1 Fri Oct 23 08:42:41 2026 /opt/codex app-server --listen local --managed-daemon\n\
             5000 1 Fri Oct 23 09:01:00 2026 /opt/codex exec task\n",
        );
        let holder = table.process(3731).unwrap();
        let caller = Caller::Agent(table.process(5000).unwrap());
        bind_test_holder(&mut store, session_id, &holder);

        assert!(matches!(
            admit(&mut store, session_id, &caller, &table, false),
            Err(crate::BrokerOpError::SessionHeldByAnotherAgent { .. })
        ));
        assert_eq!(recorded_holder(&store, session_id).unwrap(), Some(holder));
        assert_eq!(
            admit(&mut store, session_id, &caller, &table, true).unwrap(),
            HolderCheck::Bound {
                reason: reason::TAKE_OVER,
            }
        );
    }

    #[test]
    fn recycled_shared_app_server_pid_is_gone_when_start_time_differs() {
        let temporary = tempfile::tempdir().unwrap();
        let mut store = crate::BrokerStore::open(&temporary.path().join("broker.db")).unwrap();
        let session_id = register_holder_test_session(&mut store);
        let table = ProcessTable::parse(
            "3731 1 Sat Oct 24 08:42:41 2026 /opt/codex app-server --listen local --managed-daemon\n\
             5000 1 Fri Oct 23 09:01:00 2026 /opt/codex exec task\n",
        );
        let holder = AgentProcess {
            pid: 3731,
            started: "Fri Oct 23 08:42:41 2026".into(),
            command: "/opt/codex app-server --listen local --managed-daemon".into(),
        };
        let caller = Caller::Agent(table.process(5000).unwrap());
        bind_test_holder(&mut store, session_id, &holder);

        assert!(
            !table.is_alive(&holder),
            "the PID now names another process"
        );
        assert_eq!(
            admit(&mut store, session_id, &caller, &table, false).unwrap(),
            HolderCheck::Bound {
                reason: reason::HOLDER_GONE,
            }
        );
    }

    #[test]
    fn unidentified_caller_does_not_transfer_a_shared_holder() {
        let temporary = tempfile::tempdir().unwrap();
        let mut store = crate::BrokerStore::open(&temporary.path().join("broker.db")).unwrap();
        let session_id = register_holder_test_session(&mut store);
        let table = ProcessTable::parse(
            "3731 1 Fri Oct 23 08:42:41 2026 /opt/codex app-server --listen local --managed-daemon\n",
        );
        let holder = table.process(3731).unwrap();
        bind_test_holder(&mut store, session_id, &holder);

        assert_eq!(
            admit(&mut store, session_id, &Caller::Unidentified, &table, true).unwrap(),
            HolderCheck::Unidentified
        );
        assert_eq!(recorded_holder(&store, session_id).unwrap(), Some(holder));
    }

    #[test]
    fn only_agents_other_than_the_holder_are_foreign() {
        let table = ProcessTable::parse(TABLE);
        let holder = table.process(1977).unwrap();
        let cwds = vec![
            (88900, "/wt/a/src".to_string()),
            (2100, "/wt/a".to_string()),
            (2023, "/wt/a".to_string()),
            (2000, "/wt/a".to_string()),
            (1297, "/wt/a".to_string()),
            (2100, "/elsewhere".to_string()),
        ];
        let sessions = vec![(7, "/wt/a".to_string(), Some(holder.clone()))];
        let found = find_foreign(&table, &cwds, &sessions);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].session_id, 7);
        let pids: Vec<i64> = found[0].foreign.iter().map(|agent| agent.pid).collect();
        assert_eq!(
            pids,
            vec![2000],
            "the holder's shell and a plain shell are not foreign"
        );

        let unheld = vec![(7, "/wt/a".to_string(), None)];
        assert_eq!(find_foreign(&table, &cwds, &unheld)[0].foreign.len(), 2);
        let alone = vec![(7, "/wt/a".to_string(), None)];
        assert!(find_foreign(&table, &cwds[..1], &alone).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn recorded_holder_requires_complete_exact_identity_evidence() {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.name", "Holder test"],
            vec!["config", "user.email", "holder@example.invalid"],
            vec!["commit", "--allow-empty", "-qm", "fixture"],
        ] {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&root)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let session = broker
            .start_worktree("recorded holder fixture", None)
            .unwrap();

        let mut no_holder = RecordedHolderProcessTable::default();
        let unbound = recorded_holder_liveness(broker.store(), session.id, &mut no_holder, false);
        assert_eq!(
            unbound.liveness,
            RecordedHolderLiveness::Unbound,
            "sessions without a task-specific holder retain the existing age policy"
        );
        assert_eq!(unbound.binding_event_id, None);

        let table = ProcessTable::parse(TABLE);
        let holder = table.process(1977).unwrap();
        let holder_json = serde_json::to_string(&holder).unwrap();
        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&holder_json),
            )
            .unwrap();
        let holder_event_id = broker
            .store()
            .latest_session_holder_event(session.id)
            .unwrap()
            .unwrap()
            .id;

        let mut unavailable = RecordedHolderProcessTable::default();
        assert_eq!(
            recorded_holder_liveness(broker.store(), session.id, &mut unavailable, false).liveness,
            RecordedHolderLiveness::Unknown,
            "a deadline that cannot afford a complete process snapshot protects the row"
        );
        let mut matching = RecordedHolderProcessTable {
            prefetched_event_ids: HashMap::from([(session.id, holder_event_id)]),
            observed_event_ids: HashMap::from([(session.id, holder_event_id)]),
            snapshot: Some(Some(table)),
            ..RecordedHolderProcessTable::default()
        };
        assert_eq!(
            recorded_holder_liveness(broker.store(), session.id, &mut matching, true).liveness,
            RecordedHolderLiveness::Alive
        );
        let mut missing = RecordedHolderProcessTable {
            prefetched_event_ids: HashMap::from([(session.id, holder_event_id)]),
            observed_event_ids: HashMap::from([(session.id, holder_event_id)]),
            snapshot: Some(Some(ProcessTable::parse(""))),
            ..RecordedHolderProcessTable::default()
        };
        assert_eq!(
            recorded_holder_liveness(broker.store(), session.id, &mut missing, true).liveness,
            RecordedHolderLiveness::Gone,
            "a complete snapshot missing the exact pid/start identity proves it gone"
        );

        let reassigned = AgentProcess {
            pid: holder.pid + 1,
            started: holder.started.clone(),
            command: holder.command.clone(),
        };
        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&serde_json::to_string(&reassigned).unwrap()),
            )
            .unwrap();
        assert_eq!(
            recorded_holder_liveness(broker.store(), session.id, &mut matching, false).liveness,
            RecordedHolderLiveness::Unknown,
            "a process snapshot for a previous holder binding cannot prove a rebound owner gone"
        );

        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some("not-json"),
            )
            .unwrap();
        let mut no_snapshot = RecordedHolderProcessTable::default();
        assert_eq!(
            recorded_holder_liveness(broker.store(), session.id, &mut no_snapshot, false).liveness,
            RecordedHolderLiveness::Unknown,
            "malformed holder records do not become age-only cleanup authority"
        );
    }

    /// `/proc/self/stat` is read after the command name's last `)`, so a
    /// name holding spaces and parentheses cannot shift field 22; the start
    /// is the boot time plus whole seconds of ticks, as procps computes it.
    #[test]
    fn a_linux_start_is_read_after_the_command_name() {
        let tail = (4..=21).map(|field| field.to_string()).collect::<Vec<_>>();
        let stat = format!("4242 (a (weird) name) S {} 250 23 24\n", tail.join(" "));
        // Fields 3..=21 are `S 4 5 ... 21`, field 22 is `250`.
        assert_eq!(
            stat.rsplit_once(')').unwrap().1.split_whitespace().nth(19),
            Some("250")
        );
        let boot = "cpu  1 2 3\nbtime 1700000000\nprocesses 9\n";
        assert_eq!(linux_start_seconds(&stat, boot, 100), Some(1_700_000_002));
        assert_eq!(linux_start_seconds(&stat, boot, 0), None);
        assert_eq!(linux_start_seconds(&stat, "cpu 1\n", 100), None);
        assert_eq!(linux_start_seconds("4242 (truncated", boot, 100), None);
    }

    /// This process's start, read for itself alone, is the start a process
    /// table reads for it (where one can be taken).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_own_start_matches_the_process_table() {
        let own = own_start_epoch_ms().expect("this process's start is readable");
        assert!(own > 0 && own % 1_000 == 0, "{own}");
        if let Some(table) = ProcessTable::snapshot() {
            let pid = i64::from(std::process::id());
            let listed = table.start_epoch_ms(pid).expect("the table reads it");
            assert!(
                (listed - own).abs() <= START_MATCH_TOLERANCE_MS,
                "{listed} vs {own}"
            );
            assert!(!table.proves_gone(pid, own));
        }
    }

    /// Readings of one start a second apart, or exactly a daylight-saving
    /// hour apart, are the same process; more than two seconds (other than
    /// that hour) is another one.
    #[test]
    fn near_equal_or_dst_shifted_starts_name_the_same_process() {
        let start = 1_700_000_000_000;
        assert!(!starts_differ(start, start));
        assert!(!starts_differ(start + 1_000, start));
        assert!(!starts_differ(start - 2_000, start));
        assert!(starts_differ(start + 3_000, start));
        assert!(!starts_differ(start + 3_600_000, start));
        assert!(!starts_differ(start - 3_600_000, start));
        assert!(starts_differ(start + 3_601_000, start));
        assert!(starts_differ(start + 7_200_000, start));
        let table = ProcessTable::parse("    7     1 Mon Jan 1 00:00:00 2024 creator\n");
        let listed = table.start_epoch_ms(7).unwrap();
        assert!(!table.proves_gone(7, listed - 1_000), "a second apart");
        assert!(
            !table.proves_gone(7, listed - 3_600_000),
            "the repeated hour"
        );
        assert!(table.proves_gone(7, listed - 5_000), "another process");
        assert!(table.proves_gone(8, listed), "no process has the pid");
    }

    /// Only an exact C-locale `lstart` text is read as a clock time.
    #[cfg(unix)]
    #[test]
    fn lstart_reads_only_an_exact_c_locale_start() {
        let monday = lstart_epoch_ms("Mon Jan 1 00:00:00 2024").expect("a real local time");
        assert_eq!(
            lstart_epoch_ms("Mon Jan  1 00:00:01 2024"),
            Some(monday + 1_000)
        );
        assert_eq!(lstart_epoch_ms("Tue Jan 1 00:00:00 2024"), None);
        assert_eq!(lstart_epoch_ms("Thu Feb 30 00:00:00 2024"), None);
        assert_eq!(lstart_epoch_ms("lun. 16 nov. 14:09:50 2026"), None);
        assert_eq!(lstart_epoch_ms("Mon Jan 1 00:00 2024"), None);
    }

    /// A refused listing is remembered for the pass: no retry follows it.
    #[test]
    fn a_refused_process_listing_is_not_retried_in_the_same_pass() {
        let mut table = RecordedHolderProcessTable::default();
        table.queue_denied_process_table_for_test();
        assert!(table.get_or_snapshot(1, 1, true).is_none());
        assert!(table.process_listing_denied());
        assert!(table.get_or_snapshot(1, 1, true).is_none());
        assert!(table.refresh_for_binding(1, 1, true).is_none());
        assert_eq!(table.snapshots_taken_for_test(), 1);
    }

    /// Both listings agree on identity and parent for this process and pid 1.
    /// Protected processes may deny native arguments even when `ps` shows a path;
    /// the fallback must stay explicit and must not alter liveness identity.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_native_process_table_agrees_with_ps_for_this_process() {
        let mut command = Command::new(crate::system_programs::ps());
        command.args(["-A", "-o", "pid=,ppid=,lstart=,args="]);
        let ps = ProcessTable::snapshot_with_budget(
            &mut command,
            PROCESS_TABLE_TIMEOUT,
            PROCESS_TABLE_STREAM_LIMIT,
        )
        .expect("ps lists processes");
        let Ok(native) = native_process_table::snapshot() else {
            panic!("the native listing is available to an ordinary user");
        };
        for pid in [i64::from(std::process::id()), 1] {
            let from_ps = ps.process(pid).expect("ps lists the process");
            let from_native = native.process(pid).expect("sysctl lists the process");
            assert_eq!(from_native.pid, from_ps.pid, "pid {pid}");
            assert_eq!(from_native.started, from_ps.started, "pid {pid}");
            if pid == i64::from(std::process::id()) || native_process_table::args(pid).is_some() {
                assert_eq!(from_native.command, from_ps.command, "pid {pid}");
            } else {
                assert_eq!(
                    from_native.command,
                    format!("({})", native.rows[&pid].comm),
                    "pid {pid}"
                );
            }
            assert_eq!(native.rows[&pid].ppid, ps.rows[&pid].ppid, "pid {pid}");
            assert!(native.is_alive(&from_ps), "pid {pid}");
            assert!(ps.is_alive(&from_native), "pid {pid}");
        }
    }

    /// A `KERN_PROC_ALL` read is complete only with whole entries; a refused
    /// sysctl is a denial, any other failure or a short read is not.
    #[cfg(unix)]
    #[test]
    fn a_kinfo_listing_counts_only_whole_entries() {
        assert_eq!(kinfo_listing_outcome(Ok(3 * 648), 648).ok(), Some(3));
        assert!(matches!(
            kinfo_listing_outcome(Ok(3 * 648 - 1), 648),
            Err(NativeListingFailure::Failed)
        ));
        assert!(matches!(
            kinfo_listing_outcome(Ok(0), 648),
            Err(NativeListingFailure::Failed)
        ));
        assert!(matches!(
            kinfo_listing_outcome(Err(libc::EPERM), 648),
            Err(NativeListingFailure::Denied)
        ));
        assert!(matches!(
            kinfo_listing_outcome(Err(libc::EIO), 648),
            Err(NativeListingFailure::Failed)
        ));
    }

    /// The two-call listing: a table that grew between the calls is fetched
    /// again larger; a fetch refused after the size query answered is
    /// fetched once more before it is a denial; a refused size query is a
    /// denial at once.
    #[cfg(unix)]
    #[test]
    fn a_kinfo_listing_retries_growth_and_one_refused_fetch() {
        const ELEMENT: usize = 8;
        // Answers each fetch from `script` in order, recording the capacity
        // asked for; an `Ok(n)` lists `n` whole entries.
        let run = |size: Result<usize, i32>, script: Vec<Result<usize, i32>>| {
            let mut script = script.into_iter();
            let mut capacities = Vec::new();
            let recorder = crate::phase_telemetry::Recorder::default();
            let outcome = {
                let _installed = crate::phase_telemetry::install(recorder.clone());
                list_kinfo_with_retries(
                    ELEMENT,
                    || size,
                    |capacity| {
                        capacities.push(capacity);
                        match script.next().expect("no fetch past the script") {
                            Ok(entries) => Ok((vec![0u8; capacity], entries * ELEMENT)),
                            Err(errno) => Err(errno),
                        }
                    },
                )
                .map(|buffer| buffer.len())
            };
            let retried = recorder
                .totals()
                .1
                .get("holder_process_table_native_denied_retried")
                .copied()
                .unwrap_or(0);
            (outcome, capacities, retried)
        };

        let (outcome, capacities, retried) = run(Ok(10 * ELEMENT), vec![Ok(7)]);
        assert_eq!(outcome.ok(), Some(7));
        assert_eq!(capacities, vec![74]);
        assert_eq!(retried, 0);

        let (outcome, capacities, _) = run(Ok(10 * ELEMENT), vec![Err(libc::ENOMEM), Ok(80)]);
        assert_eq!(outcome.ok(), Some(80), "a grown table is listed again");
        assert_eq!(capacities, vec![74, 148]);

        let (outcome, capacities, retried) = run(Ok(10 * ELEMENT), vec![Err(libc::EPERM), Ok(9)]);
        assert_eq!(outcome.ok(), Some(9), "one refused fetch is retried");
        assert_eq!(capacities, vec![74, 148]);
        assert_eq!(retried, 1);

        let (outcome, capacities, retried) =
            run(Ok(10 * ELEMENT), vec![Err(libc::EPERM), Err(libc::EACCES)]);
        assert!(matches!(outcome, Err(NativeListingFailure::Denied)));
        assert_eq!(capacities.len(), 2, "a second refusal is final");
        assert_eq!(retried, 1);

        let (outcome, capacities, _) = run(Err(libc::EPERM), Vec::new());
        assert!(matches!(outcome, Err(NativeListingFailure::Denied)));
        assert!(capacities.is_empty(), "a refused size query lists nothing");

        let (outcome, _, _) = run(Ok(10 * ELEMENT), vec![Err(libc::EIO)]);
        assert!(matches!(outcome, Err(NativeListingFailure::Failed)));

        let (outcome, capacities, _) = run(
            Ok(10 * ELEMENT),
            vec![Err(libc::ENOMEM); KINFO_FETCH_ATTEMPTS],
        );
        assert!(matches!(outcome, Err(NativeListingFailure::Failed)));
        assert_eq!(capacities.len(), KINFO_FETCH_ATTEMPTS);
    }

    /// Every way a listing can be refused has its own counter, so a denied
    /// pass says which step was refused.
    #[cfg(unix)]
    #[test]
    fn each_kind_of_refused_listing_has_its_own_counter() {
        const ELEMENT: usize = 8;
        let counted = |name: &str, body: &dyn Fn()| {
            let recorder = crate::phase_telemetry::Recorder::default();
            {
                let _installed = crate::phase_telemetry::install(recorder.clone());
                body();
            }
            recorder.totals().1.get(name).copied().unwrap_or(0)
        };
        assert_eq!(
            counted("holder_process_table_native_denied_size_query", &|| {
                let _ = list_kinfo_with_retries::<u8>(
                    ELEMENT,
                    || Err(libc::EPERM),
                    |_| unreachable!("a refused size query lists nothing"),
                );
            }),
            1
        );
        assert_eq!(
            counted("holder_process_table_native_denied_fetch", &|| {
                let _ = list_kinfo_with_retries::<u8>(
                    ELEMENT,
                    || Ok(10 * ELEMENT),
                    |_| Err(libc::EPERM),
                );
            }),
            1,
            "only the final refusal is counted, not the retried one"
        );
        assert_eq!(
            counted("holder_process_table_native_denied_fetch", &|| {
                let _ =
                    list_kinfo_with_retries::<u8>(ELEMENT, || Ok(10 * ELEMENT), |_| Err(libc::EIO));
            }),
            0,
            "a failure that is not a refusal is not counted as one"
        );
        assert_eq!(
            counted("holder_process_table_native_denied_process_read", &|| {
                let _ = assemble_native_table(&[1, 5], 5, 1, |pid| {
                    if pid == 5 {
                        Err(libc::EPERM)
                    } else {
                        Err(libc::ESRCH)
                    }
                });
            }),
            1
        );
        assert_eq!(
            counted("holder_process_table_ps_denied_spawn", &|| {
                let mut command = Command::new("/nonexistent/ps-denied");
                let _ =
                    ProcessTable::observe_with_budget(&mut command, Duration::from_secs(5), 1024);
            }),
            0,
            "a missing program is a failure, not a refusal"
        );
        assert_eq!(
            counted("holder_process_table_ps_denied_stderr", &|| {
                let mut command = Command::new("/bin/sh");
                command.args(["-c", "echo 'ps: Operation not permitted' >&2; exit 1"]);
                let observation =
                    ProcessTable::observe_with_budget(&mut command, Duration::from_secs(5), 1024);
                assert!(matches!(observation, ProcessTableObservation::Denied));
            }),
            1
        );
    }

    /// A native listing is complete only when every read succeeded or found
    /// the process gone, and the caller, its parent and pid 1 are present.
    #[cfg(unix)]
    #[test]
    fn a_native_listing_with_refused_or_failed_reads_is_never_complete() {
        let row = |ppid: i64| NativeProcess {
            ppid,
            started: "Mon Jan 1 00:00:00 2024".into(),
            comm: "fixture".into(),
            started_epoch_s: None,
        };
        let read_with = |errors: Vec<(i64, i32)>| {
            move |pid: i64| match errors.iter().find(|(failing, _)| *failing == pid) {
                Some((_, errno)) => Err(*errno),
                None => Ok(row(1)),
            }
        };
        let pids = [1, 50, 70, 90];

        let table = assemble_native_table(&pids, 90, 50, read_with(vec![(70, libc::ESRCH)]))
            .ok()
            .expect("a process that exited is only absent");
        assert!(table.process(70).is_none());
        assert!(table.process(90).is_some());
        assert!(matches!(
            assemble_native_table(&pids, 90, 50, read_with(vec![(70, libc::EPERM)])),
            Err(NativeListingFailure::Denied)
        ));
        assert!(matches!(
            assemble_native_table(&pids, 90, 50, read_with(vec![(70, libc::EACCES)])),
            Err(NativeListingFailure::Denied)
        ));
        assert!(matches!(
            assemble_native_table(&pids, 90, 50, read_with(vec![(70, libc::EINVAL)])),
            Err(NativeListingFailure::Failed)
        ));
        assert!(matches!(
            assemble_native_table(&[50, 70, 90], 90, 50, read_with(Vec::new())),
            Err(NativeListingFailure::Failed)
        ));
        assert!(matches!(
            assemble_native_table(&pids, 90, 50, read_with(vec![(50, libc::ESRCH)])),
            Err(NativeListingFailure::Failed)
        ));
    }
}
