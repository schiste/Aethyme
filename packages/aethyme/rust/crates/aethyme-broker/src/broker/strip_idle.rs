//! Strip catalogued regenerable directories out of idle open sessions.
//!
//! A session left open with nobody working in it keeps its dependency
//! trees (often most of the checkout's size) until it is closed, which for
//! work that was never pushed takes days. Those directories are
//! regenerable by definition, so they need not wait: after
//! `[cleanup] idle_strip_after_hours` (default 4, `0` off) without session
//! activity, the same catalogue, proofs, witnesses and trash path as the
//! closed-checkout strip ([`super::strip`]) apply to the open session's
//! checkout.
//!
//! Idle means all of:
//!
//! - no session activity for that long;
//! - no process with its working directory or an open file inside the
//!   checkout, by a complete open-file observation (an incomplete one stops
//!   the pass);
//! - no unresolved coordinated operation and no running gate;
//! - no start holding the folder's reservation;
//! - no recent file-system activity: the modification times of the
//!   checkout's Git index and `HEAD`, of the checkout's top-level directory
//!   and of its tracked top-level directories (a handful of `stat` calls, no
//!   walk) are all older than the threshold. An agent working by absolute
//!   paths from elsewhere leaves no session activity but does leave these.
//!
//! A live holder alone does not block: the directories are regenerable and
//! the open-file check sees whatever still uses them. Under the lifecycle
//! claim, right before anything moves, the session must still be open at the
//! same path with the same last activity, the reservation is asked again,
//! the checkout's artifact-use lock (the one `submit prepare` holds shared)
//! is taken exclusively, and the open-file observation is taken again when
//! the run's is older than [`PROCESS_USE_FRESH_FOR`].
//!
//! Only what the session's own preparation recreates is stripped from an
//! open session, in three cases (see [`idle_coverage`]): a directory a step
//! declares as an output exactly; a Python environment root (the
//! closed-checkout strip's `.venv` witness: `pyvenv.cfg` and nothing outside
//! the environment layout) whose interpreter a step declares as an output
//! (`<root>/pyvenv.cfg`, or `<root>/bin/python*`, `<root>/Scripts/python*`),
//! which proves that step creates it (a root holding other declared files
//! but no declared interpreter is kept as
//! `environment_root_creation_unproven`: its step may only install into an
//! environment made elsewhere); and a workspace member's
//! `node_modules` the closed-checkout strip proves is a pnpm member (its
//! links into the top-level store), when the top-level `node_modules` is a
//! declared output and actually moved in the same pass or is already absent, so
//! the declared install recreates root and members together. Every candidate
//! still goes through the closed-checkout strip's proofs; what they refuse
//! (`witness_missing`, `unexpected_content`, ...) is kept with the same
//! reason. Members whose top-level `node_modules` stays are kept as
//! `member_root_kept`. `submit prepare` recreates all of those, so the
//! one-command promise holds. Every other catalogued directory is kept and
//! counted as `not_declared_output`. (The closed-checkout strip is
//! unchanged.)
//!
//! After a strip the session's preparation reads stale (see
//! `preparation::mark_stripped`) with its usual `next_action`, and the
//! session gets one note naming what was removed and how to prepare again.
//! A session is stripped once per stretch of inactivity: it is armed again
//! only by new activity (its `last_activity_at` changes).
//!
//! Once the session has had no activity for the host's artifact max age
//! (`[budget] artifact_max_age_hours` in the host's `storage.toml`, default
//! 24, `0` off), its Cargo `target` directories go too, declared or not
//! ([`rebuilt_on_demand`]): Cargo rebuilds a target on the next build, so no
//! preparation step is needed. Every proof above still applies. A session
//! idle-stripped earlier is examined once more when it reaches the max age
//! ([`IDLE_STRIP_MAX_AGE_DONE_KEY`]). When only such targets were removed,
//! preparation is not marked stale and no notice is left.

use super::strip::{CheckoutStripReport, StripTarget};
use super::*;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

mod activity_keeps;
mod backoff;
mod byte_estimates;
mod counters;
mod coverage_checks;
mod file_activity_checks;
mod git_dir_checks;
mod idle_checkout_removal;
mod idle_pass_removal;
mod notices;
mod outcome_notes;
mod reflog_checks;

use activity_keeps::tally_kinds;
pub(super) use backoff::artifact_max_age_ms;
#[cfg(test)]
use backoff::refusal_backoff_ms;
use backoff::stored_refusal_time;
pub(crate) use byte_estimates::environment_created_in;
#[cfg(test)]
pub(crate) use byte_estimates::estimate_open_checkout_bytes;
use counters::idle_refused_counter;
use counters::kept_counter;
use counters::kind_label;
use counters::removed_counter;
#[cfg(test)]
pub(crate) use coverage_checks::declared_output_covers;
pub(crate) use coverage_checks::idle_coverage;
pub(crate) use coverage_checks::rebuilt_on_demand;
#[cfg(test)]
use file_activity_checks::changed_file_activity;
#[cfg(test)]
use file_activity_checks::git_ignored_directories;
pub(crate) use file_activity_checks::recent_file_activity;
use git_dir_checks::git_admin_dir;
use git_dir_checks::git_succeeds;
use git_dir_checks::recent_regenerable_root;
pub(crate) use notices::write_idle_strip_notice;
pub(crate) use notices::write_restore_notice;
pub(crate) use outcome_notes::idle_strip_note;
use outcome_notes::note_idle_refusal;
use reflog_checks::newest_reflog_entry_is_activity;
#[cfg(test)]
use reflog_checks::parse_reflog_tail;

/// Meta key: open sessions the idle strip handled, with the
/// `last_activity_at` it saw (JSON: session id to that time); a session is
/// looked at again only once its activity moved.
pub(crate) const IDLE_STRIP_DONE_KEY: &str = "checkout_strip.idle_done";

/// Meta key: the coverage rules the memo in [`IDLE_STRIP_DONE_KEY`] was
/// written under. A memo from older rules is set aside, so every idle
/// session is examined once more under the current rules (one that a
/// narrower rule left with directories it may now remove).
pub(crate) const IDLE_STRIP_RULES_KEY: &str = "checkout_strip.idle_done_rules";

/// The current coverage rules; bump it whenever what the idle strip may
/// remove from an open session widens. 2: environment roots whose
/// interpreter a step declares, and pnpm workspace members with their root.
/// 3: environment roots a recorded preparation created, and receipts of
/// commands that never settled no longer keep a session idle for the
/// artifact max age.
/// 4: pnpm workspace members proved by their shims' signature (no root
/// `.bin` needed) and holding tool caches, so sessions that kept a member as
/// `witness_missing` are examined again.
pub(crate) const IDLE_STRIP_RULES: u32 = 4;

/// Meta key: the effective `venv_markers` (JSON: sorted names) the idle memo
/// and the refusal backoff were written under. A marker the set gained since
/// sets both aside, so a session refused or kept as `unexpected_content` is
/// judged again; a lost one (a failed tip read) does not, and the set is
/// never recorded after a failed tip read.
pub(crate) const IDLE_STRIP_MARKERS_KEY: &str = "checkout_strip.idle_done_venv_markers";

/// Meta key: open sessions the idle strip handled once idle for the artifact
/// max age (JSON: session id to the `last_activity_at` it saw).
pub(crate) const IDLE_STRIP_MAX_AGE_DONE_KEY: &str = "checkout_strip.idle_max_age_done";

/// Meta key: open sessions the idle strip refused for a reason that lasts
/// (JSON: session id to `[last_activity_at, refused_at_ms]`). Such a session
/// is not examined again for [`IDLE_STRIP_REFUSAL_BACKOFF_MS`] unless its
/// activity moves, so the oldest sessions, which sort first, cannot keep the
/// whole pass to themselves (on the busiest repository 143 passes in a day
/// re-examined the same refused sessions and stripped none).
pub(crate) const IDLE_STRIP_REFUSED_KEY: &str = "checkout_strip.idle_refused";

/// Meta key: idle open sessions still waiting after the last pass (JSON
/// integer); the retirement run reads it to give a large backlog a larger
/// share of its window.
pub(crate) const IDLE_STRIP_BACKLOG_KEY: &str = "checkout_strip.idle_backlog";

/// Meta key: bytes of regenerable directories measured in an open session's
/// checkout (JSON: session id to bytes, `0` once stripped).
pub(crate) const IDLE_STRIP_SAMPLES_KEY: &str = "checkout_strip.idle_samples";

/// Meta key: the last [`CheckoutByteEstimate`] (JSON), shown by `storage
/// status`.
pub(crate) const IDLE_STRIP_ESTIMATE_KEY: &str = "checkout_strip.byte_estimate";

/// How long a lasting refusal keeps a session from being examined again.
const IDLE_STRIP_REFUSAL_BACKOFF_MS: i64 = 2 * 3_600_000;

/// How long a `recent_file_activity` or `activity_unknown` refusal keeps a
/// session from being examined again: shorter, because the activity is real
/// and ends within hours (or the probe ran out of time on a loaded volume,
/// which passes), while the cause of the other refusals can last for days.
const IDLE_STRIP_FILE_ACTIVITY_BACKOFF_MS: i64 = 30 * 60_000;

/// Refusals that outlast a pass and cost time to reach (the session is
/// examined again once the backoff ends, or its activity moves). Every other
/// refusal (a process in the checkout, a preparation running, a transient
/// one) is judged again at the next pass.
const BACKOFF_REFUSALS: &[&str] = &[
    "operation_unresolved",
    "operations_unknown",
    "gates_unknown",
    "activity_unknown",
    "activity_unknown_status_timeout",
    "checkout_missing",
    "discovery_failed",
    "recent_file_activity",
];

/// Checkouts examined per pass while foreground work (an install, a gate)
/// writes on the checkouts' volume: the strip competes with it for the disk.
const IDLE_STRIP_FOREGROUND_CAP: usize = 3;

/// Remembered measurements at most; the lowest ids go first.
const IDLE_STRIP_SAMPLES_MAX: usize = 16_384;

/// Remembered sessions at most; the lowest ids go first.
const IDLE_STRIP_DONE_MAX: usize = 16_384;

/// Open sessions the idle strip lists per run, at most (each costs a few
/// cheap reads and O(1) renames).
pub(crate) const IDLE_STRIP_CHECKOUTS_PER_RUN: usize = 100;

/// The longest one checkout may take.
const IDLE_STRIP_CHECKOUT_BUDGET: Duration = Duration::from_secs(15);

/// The run's open-file observation is used as is while younger than this;
/// otherwise a fresh one is taken under the claim right before the moves.
pub(crate) const PROCESS_USE_FRESH_FOR: Duration = Duration::from_secs(5);

/// [`recent_file_activity`]'s answer when the changed-file probe could not
/// complete (timeout, failure, or its cap reached without evidence).
pub(crate) const ACTIVITY_UNKNOWN: &str = "activity_unknown";

/// [`ACTIVITY_UNKNOWN`] where the status call itself ran out of its (long)
/// budget and the walk could not finish either: the checkout is slow, not the
/// probe briefly unlucky, so it backs off as long as a lasting refusal.
pub(crate) const ACTIVITY_UNKNOWN_STATUS_TIMEOUT: &str = "activity_unknown_status_timeout";

/// The fingerprint of the note left after an idle strip.
pub(crate) const IDLE_STRIP_NOTE_FINGERPRINT: &str = "idle-regenerable-strip";

/// A checkout kept for recent file activity, queued for measurement.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingKeptSample {
    session_id: i64,
    worktree: PathBuf,
    declared_outputs: Vec<String>,
}

/// What the idle strip pass did, beside the directory-level counters of
/// its [`CheckoutStripReport`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IdleStripReport {
    pub strip: CheckoutStripReport,
    /// Open sessions idle past the threshold whose current stretch of
    /// inactivity has not been handled yet (the backlog).
    pub idle_backlog: usize,
    /// Of the idle sessions, skipped because this stretch was handled.
    pub skipped_handled: usize,
    /// Sessions given the note this run.
    pub noted: usize,
    /// Idle sessions not examined because a lasting refusal is still
    /// within its backoff.
    pub skipped_backoff: usize,
    /// Bytes of regenerable directories measured per examined session this
    /// pass (what stayed after the strip).
    pub samples: BTreeMap<i64, u64>,
    /// Idle sessions kept because a recent file-system modification time
    /// shows someone working in the checkout.
    pub kept_recent_files: usize,
    /// Checkouts kept for recent file activity whose bytes were measured
    /// this pass (at most [`IDLE_STRIP_KEPT_SAMPLES_PER_PASS`]).
    pub kept_sampled: usize,
    /// Kept checkouts waiting for their byte measurement at the end of the
    /// pass.
    pending_kept: Vec<PendingKeptSample>,
    /// Catalogued directories kept because no preparation step declares
    /// them as an output.
    pub kept_not_declared: usize,
    /// Milliseconds spent measuring bytes this pass (bounded by
    /// [`IDLE_STRIP_MEASURE_PASS_BUDGET`]).
    pub measure_ms: u64,
    /// Per kind (`node_modules`, `node_modules_member`, `venv`,
    /// `pnpm_store`, `cargo_target`): directories removed and kept, and
    /// their bytes as far as the bounded measurement got.
    pub by_kind: BTreeMap<&'static str, KindTally>,
}

/// Removed and kept directories of one kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct KindTally {
    pub removed: usize,
    /// Bytes of the removed directories that were measured; a removal that
    /// was not measured is counted in `removed_unmeasured`, never as 0
    /// bytes. The bytes actually reclaimed are the trash drain's
    /// (`bytes_freed_by_strip` in storage status, `bytes_freed_total` in
    /// the strip progress).
    pub removed_bytes: u64,
    /// Removed directories whose bytes were not measured.
    pub removed_unmeasured: usize,
    pub kept: usize,
    pub kept_bytes: u64,
    /// Directories whose bytes were not measured (budget spent).
    pub unmeasured: usize,
}

/// Checkouts kept for recent file activity that are measured per pass, at
/// most: they never reach the measurement on the strip path, so without
/// this a pass that refuses nearly everything measures nothing.
const IDLE_STRIP_KEPT_SAMPLES_PER_PASS: usize = 8;

/// The longest one checkout's byte measurement may take.
const IDLE_STRIP_MEASURE_BUDGET: Duration = Duration::from_secs(1);

/// The longest all byte measurements of one pass may take together (the
/// measurement is telemetry; the time belongs to the strip).
const IDLE_STRIP_MEASURE_PASS_BUDGET: Duration = Duration::from_secs(3);

/// How a catalogued directory is covered by the session's preparation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Coverage {
    /// A step output names it exactly.
    Exact,
    /// A Python environment root whose interpreter a step declares as an
    /// output (`<root>/pyvenv.cfg` or `<root>/bin/python*`, or
    /// `<root>/Scripts/python*`): that step creates the environment.
    EnvironmentRoot,
    /// A Python environment root containing a declared output path, but no
    /// step declares its interpreter: a step may only install into an
    /// environment made elsewhere, so it is kept
    /// (`environment_root_creation_unproven`).
    EnvironmentRootUnproven,
    /// A workspace member's `node_modules` while the top-level
    /// `node_modules` is a declared output.
    WorkspaceMember,
}

/// One idle checkout's outcome.
enum IdleStrip {
    /// These relative paths moved into the trash (none: nothing to strip),
    /// and of those, the ones Cargo rebuilds on demand ([`rebuilt_on_demand`]).
    Done(Vec<String>, Vec<String>),
    Refused(&'static str),
}

/// What became of the idle strip's notice in one checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoticeOutcome {
    Written,
    /// An idle strip notice was already there; it already names the command.
    AlreadyPresent,
    /// Another notice (a conflict notice) is there; it is never overwritten.
    OtherNotice,
    /// Git would see the file: it is not ignored.
    NotIgnored,
    /// The path is tracked: never written, whatever the ignore rules say.
    Tracked,
    Failed,
}

/// The most of a reflog read to find its newest entry.
const REFLOG_TAIL_BYTES: u64 = 4096;

/// What the newest line of a reflog says.
#[derive(Debug, PartialEq, Eq)]
enum ReflogTail {
    /// The committer time (Unix seconds) of the newest entry.
    Entry(u64),
    /// Empty, unreadable, oversized or malformed: nothing proves it old.
    Unproven,
}

/// What the open sessions' checkouts hold in regenerable directories, as far
/// as the idle strip's paced measurements reach (see
/// [`estimate_open_checkout_bytes`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CheckoutByteEstimate {
    /// The worktree root (the directory holding the checkouts).
    pub worktree_root: String,
    /// Open sessions of this repository.
    pub open_checkouts: usize,
    /// Of those, the ones with a measurement.
    pub sampled: usize,
    /// Bytes measured across the sampled ones.
    pub measured_bytes: u64,
    /// `measured_bytes` plus the mean of the sampled checkouts still holding
    /// directories for every checkout not sampled; `None` (unmeasured) while
    /// no checkout has been sampled, which is not the same as zero bytes.
    /// Left out of the JSON when `None`: a reader from before this field was
    /// optional (a `u64` with a default) then reads the field as absent, not
    /// a `null` it cannot parse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    pub observed_at_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A probe that ran out of time on a loaded volume is asked again within
    /// the half hour, not the two hours of a refusal whose cause lasts; the
    /// stored time makes the one expiry rule agree.
    #[test]
    fn activity_unknown_backs_off_for_half_an_hour() {
        assert_eq!(refusal_backoff_ms(ACTIVITY_UNKNOWN), 30 * 60_000);
        assert_eq!(refusal_backoff_ms("operation_unresolved"), 2 * 3_600_000);
        let now = 10_000_000_000_i64;
        let stored = stored_refusal_time(ACTIVITY_UNKNOWN, now);
        let within = |at: i64| at - stored < IDLE_STRIP_REFUSAL_BACKOFF_MS;
        assert!(within(now + 29 * 60_000));
        assert!(!within(now + 31 * 60_000));
    }

    /// A refusal because the status call itself ran out of its long budget
    /// (and the walk could not finish) backs off for the two hours of a
    /// lasting refusal, not the half hour of a briefly unlucky probe. Measured
    /// on a busy volume: 46 of 67 status looks timed out at 2 s while the same
    /// call takes 0.06 to 0.2 s unthrottled, so a look that still times out at
    /// 8 s is a slow checkout, and retrying it every half hour spends 13 s
    /// (8 s status plus the 5 s walk) on it again each time.
    #[test]
    fn a_status_timeout_backs_off_for_two_hours() {
        assert_eq!(
            refusal_backoff_ms(ACTIVITY_UNKNOWN_STATUS_TIMEOUT),
            IDLE_STRIP_REFUSAL_BACKOFF_MS
        );
        assert!(BACKOFF_REFUSALS.contains(&ACTIVITY_UNKNOWN_STATUS_TIMEOUT));
        assert!(
            refusal_backoff_ms(ACTIVITY_UNKNOWN)
                < refusal_backoff_ms(ACTIVITY_UNKNOWN_STATUS_TIMEOUT)
        );
        let now = 10_000_000_000_i64;
        let stored = stored_refusal_time(ACTIVITY_UNKNOWN_STATUS_TIMEOUT, now);
        assert!(now + 119 * 60_000 - stored < IDLE_STRIP_REFUSAL_BACKOFF_MS);
        assert!(now + 121 * 60_000 - stored >= IDLE_STRIP_REFUSAL_BACKOFF_MS);
    }

    /// The idle strip's status look gets up to 8 s, leaving the walk's 5 s of
    /// the 15 s checkout budget; the shared probe keeps its 2 s. Mutation
    /// caught: using the shared budget for the strip.
    #[test]
    fn the_idle_strip_status_look_has_its_own_budget() {
        use crate::worktree_status_activity::{STATUS_ACTIVITY_BUDGET, idle_strip_status_budget};
        let secs = Duration::from_secs;
        assert_eq!(STATUS_ACTIVITY_BUDGET, secs(2));
        assert_eq!(
            idle_strip_status_budget(IDLE_STRIP_CHECKOUT_BUDGET),
            secs(8)
        );
        assert_eq!(idle_strip_status_budget(secs(11)), secs(6));
        // Little time left: the shared budget, or what is left of the time.
        assert_eq!(idle_strip_status_budget(secs(6)), secs(2));
        assert_eq!(idle_strip_status_budget(secs(1)), secs(1));
        assert_eq!(idle_strip_status_budget(Duration::ZERO), Duration::ZERO);
    }

    /// A status call that ran out of time, followed by a walk that cannot
    /// finish, is the status-timeout refusal; a status that failed is not.
    #[test]
    fn a_timed_out_status_and_an_unfinished_walk_is_the_status_timeout_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(worktree)
                .status()
                .unwrap();
            assert!(status.success(), "{args:?}");
        };
        git(&["init", "-q"]);
        let since = std::time::SystemTime::now();
        crate::worktree_status_activity::remember_timeout(worktree);
        assert_eq!(
            changed_file_activity(worktree, since, Instant::now()),
            Some(ACTIVITY_UNKNOWN_STATUS_TIMEOUT)
        );
    }

    /// The batched ignore check answers as one `check-ignore` per directory
    /// would: a directory the rules hide is true, a same-named one they do not
    /// is false, names with spaces and non-ASCII characters are exact, and a
    /// path outside the checkout is false.
    #[test]
    fn git_ignored_directories_matches_the_per_directory_answers() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(worktree)
                .status()
                .unwrap();
            assert!(status.success(), "{args:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(
            worktree.join(".gitignore"),
            "node_modules/\n/apps/my app/target/\n/ünï/target/\n",
        )
        .unwrap();
        let paths: Vec<PathBuf> = [
            "apps/web/node_modules",
            "src/target",
            "apps/my app/target",
            "ünï/target",
            "apps/other app/target",
            "src/node_modules",
        ]
        .iter()
        .map(|relative| {
            let path = worktree.join(relative);
            std::fs::create_dir_all(&path).unwrap();
            path
        })
        .chain([worktree.parent().unwrap().join("elsewhere")])
        .collect();
        let single = |path: &Path| {
            let relative = path.strip_prefix(worktree).ok();
            relative.is_some_and(|relative| {
                std::process::Command::new("git")
                    .args(["check-ignore", "-q", "--no-index", "--"])
                    .arg(relative)
                    .current_dir(worktree)
                    .status()
                    .unwrap()
                    .success()
            })
        };
        let expected: Vec<bool> = paths.iter().map(|path| single(path)).collect();
        assert_eq!(
            expected,
            vec![true, false, true, true, false, true, false],
            "the fixture's rules"
        );
        assert_eq!(git_ignored_directories(worktree, &paths), expected);
        assert_eq!(git_ignored_directories(worktree, &[]), Vec::<bool>::new());
    }

    #[test]
    fn every_refusal_has_its_own_counter() {
        for code in [
            "not_owned",
            "preparation_not_configured",
            "checkout_missing",
            "operation_unresolved",
            "operations_unknown",
            "gate_running",
            "gates_unknown",
            "start_reserved",
            "recent_file_activity",
            "activity_unknown",
            "activity_unknown_status_timeout",
            "checkout_busy",
            "checkout_marker_live",
            "checkout_lock_unknown",
            "fresh_process_use_unknown",
            "discovery_failed",
            "process_using_checkout",
            "process_use_unknown",
            "lifecycle_busy",
            "changed",
            "deadline",
        ] {
            assert_eq!(
                idle_refused_counter(code),
                format!("checkout_idle_strip_refused_{code}")
            );
        }
        let note = idle_strip_note(7, &["node_modules".into(), "backend/.venv".into()], 4);
        assert!(note.contains("node_modules, backend/.venv"));
        assert!(note.contains("aethyme broker submit prepare --session 7"));
    }

    /// Sessions the estimate has no measurement for count as the mean of the
    /// measured ones that still hold bytes; stripped ones count as zero and
    /// do not pull that mean down.
    #[test]
    fn the_byte_estimate_extrapolates_from_sessions_still_holding_bytes() {
        let samples = BTreeMap::from([(1, 0_u64), (2, 100), (3, 300), (9, 5_000)]);
        let estimate = estimate_open_checkout_bytes(&[1, 2, 3, 4, 5], &samples);
        assert_eq!(estimate.open_checkouts, 5);
        assert_eq!(estimate.sampled, 3);
        assert_eq!(estimate.measured_bytes, 400);
        // Two unsampled sessions at the mean of 100 and 300.
        assert_eq!(estimate.estimated_bytes, Some(400 + 2 * 200));
        let nothing = estimate_open_checkout_bytes(&[4, 5], &BTreeMap::new());
        // Nothing measured is unmeasured, not zero bytes.
        assert_eq!((nothing.sampled, nothing.estimated_bytes), (0, None));
    }

    /// A removal whose size was not measured is counted apart; it never
    /// adds 0 to `removed_bytes` as if it had been measured.
    #[test]
    fn an_unmeasured_removal_is_not_summed_as_zero_bytes() {
        let candidate = |relative: &str| super::super::strip::StripCandidate {
            relative: relative.into(),
            kind: super::super::strip::StripKind::NodeModules,
        };
        let candidates = [candidate("a/node_modules"), candidate("b/node_modules")];
        let stripped = ["a/node_modules".to_string(), "b/node_modules".to_string()];
        let sizes = BTreeMap::from([("a/node_modules".to_string(), 700_u64)]);
        let mut report = IdleStripReport::default();
        tally_kinds(&mut report, &candidates, &stripped, &sizes);
        let tally = report.by_kind.values().next().unwrap();
        assert_eq!(tally.removed, 2);
        assert_eq!((tally.removed_bytes, tally.removed_unmeasured), (700, 1));
        let none = BTreeMap::new();
        let mut report = IdleStripReport::default();
        tally_kinds(&mut report, &candidates, &stripped, &none);
        let tally = report.by_kind.values().next().unwrap();
        assert_eq!((tally.removed_bytes, tally.removed_unmeasured), (0, 2));
        let json = serde_json::to_value(tally).unwrap();
        assert_eq!(json["removed_unmeasured"], 2);
    }

    /// An environment is proven created by a preparation only when its
    /// `pyvenv.cfg` is dated inside that preparation's run.
    #[test]
    fn an_environment_is_created_by_the_preparation_that_dated_its_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("backend/.venv");
        std::fs::create_dir_all(&root).unwrap();
        let config = root.join("pyvenv.cfg");
        std::fs::write(&config, "home = /usr/bin\n").unwrap();
        let at = std::time::UNIX_EPOCH + Duration::from_millis(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(&config)
            .unwrap()
            .set_modified(at)
            .unwrap();
        let inside = (990_000, 1_010_000);
        assert!(environment_created_in(dir.path(), "backend/.venv", inside));
        let before = (1_100_000, 1_200_000);
        assert!(!environment_created_in(dir.path(), "backend/.venv", before));
        let after = (100_000, 900_000);
        assert!(!environment_created_in(dir.path(), "backend/.venv", after));
        assert!(!environment_created_in(dir.path(), "other/.venv", inside));
    }

    /// Past the artifact max age, an undeclared Cargo target goes too (Cargo
    /// rebuilds it); nothing else undeclared does, and nothing before.
    #[test]
    fn past_the_max_age_only_cargo_targets_are_rebuilt_on_demand() {
        use super::super::strip::{StripCandidate, StripKind};
        let candidate = |relative: &str, kind| StripCandidate {
            relative: relative.into(),
            kind,
        };
        let target = candidate("target", StripKind::CargoTarget);
        assert!(rebuilt_on_demand(&target, true));
        assert!(!rebuilt_on_demand(&target, false));
        for kind in [
            StripKind::NodeModules,
            StripKind::Venv,
            StripKind::PnpmStore,
        ] {
            assert!(!rebuilt_on_demand(&candidate("x", kind), true), "{kind:?}");
        }
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(artifact_max_age_ms(Some(dir.path())), Some(24 * 3_600_000));
        std::fs::write(
            dir.path().join(crate::storage_ledger::BUDGET_FILE),
            "[budget]\nartifact_max_age_hours = 0\n",
        )
        .unwrap();
        assert_eq!(artifact_max_age_ms(Some(dir.path())), None);
        assert_eq!(artifact_max_age_ms(None), None);
    }

    /// Coverage for an open session: exact outputs; a Python environment
    /// root containing a declared output; workspace members while the
    /// top-level `node_modules` is declared. Nothing else.
    #[test]
    fn idle_coverage_takes_exact_outputs_environment_roots_and_members() {
        use super::super::strip::{StripCandidate, StripKind};
        let candidate = |relative: &str, kind| StripCandidate {
            relative: relative.into(),
            kind,
        };
        let outputs = vec![
            "node_modules/".to_string(),
            "tools/.venv/bin/tool".to_string(),
            "tools/.venv/bin/python3".to_string(),
            "cfg/.venv/pyvenv.cfg".to_string(),
            "pip/.venv/bin/ruff".to_string(),
        ];
        assert_eq!(
            idle_coverage(&outputs, &candidate("node_modules", StripKind::NodeModules)),
            Some(Coverage::Exact)
        );
        assert_eq!(
            idle_coverage(&outputs, &candidate("tools/.venv", StripKind::Venv)),
            Some(Coverage::EnvironmentRoot)
        );
        assert_eq!(
            idle_coverage(&outputs, &candidate("cfg/.venv", StripKind::Venv)),
            Some(Coverage::EnvironmentRoot)
        );
        // A step that only installs into an environment it did not create
        // (no interpreter declared) does not prove the environment.
        assert_eq!(
            idle_coverage(&outputs, &candidate("pip/.venv", StripKind::Venv)),
            Some(Coverage::EnvironmentRootUnproven)
        );
        assert_eq!(
            idle_coverage(&outputs, &candidate("other/.venv", StripKind::Venv)),
            None
        );
        assert_eq!(
            idle_coverage(&outputs, &candidate("tools/.venvx", StripKind::Venv)),
            None
        );
        assert_eq!(
            idle_coverage(
                &outputs,
                &candidate("apps/a/node_modules", StripKind::NodeModules)
            ),
            Some(Coverage::WorkspaceMember)
        );
        // Only a Python environment root is taken for an output inside it.
        assert_eq!(
            idle_coverage(
                &["web/node_modules/.bin/x".to_string()],
                &candidate("web/node_modules", StripKind::NodeModules)
            ),
            None
        );
        // Members need the top-level `node_modules` declared.
        assert_eq!(
            idle_coverage(
                &["tools/.venv/bin/python".to_string()],
                &candidate("apps/a/node_modules", StripKind::NodeModules)
            ),
            None
        );
        assert_eq!(
            idle_coverage(&outputs, &candidate("target", StripKind::CargoTarget)),
            None
        );
    }

    /// A declared output covers exactly the directory it names.
    #[test]
    fn a_declared_output_covers_exactly_the_directory_it_names() {
        let outputs = vec![
            "node_modules/".to_string(),
            "./web/build".to_string(),
            "web\\node_modules".to_string(),
        ];
        assert!(declared_output_covers(&outputs, "node_modules"));
        assert!(declared_output_covers(&outputs, "web/node_modules"));
        assert!(!declared_output_covers(&outputs, "web/build/node_modules"));
        assert!(!declared_output_covers(&outputs, ".venv"));
        assert!(!declared_output_covers(&outputs, "target"));
        assert!(!declared_output_covers(&outputs, "node_modules_old"));
        assert!(!declared_output_covers(&outputs, "web"));
        assert!(!declared_output_covers(&[String::new()], "node_modules"));
    }

    fn set_mtime(path: &Path, when: std::time::SystemTime) {
        std::fs::File::open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    /// A recent `HEAD` or changed file is activity; a recent index, checkout
    /// directory or tracked top-level directory alone is not (a stat refresh
    /// or a lock file); old ones are not.
    #[test]
    fn recent_modification_times_count_as_activity() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path();
        let far = || Instant::now() + Duration::from_secs(60);
        let git = |args: &[&str]| {
            assert!(
                crate::git::git_command()
                    .args(args)
                    .current_dir(worktree)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        std::fs::create_dir_all(worktree.join("src")).unwrap();
        std::fs::write(worktree.join("src/lib.rs"), "x\n").unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "init",
        ]);
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 3600);
        let since = std::time::SystemTime::now() - Duration::from_secs(4 * 3600);
        let age_all = || {
            for path in [
                worktree.join(".git/index"),
                worktree.join(".git/HEAD"),
                worktree.join(".git/logs/HEAD"),
                worktree.join("src"),
                worktree.to_path_buf(),
            ] {
                set_mtime(&path, old);
            }
        };
        age_all();
        assert_eq!(recent_file_activity(worktree, since, far()), None);
        // A checkout or switch rewrites `HEAD` itself.
        set_mtime(&worktree.join(".git/HEAD"), std::time::SystemTime::now());
        assert_eq!(
            recent_file_activity(worktree, since, far()),
            Some("git_head")
        );
        age_all();
        // A commit, reset or stash appends to the reflog instead.
        set_mtime(
            &worktree.join(".git/logs/HEAD"),
            std::time::SystemTime::now(),
        );
        assert_eq!(
            recent_file_activity(worktree, since, far()),
            Some("git_reflog")
        );
        age_all();
        // A fresh index with no changed file (a stat refresh) is not activity.
        set_mtime(&worktree.join(".git/index"), std::time::SystemTime::now());
        assert_eq!(recent_file_activity(worktree, since, far()), None);
        age_all();
        set_mtime(&worktree.join("src"), std::time::SystemTime::now());
        assert_eq!(recent_file_activity(worktree, since, far()), None);
        age_all();
        set_mtime(worktree, std::time::SystemTime::now());
        assert_eq!(recent_file_activity(worktree, since, far()), None);
        // The same fresh index with a freshly modified tracked file is.
        age_all();
        std::fs::write(worktree.join("src/lib.rs"), "w\n").unwrap();
        set_mtime(&worktree.join(".git/index"), std::time::SystemTime::now());
        assert_eq!(
            recent_file_activity(worktree, since, far()),
            Some("changed_file")
        );
        set_mtime(&worktree.join("src/lib.rs"), old);
        // A deep edit: only the file itself is new.
        std::fs::write(worktree.join("src/lib.rs"), "y\n").unwrap();
        age_all();
        assert_eq!(
            recent_file_activity(worktree, since, far()),
            Some("changed_file")
        );
        set_mtime(&worktree.join("src/lib.rs"), old);
        assert_eq!(recent_file_activity(worktree, since, far()), None);
        // `git status` does not finish: the walk decides, proving idle,
        // then seeing a fresh file; out of time it keeps the session.
        crate::worktree_status_activity::STATUS_UNAVAILABLE_FOR_TEST.with(|cell| cell.set(true));
        assert_eq!(recent_file_activity(worktree, since, far()), None);
        std::fs::write(worktree.join("src/lib.rs"), "z\n").unwrap();
        assert_eq!(
            recent_file_activity(worktree, since, far()),
            Some("changed_file_walk")
        );
        set_mtime(&worktree.join("src/lib.rs"), old);
        assert_eq!(
            recent_file_activity(worktree, since, Instant::now()),
            Some(ACTIVITY_UNKNOWN)
        );
        crate::worktree_status_activity::STATUS_UNAVAILABLE_FOR_TEST.with(|cell| cell.set(false));
    }

    /// Real Git in a linked worktree: a commit (which leaves `HEAD`'s time
    /// alone and writes the reflog and index) is activity, while a plain
    /// `git status` that only refreshes the index is not. Mutations caught:
    /// reading only `HEAD`, reading the index as activity.
    #[test]
    fn a_real_commit_is_activity_and_a_plain_status_refresh_is_not() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main");
        let linked = root.path().join("linked");
        std::fs::create_dir_all(&main).unwrap();
        let far = || Instant::now() + Duration::from_secs(60);
        let git = |dir: &Path, args: &[&str]| {
            assert!(
                crate::git::git_command()
                    .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                    .args(args)
                    .current_dir(dir)
                    .status()
                    .unwrap()
                    .success(),
                "git {args:?}"
            );
        };
        git(&main, &["init", "-q"]);
        std::fs::write(main.join("a.txt"), "x\n").unwrap();
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "init"]);
        git(&main, &["worktree", "add", "-q", linked.to_str().unwrap()]);
        let admin = git_admin_dir(&linked).expect("linked worktree admin dir");
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 3600);
        let since = std::time::SystemTime::now() - Duration::from_secs(4 * 3600);
        let age_all = || {
            for path in [
                admin.join("index"),
                admin.join("HEAD"),
                admin.join("logs/HEAD"),
                linked.join("a.txt"),
                linked.clone(),
            ] {
                set_mtime(&path, old);
            }
        };
        age_all();
        assert_eq!(recent_file_activity(&linked, since, far()), None);

        // A plain `git status` after a file's stat data changed refreshes
        // (rewrites) the index: new index time, same content, no reflog.
        set_mtime(&linked.join("a.txt"), old - Duration::from_secs(3600));
        git(&linked, &["status", "--porcelain"]);
        let index_time = std::fs::metadata(admin.join("index"))
            .unwrap()
            .modified()
            .unwrap();
        assert!(index_time >= since, "the status refreshed the index");
        assert_eq!(recent_file_activity(&linked, since, far()), None);

        // A real commit leaves `HEAD` alone but writes the reflog.
        age_all();
        git(&linked, &["commit", "-q", "--allow-empty", "-m", "work"]);
        let head_time = std::fs::metadata(admin.join("HEAD"))
            .unwrap()
            .modified()
            .unwrap();
        assert!(head_time < since, "a commit does not rewrite HEAD");
        assert_eq!(
            recent_file_activity(&linked, since, far()),
            Some("git_reflog")
        );
    }

    /// A repository whose only commit is `age_hours` old (a real entry in
    /// `.git/logs/HEAD`), everything else aged past the window.
    fn repository_with_commit_aged(
        root: &Path,
        age_hours: u64,
    ) -> (PathBuf, std::time::SystemTime) {
        let worktree = root.join("repo");
        std::fs::create_dir_all(&worktree).unwrap();
        let git = |args: &[&str], date: Option<String>| {
            let mut command = crate::git::git_command();
            command
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&worktree);
            if let Some(date) = date {
                command
                    .env("GIT_COMMITTER_DATE", &date)
                    .env("GIT_AUTHOR_DATE", date);
            }
            assert!(command.status().unwrap().success(), "git {args:?}");
        };
        git(&["init", "-q"], None);
        std::fs::write(worktree.join("a.txt"), "x\n").unwrap();
        git(&["add", "."], None);
        let entry = std::time::SystemTime::now() - Duration::from_secs(age_hours * 3600);
        let epoch = entry
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        git(&["commit", "-qm", "init"], Some(format!("{epoch} +0000")));
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 3600);
        for path in [
            worktree.join(".git/index"),
            worktree.join(".git/HEAD"),
            worktree.join("a.txt"),
            worktree.clone(),
        ] {
            set_mtime(&path, old);
        }
        let since = std::time::SystemTime::now() - Duration::from_secs(4 * 3600);
        (worktree, since)
    }

    /// A bulk reflog rewrite (`reflog expire`, `gc`) moves the file's time
    /// without adding an entry: not activity. Mutation caught: treating the
    /// file time alone as evidence.
    #[test]
    fn a_rewritten_reflog_with_an_old_newest_entry_is_not_activity() {
        let root = tempfile::tempdir().unwrap();
        let (worktree, since) = repository_with_commit_aged(root.path(), 72);
        let far = Instant::now() + Duration::from_secs(60);
        assert!(
            crate::git::git_command()
                .args(["reflog", "expire", "--expire=never", "--all"])
                .current_dir(&worktree)
                .status()
                .unwrap()
                .success()
        );
        set_mtime(
            &worktree.join(".git/logs/HEAD"),
            std::time::SystemTime::now(),
        );
        assert_eq!(recent_file_activity(&worktree, since, far), None);
    }

    /// A real commit within the window is activity. Mutation caught: a
    /// parser or comparison that calls every entry old.
    #[test]
    fn a_fresh_reflog_entry_is_activity() {
        let root = tempfile::tempdir().unwrap();
        let (worktree, since) = repository_with_commit_aged(root.path(), 0);
        let far = Instant::now() + Duration::from_secs(60);
        assert_eq!(
            recent_file_activity(&worktree, since, far),
            Some("git_reflog")
        );
    }

    /// An unparsable newest line is kept as activity (fail closed), even
    /// when the entries before it are old. Mutation caught: treating an
    /// unparsable line as old.
    #[test]
    fn a_garbage_newest_reflog_line_is_activity() {
        let root = tempfile::tempdir().unwrap();
        let (worktree, since) = repository_with_commit_aged(root.path(), 72);
        let far = Instant::now() + Duration::from_secs(60);
        let reflog = worktree.join(".git/logs/HEAD");
        let mut text = std::fs::read_to_string(&reflog).unwrap();
        text.push_str("this is not a reflog entry\n");
        std::fs::write(&reflog, text).unwrap();
        assert_eq!(
            recent_file_activity(&worktree, since, far),
            Some("git_reflog")
        );
    }

    /// An old file time is no activity whatever the content (the cheap
    /// pre-filter), and the tail parser fails closed on every malformed
    /// shape and reads a well-formed one.
    #[test]
    fn the_reflog_tail_parser_reads_entries_and_fails_closed() {
        let entry = |epoch: u64| {
            format!(
                "{0} {0} A B <a@b> {epoch} +0200\tcommit: x\n",
                "0".repeat(40)
            )
        };
        let two = format!("{}{}", entry(100), entry(200));
        assert_eq!(
            parse_reflog_tail(two.as_bytes(), true),
            ReflogTail::Entry(200)
        );
        assert_eq!(
            parse_reflog_tail(entry(7).trim_end().as_bytes(), true),
            ReflogTail::Entry(7)
        );
        assert_eq!(parse_reflog_tail(b"", true), ReflogTail::Unproven);
        assert_eq!(parse_reflog_tail(b"\n", true), ReflogTail::Unproven);
        assert_eq!(parse_reflog_tail(b"junk\n", true), ReflogTail::Unproven);
        assert_eq!(
            parse_reflog_tail(b"a b 12 +02\tm\n", true),
            ReflogTail::Unproven
        );
        assert_eq!(
            parse_reflog_tail(b"a b xx +0200\tm\n", true),
            ReflogTail::Unproven
        );
        assert_eq!(
            parse_reflog_tail(b"a b 12 +0200 no tab\n", true),
            ReflogTail::Unproven
        );
        // The newest line is longer than the bytes read: cut off in front.
        assert_eq!(
            parse_reflog_tail(b"ome 12 +0200\tmessage\n", false),
            ReflogTail::Unproven
        );
        // A future entry (clock skew) is not before the window.
        let since = std::time::SystemTime::now() - Duration::from_secs(3600);
        let root = tempfile::tempdir().unwrap();
        let reflog = root.path().join("HEAD");
        let future = std::time::SystemTime::now() + Duration::from_secs(86_400);
        let epoch = future
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        std::fs::write(&reflog, entry(epoch)).unwrap();
        assert!(newest_reflog_entry_is_activity(&reflog, since));
        // A missing reflog and a link are unproven, hence activity.
        assert!(newest_reflog_entry_is_activity(
            &root.path().join("none"),
            since
        ));
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&reflog, &link).unwrap();
        assert!(newest_reflog_entry_is_activity(&link, since));
    }

    /// A covered directory the strip would remove that was created or
    /// installed into recently is activity the changed-file probe cannot see
    /// (it ignores gitignored paths); an old one is not. Mutation caught:
    /// dropping the root check.
    #[test]
    fn a_fresh_dependency_directory_is_activity_and_an_old_one_is_not() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path();
        let candidate = |relative: &str| super::super::strip::StripCandidate {
            relative: relative.to_string(),
            kind: super::super::strip::StripKind::for_name("node_modules").unwrap(),
        };
        std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
        std::fs::write(worktree.join("node_modules/.modules.yaml"), "x\n").unwrap();
        std::fs::create_dir_all(worktree.join(".venv")).unwrap();
        std::fs::write(worktree.join(".venv/pyvenv.cfg"), "home = /usr\n").unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 3600);
        let since = std::time::SystemTime::now() - Duration::from_secs(4 * 3600);
        let covered = [candidate("node_modules"), candidate(".venv")];
        let age = || {
            for path in [
                "node_modules/.modules.yaml",
                "node_modules/dep",
                "node_modules",
                ".venv/pyvenv.cfg",
                ".venv",
            ] {
                set_mtime(&worktree.join(path), old);
            }
        };
        age();
        assert!(!recent_regenerable_root(worktree, &covered, since));
        for fresh in [
            "node_modules",
            "node_modules/.modules.yaml",
            ".venv",
            ".venv/pyvenv.cfg",
        ] {
            age();
            set_mtime(&worktree.join(fresh), std::time::SystemTime::now());
            assert!(
                recent_regenerable_root(worktree, &covered, since),
                "{fresh}"
            );
        }
    }

    /// The optional estimate fields are left out of the JSON when unmeasured,
    /// so a reader from before they were optional (a `u64` with a default)
    /// still parses the record. Mutation caught: serialising `null`.
    #[test]
    fn an_unmeasured_estimate_is_absent_from_json_for_older_readers() {
        #[derive(serde::Deserialize)]
        struct Old {
            #[serde(default)]
            estimated_bytes: u64,
            open_checkouts: usize,
        }
        let unmeasured = estimate_open_checkout_bytes(&[1, 2], &BTreeMap::new());
        let json = serde_json::to_string(&unmeasured).unwrap();
        assert!(!json.contains("estimated_bytes"), "{json}");
        let old: Old = serde_json::from_str(&json).unwrap();
        assert_eq!((old.estimated_bytes, old.open_checkouts), (0, 2));
        let measured = estimate_open_checkout_bytes(&[1], &BTreeMap::from([(1, 7_u64)]));
        let old: Old = serde_json::from_str(&serde_json::to_string(&measured).unwrap()).unwrap();
        assert_eq!(old.estimated_bytes, 7);
        let back: CheckoutByteEstimate =
            serde_json::from_str(&serde_json::to_string(&unmeasured).unwrap()).unwrap();
        assert_eq!(back.estimated_bytes, None);
    }

    /// The notice is created only when absent: a conflict notice is never
    /// overwritten, and a tracked notice path is never written.
    #[test]
    fn the_notice_never_overwrites_another_notice_or_a_tracked_path() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path();
        let git = |args: &[&str]| {
            assert!(
                crate::git::git_command()
                    .args(args)
                    .current_dir(worktree)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        std::fs::write(worktree.join(".gitignore"), ".aethyme/\n").unwrap();
        let notice = worktree.join(crate::merge::ACTION_REQUIRED_RELPATH);
        let stripped = ["node_modules".to_string()];

        assert_eq!(
            write_idle_strip_notice(worktree, 3, &stripped, 4),
            NoticeOutcome::Written
        );
        assert_eq!(
            write_idle_strip_notice(worktree, 3, &stripped, 4),
            NoticeOutcome::AlreadyPresent
        );
        std::fs::write(&notice, "conflict instructions\n").unwrap();
        assert_eq!(
            write_idle_strip_notice(worktree, 3, &stripped, 4),
            NoticeOutcome::OtherNotice
        );
        assert_eq!(
            std::fs::read_to_string(&notice).unwrap(),
            "conflict instructions\n"
        );
        // Tracked although ignored: never written.
        git(&["add", "-f", crate::merge::ACTION_REQUIRED_RELPATH]);
        std::fs::remove_file(&notice).unwrap();
        assert_eq!(
            write_idle_strip_notice(worktree, 3, &stripped, 4),
            NoticeOutcome::Tracked
        );
        assert!(!notice.exists());
        // Not ignored: not written.
        git(&[
            "rm",
            "-q",
            "--cached",
            crate::merge::ACTION_REQUIRED_RELPATH,
        ]);
        std::fs::write(worktree.join(".gitignore"), "").unwrap();
        assert_eq!(
            write_idle_strip_notice(worktree, 3, &stripped, 4),
            NoticeOutcome::NotIgnored
        );
    }
}
