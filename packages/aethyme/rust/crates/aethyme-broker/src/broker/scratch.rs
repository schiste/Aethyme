//! The broker's records of per-session scratch directories
//! ([`crate::session_scratch`]): created at `start` (or on first use by a
//! command the broker runs for an older session), replaced by a fresh one on
//! `start --reuse`, and retired by the checkout retirement lane once the
//! session is closed, finished or cleaned (or the directory was replaced).
//!
//! Retirement never deletes: it proves no process has its working directory
//! or an open file inside (the lane's one open-file observation), takes the
//! repository lifecycle claim without waiting, verifies the directory is the
//! one recorded, and renames it into the pool's checkout trash. The paced
//! host-wide deleter unlinks it later, after its own open-file observation.
//! Anything kept is retried on the next run, its reason recorded.

use super::retire::RetireRun;
use crate::Broker;
use crate::session_scratch::{FailureScope, MoveFailure, Refusal, ScratchRecord, ScratchRecords};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod availability;
mod blocked_closes;
mod closed_removal;
mod command_temp_lifecycle;
mod creation;
mod keep_checks;
mod pass_cursor;
mod pass_limits;
mod phase_progress;
mod phase_state;
mod phase_timing;
mod record_checks;
mod record_class_checks;
mod record_lookup;
mod record_removal;
mod record_updates;
mod retirement_removal;
mod usage_records;

#[cfg(test)]
pub(crate) use availability::scratch_instruction;
use blocked_closes::keep_command_temp;
use blocked_closes::resume_after;
use keep_checks::is_refusal_keep;
use keep_checks::kept_counter;
use pass_cursor::lap_quota;
use pass_cursor::lap_starts;
use pass_cursor::merged_cursor;
use pass_cursor::rotate_after;
use pass_limits::lap_min_per_pass;
use pass_limits::measured_per_pass;
use pass_limits::moves_per_phase;
use pass_limits::share_budget;
use phase_timing::list_done_container;
use phase_timing::measure_due;
use phase_timing::pending_phase_deadline;
use record_checks::classify_budget;
use record_checks::full_listing_due;
use record_checks::record_class;
use record_checks::signals_to_clear;

/// Broker metadata key holding every recorded scratch directory.
pub(crate) const SESSION_SCRATCH_RECORDS_KEY: &str = "session_scratch.records";

/// Bytes the deleter freed removing scratch directories, all runs.
const SESSION_SCRATCH_FREED_KEY: &str = "session_scratch.bytes_freed_total";

/// The longest one retirement run spends retiring scratch directories (the
/// moves are O(1) renames; this bounds the per-directory proofs).
pub(crate) const SCRATCH_RETIRE_BUDGET: Duration = Duration::from_secs(5);

/// The longest one retirement run spends measuring live scratch directories.
const SCRATCH_MEASURE_BUDGET: Duration = Duration::from_secs(2);

/// The fresh open-file observation a replaced directory gets right before
/// its rename.
const SUPERSEDED_PROCESS_USE_BUDGET: Duration = Duration::from_secs(10);

/// Unrecorded container entries named per run, at most.
const UNRECORDED_NAMES_MAX: usize = 20;

/// Finished command runs moved per scratch directory per run, at most.
const FINISHED_RUNS_PER_PASS: usize = 64;

/// Finished command runs counted per scratch directory for the ledger.
const FINISHED_RUNS_COUNTED_MAX: usize = 4096;

/// Broker metadata key holding where each phase of the last scratch pass
/// stopped ([`ScratchRetireCursor`]).
pub(crate) const SESSION_SCRATCH_CURSOR_KEY: &str = "session_scratch.retire_cursor";

/// Failed moves in a row after which a phase stops for this run (a systemic
/// failure, [`MoveFailure::systemic`], stops it at once when it affects the
/// whole process, and closes only its pool or volume otherwise, see
/// [`Blocked`]): a failing move is
/// retried on the next run, never in a loop. In the finished-runs phase it
/// counts records whose visit ended on a failed move, and also caps the
/// failed moves in a row within one record, after which the phase passes
/// to the next record.
const MOVE_FAILURES_BEFORE_STOP: usize = 3;

/// Moves attempted per phase per run, at most.
const MOVES_PER_PHASE: usize = 256;

/// The attachment counting failed moves by `<subject>.<step>.<cause>`.
const MOVE_FAILURES_ATTACHMENT: &str = "scratch_move_failures";

/// The longest one pass spends on the filesystem while it classifies
/// records: the listing of each pool's scratch container, clearing the
/// finished-run signals it found, and listing the done containers of the
/// records due for a listing (at least one); what is left stays due for the
/// next pass. Reading every session's state is one store query and is not
/// cut short. The full listing lap and the probes of closed records have
/// their own, smaller budgets.
const SCRATCH_CLASSIFY_BUDGET: Duration = Duration::from_secs(2);

/// How often every open session's done container is listed whatever the
/// finished-run signals say: the backstop for a marker whose signal could
/// not be written, or that a broker without signals wrote. A lap starts at
/// most this often, and never while the previous one is unfinished.
const SCRATCH_FULL_LISTING_INTERVAL_MS: i64 = 60 * 60 * 1000;

/// A full listing lap is paced to reach its last record this long after it
/// started (half the interval): each pass lists its share of the lap, not
/// the whole lap at once.
const SCRATCH_LAP_SPREAD_MS: i64 = 30 * 60 * 1000;

/// Lap listings a pass owes at least while records are left in the lap, so
/// a repository with few records goes round in one pass.
const SCRATCH_LAP_MIN_PER_PASS: usize = 8;

/// The longest one pass spends on its share of the full listing lap (at
/// least one listing when it owes any).
const SCRATCH_LAP_BUDGET: Duration = Duration::from_millis(500);

/// The longest one pass spends probing closed records for a gone directory
/// (at least one probe when there is a closed record).
const SCRATCH_PROBE_BUDGET: Duration = Duration::from_millis(500);

/// Broker metadata key holding the measurement lap of live scratch
/// directories ([`MeasureLap`]).
const SESSION_SCRATCH_MEASURE_KEY: &str = "session_scratch.measure_lap";

/// A measurement lap starts at most this often after the last one went
/// round; between laps a pass walks nothing and the ledger shows the last
/// complete lap.
const SCRATCH_MEASURE_INTERVAL_MS: i64 = 15 * 60 * 1000;

/// How far past the lane's own deadline the scratch pass may start new
/// work. With an item already in flight (at most one fresh open-file
/// observation of a replaced directory, 10 s, and one rename), a retirement
/// run ends at most this plus 10 s plus one move past its deadline.
pub(crate) const SCRATCH_OVERRUN_MAX: Duration = Duration::from_secs(20);

#[cfg(test)]
thread_local! {
    static MOVES_PER_PHASE_FOR_TEST: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
    static CLASSIFY_BUDGET_FOR_TEST: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
    static LAP_MIN_PER_PASS_FOR_TEST: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
    static MEASURED_PER_PASS_FOR_TEST: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// Where each phase of the last scratch retirement pass stopped: the key of
/// the last record it judged, or nothing once a phase went round; and which
/// open records' done containers are due for a listing.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ScratchRetireCursor {
    /// The last record whose done container was listed: the next pass lists
    /// the due records after it first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    classify: Option<String>,
    /// Open records whose done container the next pass lists: signaled
    /// ones, the ones whose last listing showed a finished run or could not
    /// be read, and (from older brokers) every open one when a full listing
    /// lap started. A record leaves only after a listing showed none.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    listing_due: std::collections::BTreeSet<String>,
    /// When the last full listing lap started (epoch ms); none yet means
    /// one is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    full_listing_started_ms: Option<i64>,
    /// A full listing lap is in progress: each pass lists the open records
    /// after `lap_after`, in key order, its paced share at a time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    lap_open: bool,
    /// The last record the lap in progress reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lap_after: Option<String>,
    /// Records the lap in progress reached so far (its pace).
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    lap_listed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command_temps: Option<String>,
    /// Per record key, the name of the last finished run judged when the
    /// record's last visit ended before it went through all its runs: the
    /// next visit starts after it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    command_temp_runs: std::collections::BTreeMap<String, String>,
}

/// How one record's visit in the finished-runs phase ended.
#[derive(Debug, Default)]
struct RunsVisit {
    /// The record counts as judged: the phase may go on to the next one.
    judged: bool,
    /// The run cursor to store for the record (nothing once it went round).
    run_cursor: Option<String>,
    /// The visit ended on a failed move.
    ended_failing: bool,
    /// The verified listing found no finished run: the record leaves the
    /// listing-due set.
    found_none: bool,
}

/// What the scratch pass does with a record, from its session's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordClass {
    /// Replaced, or its session closed, cleaned or gone: retire it.
    Retire,
    /// Its session is open: only its finished runs are retired.
    Open,
    /// The session could not be read: kept as `session_unknown`.
    Unknown,
}

fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

/// What one measurement lap of live scratch directories found so far.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct MeasureTotals {
    /// Records measured.
    #[serde(default)]
    measured: usize,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    largest_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    largest_session_id: Option<i64>,
    /// A record's walk stopped at the budget: the bytes are a lower bound.
    #[serde(default)]
    partial: bool,
    #[serde(default)]
    finished_runs: usize,
    #[serde(default)]
    finished_run_bytes: u64,
}

/// The measurement of live scratch directories, spread over passes: a lap
/// walks the records in key order, resuming after `after`, until it goes
/// round; the ledger shows the last complete lap (the lap in progress, as a
/// lower bound, before any went round).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct MeasureLap {
    /// When the lap in progress started; none when none is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_ms: Option<i64>,
    /// The last record the lap in progress measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<String>,
    #[serde(default)]
    so_far: MeasureTotals,
    /// The last lap that went round, and when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last: Option<MeasureTotals>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_completed_ms: Option<i64>,
}

/// One phase of a scratch pass: its deadline, its move cap, and its stop
/// rule for failed moves.
struct Phase {
    deadline: Instant,
    attempted: usize,
    failures_in_a_row: usize,
    stopped: bool,
    last_done: Option<String>,
}

/// The pools and volumes a systemic failure closed for the rest of a pass:
/// a failure of one pool's trash or its store row
/// ([`crate::session_scratch::FailureScope::Pool`]) skips that pool's
/// records, a full, read-only or unsupported volume
/// ([`crate::session_scratch::FailureScope::Volume`]) skips the records on
/// that device. Other pools and volumes go on.
#[derive(Debug, Default)]
struct Blocked {
    pools: std::collections::BTreeSet<PathBuf>,
    devices: std::collections::BTreeSet<u64>,
}

/// The instruction shown with an available scratch directory.
pub(crate) const SCRATCH_INSTRUCTION: &str = "Put build output (pass it as a tool's --target-dir, --out-dir or output path) and temporary files in this directory instead of the system temp folder; commands the broker runs for the session get it as $AETHYME_SESSION_SCRATCH_DIR, and the broker removes it when the session is finished, closed or cleaned.";

/// What `start`, `--reuse` and `--adopt` report about the session's scratch
/// directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionScratch {
    /// The directory, when the session has one.
    pub(crate) path: Option<PathBuf>,
    /// The instruction when it has one; why not otherwise.
    pub(crate) note: String,
}

/// What one retirement run did with scratch directories.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ScratchRetireReport {
    /// Directories judged (their session closed, or replaced).
    pub examined: usize,
    /// Moved into the trash.
    pub retired: usize,
    /// Records of directories already gone, dropped.
    pub forgotten_missing: usize,
    /// Kept, by reason.
    pub kept: std::collections::BTreeMap<String, usize>,
    /// Entries in a scratch container the broker did not record (left alone).
    pub unrecorded: Vec<String>,
    /// The run's deadline stopped the pass; the next run goes on.
    pub more_remaining: bool,
    /// Finished command runs ([`crate::command_temp`]) of open sessions
    /// moved into the trash.
    pub command_temps_retired: usize,
    /// Finished command runs kept (in use, or refused), retried next run.
    pub command_temps_kept: usize,
    /// Those keeps by reason: `in_use`, `process_use_unknown`, a refusal
    /// code, or `move_failed.<step>.<cause>`.
    pub command_temps_kept_by_reason: std::collections::BTreeMap<String, usize>,
    /// Directories kept because their move failed, by `<step>.<cause>`.
    pub kept_causes: std::collections::BTreeMap<String, usize>,
    /// A phase stopped after failed moves ([`MOVE_FAILURES_BEFORE_STOP`]).
    pub stopped_after_failures: bool,
    /// Recorded scratch directories.
    pub records: usize,
    /// Open sessions whose done container lists a finished run.
    pub sessions_with_finished_runs: usize,
    /// The classification stopped at its budget with records still due for
    /// a listing; the next pass goes on.
    pub classify_incomplete: bool,
    /// Done containers listed (records due for a listing reached, and the
    /// full listing lap's share).
    pub listed: usize,
    /// Of those, listed by the full listing lap.
    pub lap_listed: usize,
    /// Open records the lap in progress has still to reach (none once it
    /// went round, or when none is in progress).
    pub lap_remaining: usize,
    /// Closed records whose directory was probed for being gone.
    pub probed: usize,
    /// Finished-run signals read (and cleared) this pass.
    pub signals: usize,
    /// Records still due for a listing after the pass.
    pub listing_due: usize,
    /// Due records whose done container could not be read: kept due.
    pub listing_unknown: usize,
    /// This pass started a full listing lap (every open record due).
    pub full_listing: bool,
    /// The run's open-file observation failed: nothing was judged.
    pub process_use_unknown: bool,
    /// Records passed because a systemic failure closed their pool or
    /// volume for this pass ([`Blocked`]); retried on a later lap.
    pub skipped_closed_scope: usize,
    /// Keeps to write into the records, once per pass: key and reason.
    keeps_to_record: Vec<(String, String)>,
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    fn git(root: &Path, args: &[&str]) -> String {
        let output = crate::git::git_command()
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// A repository with a local `origin`, no closed-checkout grace, and no
    /// process using anything.
    fn fixture() -> (
        tempfile::TempDir,
        crate::test_storage::TestStorage,
        crate::Broker,
    ) {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "Scratch test"]);
        git(&root, &["config", "user.email", "scratch@example.invalid"]);
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
        std::fs::write(root.join("base.txt"), "base\n").unwrap();
        git(&root, &["add", ".gitignore", "base.txt"]);
        git(&root, &["commit", "-qm", "fixture"]);
        aethyme_testkit::ensure_origin(&root);
        git(&root, &["remote", "set-head", "origin", "main"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&root).unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        (owner, storage, broker)
    }

    fn run_retirement(
        broker: &mut crate::Broker,
    ) -> super::super::retire::CheckoutRetirementReport {
        run(broker)
    }

    fn run(broker: &mut crate::Broker) -> super::super::retire::CheckoutRetirementReport {
        broker
            .run_checkout_retirement(Instant::now() + Duration::from_secs(600))
            .unwrap()
    }

    fn started(broker: &mut crate::Broker, label: &str) -> (crate::Session, PathBuf) {
        let session = broker.start_worktree(label, None).unwrap();
        let scratch = broker.ensure_session_scratch(session.id);
        let path = scratch
            .path
            .unwrap_or_else(|| panic!("no scratch: {}", scratch.note));
        (session, path)
    }

    fn using(path: &Path) {
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "cargo".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(path).unwrap(),
            }]),
        ));
    }

    fn nobody_using() {
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
    }

    #[test]
    fn a_started_session_gets_a_scratch_directory_beside_its_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, path) = started(&mut broker, "scratch created");
        let worktree = PathBuf::from(&session.worktree_path);
        let pool = std::fs::canonicalize(worktree.parent().unwrap()).unwrap();
        assert!(path.is_dir());
        assert!(
            path.starts_with(pool.join(crate::session_scratch::SCRATCH_CONTAINER)),
            "{path:?} is in the checkout's pool"
        );
        assert!(!path.starts_with(&worktree), "outside the checkout");
        std::fs::write(path.join("out.o"), b"build output").unwrap();
        assert_eq!(
            git(&worktree, &["status", "--porcelain"]),
            "",
            "never in git status"
        );
        // Discovery: the read-only lookup and the command environment agree.
        assert_eq!(broker.session_scratch_dir(session.id), Some(path.clone()));
        assert_eq!(
            crate::session_scratch::remembered_for_commands(session.id),
            Some(path.clone())
        );
        // Asking again returns the same directory.
        assert_eq!(broker.ensure_session_scratch(session.id).path, Some(path));
    }

    #[test]
    fn finishing_retires_the_scratch_directory_through_the_trash() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, path) = started(&mut broker, "scratch finished");
        std::fs::create_dir_all(path.join("target/debug")).unwrap();
        std::fs::write(path.join("target/debug/app"), b"binary").unwrap();
        let finished = broker.finish(session.id).unwrap();
        assert!(finished.closed, "{finished:#?}");
        assert!(path.is_dir(), "kept until the retirement lane runs");

        let report = run(&mut broker);

        assert_eq!(report.scratch.retired, 1, "{report:#?}");
        assert!(!path.exists(), "moved out of the container");
        assert_eq!(broker.session_scratch_dir(session.id), None);
        assert!(broker.session_scratch_records().is_empty());
        assert_eq!(report.trash.scratch_entries_removed, 1, "{report:#?}");
        assert!(
            broker
                .checkout_trash_rows()
                .values()
                .flat_map(|entries| entries.values())
                .all(|row| !row.scratch),
            "the deleter removed the entry"
        );
    }

    #[test]
    fn a_scratch_directory_in_use_is_kept_then_retired() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, path) = started(&mut broker, "scratch in use");
        broker
            .close_abandoning_unpushed(session.id, "scratch fixture")
            .unwrap();
        using(&path);

        let report = run(&mut broker);

        assert_eq!(
            report.scratch.kept.get("process_using_scratch"),
            Some(&1),
            "{report:#?}"
        );
        assert!(path.is_dir(), "a directory in use is never moved");
        let record = broker
            .session_scratch_records()
            .into_values()
            .next()
            .unwrap();
        assert_eq!(record.keep.as_deref(), Some("process_using_scratch"));
        assert_eq!(record.attempts, 1);

        nobody_using();
        let report = run(&mut broker);
        assert_eq!(
            report.scratch.retired, 1,
            "retried on the next run: {report:#?}"
        );
        assert!(!path.exists());
    }

    #[test]
    fn an_open_session_keeps_its_scratch_directory() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, path) = started(&mut broker, "scratch open");
        let report = run(&mut broker);
        assert_eq!(report.scratch.examined, 0, "{report:#?}");
        assert!(path.is_dir());
    }

    #[test]
    fn a_path_that_is_not_the_recorded_scratch_is_never_moved() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, path) = started(&mut broker, "scratch swapped");
        // The recorded directory is replaced by another one of the same name.
        // (made before the original goes, so it never reuses its inode).
        let replacement = path.with_file_name("replacement");
        std::fs::create_dir(&replacement).unwrap();
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        std::fs::write(path.join("keep.txt"), b"not the broker's").unwrap();
        // And a forged record names the session's checkout.
        let worktree = std::fs::canonicalize(&session.worktree_path).unwrap();
        let forged = crate::session_scratch::ScratchRecord {
            session_id: session.id,
            pool: worktree.parent().unwrap().to_path_buf(),
            entry: format!("../{}", worktree.file_name().unwrap().to_string_lossy()),
            device: 0,
            inode: 0,
            created_ms: 1,
            superseded: true,
            keep: None,
            attempts: 0,
        };
        broker
            .update_meta_json(
                super::SESSION_SCRATCH_RECORDS_KEY,
                |records: &mut crate::session_scratch::ScratchRecords| {
                    records.insert(forged.key(), forged.clone());
                },
            )
            .unwrap();
        broker
            .close_abandoning_unpushed(session.id, "scratch fixture")
            .unwrap();

        let report = run(&mut broker);

        assert_eq!(
            report.scratch.kept.get("identity_changed"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            report.scratch.kept.get("not_a_recorded_scratch"),
            Some(&1),
            "{report:#?}"
        );
        assert!(
            path.join("keep.txt").is_file(),
            "the swapped directory stays"
        );
        assert_eq!(report.scratch.retired, 0);
        assert!(
            broker
                .checkout_trash_rows()
                .values()
                .flat_map(|entries| entries.values())
                .all(|row| !row.scratch),
            "nothing recorded in the trash"
        );
    }

    /// Rewrite every recorded device number, as a remount of the pool's
    /// volume does.
    fn remount_records(broker: &crate::Broker) {
        broker
            .update_meta_json(
                super::SESSION_SCRATCH_RECORDS_KEY,
                |records: &mut crate::session_scratch::ScratchRecords| {
                    for record in records.values_mut() {
                        record.device = record.device.wrapping_add(1000);
                    }
                },
            )
            .unwrap();
    }

    #[test]
    fn a_remounted_volume_is_reidentified_then_retired() {
        let (_owner, _storage, mut broker) = fixture();
        let (open, open_path) = started(&mut broker, "scratch remount open");
        let (closed, closed_path) = started(&mut broker, "scratch remount closed");
        broker
            .close_abandoning_unpushed(closed.id, "scratch fixture")
            .unwrap();
        remount_records(&broker);

        // A command for the open session re-identifies its directory.
        assert_eq!(
            broker.ensure_session_scratch(open.id).path,
            Some(open_path.clone())
        );
        let report = run(&mut broker);

        assert_eq!(report.scratch.retired, 1, "{report:#?}");
        assert!(!closed_path.exists());
        assert!(open_path.is_dir());
        let devices = broker
            .session_scratch_records()
            .into_values()
            .map(|record| record.device)
            .collect::<Vec<_>>();
        let actual = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&open_path).unwrap().dev()
        };
        assert_eq!(devices, vec![actual], "the record carries the new device");
    }

    #[test]
    fn a_remounted_directory_that_was_swapped_is_kept_and_counted() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, path) = started(&mut broker, "scratch remount swapped");
        let replacement = path.with_file_name("replacement");
        std::fs::create_dir(&replacement).unwrap();
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        broker
            .close_abandoning_unpushed(session.id, "scratch fixture")
            .unwrap();
        remount_records(&broker);

        let report = run(&mut broker);

        assert_eq!(
            report.scratch.kept.get("identity_changed"),
            Some(&1),
            "{report:#?}"
        );
        assert!(path.is_dir(), "never moved");
        let record = broker
            .session_scratch_records()
            .into_values()
            .next()
            .unwrap();
        assert!(super::is_refusal_keep(record.keep.as_deref().unwrap()));
    }

    #[test]
    fn a_replaced_directory_gets_a_fresh_observation_before_its_rename() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, first) = started(&mut broker, "scratch reused in use");
        broker.fresh_session_scratch(session.id);
        // The run's observation sees nobody; the fresh one right before the
        // rename sees the agent inside the replaced directory.
        crate::session_holder::queue_process_use_snapshots_for_tests(
            vec![
                crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
                crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                    pid: std::process::id(),
                    command: "shell".into(),
                    descriptor: "cwd".into(),
                    file_type: Some("DIR".into()),
                    path: std::fs::canonicalize(&first).unwrap(),
                }]),
            ],
            false,
        );

        let report = run(&mut broker);

        assert_eq!(
            report.scratch.kept.get("process_using_scratch"),
            Some(&1),
            "{report:#?}"
        );
        assert!(first.is_dir());
    }

    #[test]
    fn reuse_gets_a_fresh_scratch_directory_and_retires_the_old_one() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, first) = started(&mut broker, "scratch reused");
        let fresh = broker.fresh_session_scratch(session.id);
        let second = fresh.path.unwrap_or_else(|| panic!("{}", fresh.note));
        assert_ne!(first, second);
        assert_eq!(broker.session_scratch_dir(session.id), Some(second.clone()));

        let report = run(&mut broker);

        assert_eq!(report.scratch.retired, 1, "{report:#?}");
        assert!(!first.exists(), "the replaced one is retired");
        assert!(second.is_dir(), "the open session keeps its fresh one");
    }

    /// A command's run directory is inside the session scratch; what the
    /// command left there stays in place with a marker beside it, then
    /// reaches the trash through the retirement run and the paced deleter
    /// while the session stays open, its alias and marker going with it.
    #[test]
    fn a_finished_command_run_is_retired_through_the_trash() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, scratch) = started(&mut broker, "command temp retired");
        let temp = broker
            .command_temp_for_session(session.id)
            .expect("a command temp directory");
        let run = temp.run_dir();
        let tmpdir = temp.tmpdir();
        assert!(run.starts_with(&scratch));
        std::fs::write(run.join("leftover.tmp"), b"left by the hook").unwrap();
        let name = run.file_name().unwrap().to_owned();
        broker.finish_command_temp(session.id, Some(temp));
        assert!(run.join("leftover.tmp").is_file(), "kept in place");
        let marker = scratch
            .join(crate::command_temp::DONE_CONTAINER)
            .join(&name);
        assert!(marker.is_file());

        let report = run_retirement(&mut broker);

        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        assert!(!run.exists(), "moved into the trash");
        assert!(!marker.exists(), "marker dropped");
        if tmpdir != run {
            assert!(std::fs::symlink_metadata(&tmpdir).is_err(), "alias removed");
        }
        assert!(scratch.is_dir(), "the open session keeps its scratch");
        assert!(
            broker
                .checkout_trash_rows()
                .values()
                .flat_map(|entries| entries.values())
                .all(|row| !row.scratch),
            "the deleter removed the entry"
        );
    }

    #[test]
    fn a_finished_command_run_in_use_is_kept() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _scratch) = started(&mut broker, "command temp in use");
        let temp = broker.command_temp_for_session(session.id).unwrap();
        let run = temp.run_dir();
        std::fs::write(run.join("out"), b"x").unwrap();
        drop(temp);
        using(&run);
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.command_temps_kept, 1, "{report:#?}");
        assert!(run.join("out").is_file());
    }

    /// Past the count threshold, finishing a run requests the retirement
    /// run; below it, nothing is requested.
    #[test]
    fn many_finished_runs_request_the_retirement_run() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _scratch) = started(&mut broker, "command temp backlog");
        run_retirement(&mut broker);
        let due_later =
            |broker: &crate::Broker| !broker.checkout_retirement_due(crate::clock::epoch_ms());
        assert!(due_later(&broker), "the run scheduled its next pass");
        let _ = crate::command_temp::take_retirement_wanted();
        for index in 0..crate::command_temp::RETIREMENT_REQUEST_RUNS {
            let temp = broker.command_temp_for_session(session.id).unwrap();
            std::fs::write(temp.run_dir().join("out"), b"x").unwrap();
            broker.finish_command_temp(session.id, Some(temp));
            if index + 1 < crate::command_temp::RETIREMENT_REQUEST_RUNS {
                assert!(due_later(&broker), "below the threshold at {index}");
            }
        }
        assert!(
            broker.checkout_retirement_due(crate::clock::epoch_ms()),
            "requested at the threshold"
        );
    }

    #[test]
    fn a_repository_can_opt_out_of_command_temp_directories() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _scratch) = started(&mut broker, "command temp opt out");
        std::fs::write(
            broker.main_root().join(".aethyme/config.toml"),
            "[command_temp]\nenabled = false\n",
        )
        .unwrap();
        assert!(broker.command_temp_for_session(session.id).is_none());
        assert!(!crate::command_temp::remembered_enabled(session.id));
    }

    /// A finished, non-empty command run of `session`: its run directory.
    fn finished_run(broker: &crate::Broker, session: &crate::Session) -> PathBuf {
        let temp = broker
            .command_temp_for_session(session.id)
            .expect("a command temp directory");
        let run = temp.run_dir();
        std::fs::write(run.join("leftover"), b"left by the command").unwrap();
        broker.finish_command_temp(session.id, Some(temp));
        assert!(run.is_dir());
        run
    }

    /// Restores the per-phase move cap when dropped.
    struct MovesPerPhase;

    impl MovesPerPhase {
        fn set(limit: usize) -> Self {
            super::MOVES_PER_PHASE_FOR_TEST.with(|cell| cell.set(Some(limit)));
            Self
        }
    }

    impl Drop for MovesPerPhase {
        fn drop(&mut self) {
            super::MOVES_PER_PHASE_FOR_TEST.with(|cell| cell.set(None));
        }
    }

    /// Clears the injected rename failure when dropped.
    struct FailingRenames;

    impl FailingRenames {
        fn with(errno: i32) -> Self {
            crate::session_scratch::fail_renames_for_test(Some(errno));
            Self
        }
    }

    impl Drop for FailingRenames {
        fn drop(&mut self) {
            crate::session_scratch::fail_renames_for_test(None);
        }
    }

    #[test]
    fn rotation_starts_after_the_cursor() {
        let items = vec![("a", 1), ("b", 2), ("c", 3)];
        let keys = |items: Vec<(&str, i32)>| items.into_iter().map(|(_, v)| v).collect::<Vec<_>>();
        assert_eq!(keys(super::rotate_after(items.clone(), None)), [1, 2, 3]);
        assert_eq!(
            keys(super::rotate_after(items.clone(), Some("a"))),
            [2, 3, 1]
        );
        assert_eq!(
            keys(super::rotate_after(items.clone(), Some("bb"))),
            [3, 1, 2]
        );
        assert_eq!(keys(super::rotate_after(items, Some("z"))), [1, 2, 3]);
    }

    #[test]
    fn errno_causes_are_named_by_kind() {
        let cause =
            |errno| crate::checkout_trash::errno_cause(&std::io::Error::from_raw_os_error(errno));
        assert_eq!(cause(libc::EMFILE), "too_many_open_files");
        assert_eq!(cause(libc::ENFILE), "too_many_open_files");
        assert_eq!(cause(libc::ENOSPC), "no_space");
        assert_eq!(cause(libc::ENOTSUP), "unsupported");
        assert_eq!(cause(libc::EOPNOTSUPP), "unsupported");
        assert_eq!(cause(libc::EINVAL), "unsupported");
        assert_eq!(cause(libc::EACCES), "denied");
        assert_eq!(cause(libc::EPERM), "denied");
        assert_eq!(cause(libc::ENOENT), "not_found");
        assert_eq!(cause(libc::EXDEV), "crosses_device");
        assert_eq!(cause(libc::EHOSTDOWN), "other");
        let failure = |step, cause| crate::session_scratch::MoveFailure { step, cause };
        use crate::session_scratch::MoveStep;
        assert!(failure(MoveStep::Rename, "unsupported").systemic());
        assert!(failure(MoveStep::Open, "too_many_open_files").systemic());
        assert!(failure(MoveStep::TrashRecord, "store").systemic());
        use crate::session_scratch::FailureScope;
        assert_eq!(
            failure(MoveStep::Open, "too_many_open_files").scope(),
            FailureScope::Process
        );
        assert_eq!(
            failure(MoveStep::TrashOpen, "too_many_open_files").scope(),
            FailureScope::Process
        );
        assert_eq!(
            failure(MoveStep::TrashOpen, "not_private").scope(),
            FailureScope::Pool
        );
        assert_eq!(
            failure(MoveStep::TrashRecord, "store").scope(),
            FailureScope::Pool
        );
        assert_eq!(
            failure(MoveStep::Rename, "no_space").scope(),
            FailureScope::Volume
        );
        assert!(!failure(MoveStep::Inspect, "io").systemic());
        assert_eq!(failure(MoveStep::Rename, "denied").key(), "rename.denied");
    }

    /// The pass resumes after the record where the last one stopped: a
    /// finished run that is kept (in use) at the front of the order does
    /// not starve the sessions after it, as the measured passes that walked
    /// from the first record every time did.
    #[test]
    fn each_pass_resumes_after_the_last_record_judged() {
        let (_owner, _storage, mut broker) = fixture();
        let mut sessions = (0..3)
            .map(|index| started(&mut broker, &format!("command temp order {index}")).0)
            .collect::<Vec<_>>();
        // The run kept in use belongs to the record judged first.
        let first_id = broker
            .session_scratch_records()
            .into_values()
            .next()
            .unwrap()
            .session_id;
        sessions.sort_by_key(|session| session.id != first_id);
        let kept = finished_run(&broker, &sessions[0]);
        let runs = [
            finished_run(&broker, &sessions[1]),
            finished_run(&broker, &sessions[2]),
        ];
        let _cap = MovesPerPhase::set(1);
        using(&kept);

        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.sessions_with_finished_runs, 3, "{report:#?}");
        assert_eq!(
            report.scratch.command_temps_kept_by_reason.get("in_use"),
            Some(&1),
            "{report:#?}"
        );
        assert!(report.scratch.more_remaining, "{report:#?}");
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");

        assert!(runs.iter().all(|run| !run.exists()), "both reached");
        assert!(kept.is_dir(), "the run in use stays");
    }

    /// A rename the filesystem does not support (no exclusive rename) keeps
    /// the run, counts it under its step and cause, and closes its volume
    /// for the pass instead of failing every run on it in turn; the next
    /// run retires them once renames work.
    #[test]
    fn an_unsupported_rename_is_counted_and_closes_its_volume() {
        let (_owner, _storage, mut broker) = fixture();
        let (first, _) = started(&mut broker, "command temp rename first");
        let (second, _) = started(&mut broker, "command temp rename second");
        let runs = [
            finished_run(&broker, &first),
            finished_run(&broker, &second),
        ];
        let failing = FailingRenames::with(libc::ENOTSUP);

        let report = run_retirement(&mut broker);

        assert_eq!(
            report
                .scratch
                .command_temps_kept_by_reason
                .get("move_failed.rename.unsupported"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(report.scratch.command_temps_kept, 1, "one attempt only");
        assert_eq!(report.scratch.skipped_closed_scope, 1, "{report:#?}");
        assert!(!report.scratch.stopped_after_failures, "{report:#?}");
        assert!(runs.iter().all(|run| run.is_dir()), "nothing moved");

        drop(failing);
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.command_temps_retired, 2, "{report:#?}");
        assert!(runs.iter().all(|run| !run.exists()));
    }

    /// A rename failing for one entry (not systemic) is retried at most once
    /// per run, and three in a row stop the phase.
    #[test]
    fn failing_moves_in_a_row_stop_the_phase() {
        let (_owner, _storage, mut broker) = fixture();
        let sessions = (0..4)
            .map(|index| started(&mut broker, &format!("command temp denied {index}")).0)
            .collect::<Vec<_>>();
        for session in &sessions {
            finished_run(&broker, session);
        }
        let _failing = FailingRenames::with(libc::EACCES);

        let report = run_retirement(&mut broker);

        assert_eq!(
            report
                .scratch
                .command_temps_kept_by_reason
                .get("move_failed.rename.denied"),
            Some(&3),
            "{report:#?}"
        );
        assert!(report.scratch.stopped_after_failures, "{report:#?}");
    }

    /// A closed session's scratch directory whose trash cannot be opened (a
    /// trash directory open to others) is kept, counted as
    /// `trash_open.not_private`, and retired once the trash is usable.
    #[test]
    fn a_refused_trash_is_counted_by_cause() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, path) = started(&mut broker, "scratch trash refused");
        broker
            .close_abandoning_unpushed(session.id, "scratch fixture")
            .unwrap();
        let pool =
            std::fs::canonicalize(PathBuf::from(&session.worktree_path).parent().unwrap()).unwrap();
        let trash = pool.join(crate::checkout_trash::TRASH_DIR);
        std::fs::create_dir(&trash).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o755)).unwrap();

        let report = run(&mut broker);

        assert_eq!(
            report.scratch.kept_causes.get("trash_open.not_private"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(report.scratch.kept.get("move_failed"), Some(&1));
        assert!(path.is_dir(), "never moved");

        std::fs::remove_dir(&trash).unwrap();
        let report = run(&mut broker);
        assert_eq!(report.scratch.retired, 1, "{report:#?}");
        assert!(!path.exists());
    }

    /// The session whose scratch record is judged first, then the others.
    fn sessions_in_record_order(
        broker: &mut crate::Broker,
        count: usize,
        label: &str,
    ) -> Vec<crate::Session> {
        let mut sessions = (0..count)
            .map(|index| started(broker, &format!("{label} {index}")).0)
            .collect::<Vec<_>>();
        let order = broker
            .session_scratch_records()
            .into_values()
            .map(|record| record.session_id)
            .collect::<Vec<_>>();
        sessions.sort_by_key(|session| order.iter().position(|id| *id == session.id));
        sessions
    }

    /// The run names of `runs`, in the order the finished-runs phase takes
    /// them.
    fn run_names(runs: &[PathBuf]) -> Vec<String> {
        runs.iter()
            .map(|run| run.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    /// Runs failing every time cannot hide the runs behind them: three
    /// failed moves in a row in one record pass to the next record (a later
    /// session is reached in the same pass, and the phase does not stop),
    /// and the next pass starts that record after the failing runs, so its
    /// fourth run is retired.
    #[test]
    fn runs_failing_every_time_do_not_hide_the_runs_behind_them() {
        let (_owner, _storage, mut broker) = fixture();
        let sessions = sessions_in_record_order(&mut broker, 2, "command temp stuck");
        let mut stuck = (0..4)
            .map(|_| finished_run(&broker, &sessions[0]))
            .collect::<Vec<_>>();
        stuck.sort_by_key(|run| run.file_name().unwrap().to_owned());
        let fine = stuck.pop().unwrap();
        let behind = finished_run(&broker, &sessions[1]);
        crate::session_scratch::fail_renames_of_for_test(libc::EACCES, run_names(&stuck));
        let _clear = FailingRenames;

        let report = run_retirement(&mut broker);
        assert_eq!(
            report
                .scratch
                .command_temps_kept_by_reason
                .get("move_failed.rename.denied"),
            Some(&3),
            "{report:#?}"
        );
        assert!(!report.scratch.stopped_after_failures, "{report:#?}");
        assert!(
            !report.scratch.more_remaining,
            "failures are not busy: {report:#?}"
        );
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        assert!(!behind.exists(), "the later session is reached");
        assert!(fine.is_dir(), "behind the failing runs in this pass");

        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        assert!(!fine.exists(), "the run behind the failing ones is retired");
        assert!(
            stuck.iter().all(|run| run.is_dir()),
            "the failing runs stay"
        );
    }

    /// A failure that affects the whole process (out of descriptors) at a
    /// record's first run stops the phase without judging the record: the
    /// phase cursor stays before it.
    #[test]
    fn a_process_wide_stop_does_not_judge_the_record() {
        let (_owner, _storage, mut broker) = fixture();
        let sessions = sessions_in_record_order(&mut broker, 2, "command temp systemic");
        let first = finished_run(&broker, &sessions[0]);
        let second = finished_run(&broker, &sessions[1]);
        let failing = FailingRenames::with(libc::EMFILE);

        let report = run_retirement(&mut broker);
        assert!(report.scratch.stopped_after_failures, "{report:#?}");
        assert_eq!(report.scratch.command_temps_kept, 1, "{report:#?}");
        let cursor: super::ScratchRetireCursor =
            broker.meta_json(super::SESSION_SCRATCH_CURSOR_KEY);
        assert_eq!(cursor.command_temps, None, "not judged: {cursor:?}");
        assert!(cursor.command_temp_runs.is_empty(), "{cursor:?}");

        drop(failing);
        let _cap = MovesPerPhase::set(1);
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        assert!(!first.exists(), "the record that stopped comes first");
        assert!(second.is_dir());
    }

    /// A systemic failure confined to one pool (its trash refused) closes
    /// that pool for the pass: its other records are passed and counted,
    /// another pool's finished runs are retired in the same pass, and the
    /// failing pool's records are retried on a later lap.
    #[test]
    fn a_failing_pool_does_not_hold_back_another_pool() {
        let (owner, _storage, mut broker) = fixture();
        let pools = std::fs::canonicalize(owner.path()).unwrap().join("pools");
        let (failing_pool, other_pool) = (pools.join("a-pool"), pools.join("b-pool"));
        std::fs::create_dir_all(&failing_pool).unwrap();
        std::fs::create_dir_all(&other_pool).unwrap();
        let sessions = (0..3)
            .map(|index| {
                broker
                    .start_worktree(&format!("command temp pools {index}"), None)
                    .unwrap()
            })
            .collect::<Vec<_>>();
        // Two sessions' scratch directories in the failing pool (sorting
        // first), one in the other pool.
        let records = [&failing_pool, &failing_pool, &other_pool]
            .iter()
            .zip(&sessions)
            .map(|(pool, session)| crate::session_scratch::create(pool, session.id).unwrap())
            .collect::<Vec<_>>();
        broker
            .update_meta_json(
                super::SESSION_SCRATCH_RECORDS_KEY,
                |stored: &mut crate::session_scratch::ScratchRecords| {
                    stored.clear();
                    for record in &records {
                        stored.insert(record.key(), record.clone());
                    }
                },
            )
            .unwrap();
        let runs = sessions
            .iter()
            .map(|session| finished_run(&broker, session))
            .collect::<Vec<_>>();
        assert!(runs[0].starts_with(&failing_pool) && runs[2].starts_with(&other_pool));
        let trash = failing_pool.join(crate::checkout_trash::TRASH_DIR);
        std::fs::create_dir(&trash).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o755)).unwrap();

        let report = run_retirement(&mut broker);

        assert_eq!(
            report
                .scratch
                .command_temps_kept_by_reason
                .get("move_failed.trash_open.not_private"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(report.scratch.skipped_closed_scope, 1, "{report:#?}");
        assert!(!report.scratch.stopped_after_failures, "{report:#?}");
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        assert!(
            !runs[2].exists(),
            "the other pool is reached in the same pass"
        );
        assert!(runs[0].is_dir() && runs[1].is_dir());

        std::fs::remove_dir(&trash).unwrap();
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.command_temps_retired, 2, "{report:#?}");
        assert!(
            runs.iter().all(|run| !run.exists()),
            "retried on a later lap"
        );
    }

    /// The finished-runs phase keeps at least half the budget after a
    /// closed phase that overran, and never runs past the latest start.
    #[test]
    fn the_finished_runs_phase_has_a_floor() {
        let started = Instant::now();
        let budget = Duration::from_secs(5);
        let latest = started + Duration::from_secs(60);
        assert_eq!(
            super::pending_phase_deadline(started, budget, started, latest),
            started + budget
        );
        let overran = started + Duration::from_secs(12);
        assert_eq!(
            super::pending_phase_deadline(started, budget, overran, latest),
            overran + budget / 2
        );
        let near = started + Duration::from_secs(4);
        assert_eq!(
            super::pending_phase_deadline(started, budget, overran, near),
            near
        );
    }

    /// Whether the volume of an [`absent_record`] is mounted.
    enum Volume {
        Away,
        Mounted,
    }

    /// A record of `session_id` whose pool, under `owner`, does not exist:
    /// on `owner`'s device when the volume is mounted (the pool was
    /// removed), on another device when it is away (the nearest existing
    /// ancestor then stands on another volume, as a mount point does).
    fn absent_record(
        owner: &Path,
        session_id: i64,
        volume: Volume,
    ) -> crate::session_scratch::ScratchRecord {
        use std::os::unix::fs::MetadataExt as _;
        let owner = std::fs::canonicalize(owner).unwrap();
        let device = std::fs::metadata(&owner).unwrap().dev();
        crate::session_scratch::ScratchRecord {
            session_id,
            pool: owner.join("removed-volume").join("pool"),
            entry: format!("s{session_id}-abc"),
            device: match volume {
                Volume::Away => device.wrapping_add(1000),
                Volume::Mounted => device,
            },
            inode: 1,
            created_ms: 1,
            superseded: false,
            keep: None,
            attempts: 0,
        }
    }

    /// Make `record` the only scratch record.
    fn only_record(broker: &crate::Broker, record: &crate::session_scratch::ScratchRecord) {
        broker
            .update_meta_json(
                super::SESSION_SCRATCH_RECORDS_KEY,
                |records: &mut crate::session_scratch::ScratchRecords| {
                    records.clear();
                    records.insert(record.key(), record.clone());
                },
            )
            .unwrap();
    }

    /// A closed session's directory whose pool was removed from a volume
    /// that is mounted (its nearest existing ancestor is on the recorded
    /// device) is really gone: the record is forgotten, not kept forever.
    #[test]
    fn a_removed_pool_on_a_mounted_volume_is_forgotten() {
        let (owner, _storage, mut broker) = fixture();
        let (session, _path) = started(&mut broker, "scratch pool removed");
        broker
            .close_abandoning_unpushed(session.id, "scratch fixture")
            .unwrap();
        let removed = absent_record(owner.path(), session.id, Volume::Mounted);
        only_record(&broker, &removed);

        let report = run(&mut broker);

        assert_eq!(report.scratch.forgotten_missing, 1, "{report:#?}");
        assert_eq!(report.scratch.kept.get("pool_unavailable"), None);
        assert!(broker.session_scratch_records().is_empty());
    }

    /// An open session's record of a directory on a volume that is away is
    /// kept, and no fresh directory is made in its place; once the volume
    /// is mounted and the directory is really gone, the record is forgotten
    /// and a fresh directory made.
    #[test]
    fn an_open_session_keeps_its_record_while_its_volume_is_away() {
        let (owner, _storage, mut broker) = fixture();
        let (session, _path) = started(&mut broker, "scratch volume away");
        let away = absent_record(owner.path(), session.id, Volume::Away);
        only_record(&broker, &away);

        let scratch = broker.ensure_session_scratch(session.id);

        assert_eq!(scratch.path, None, "{}", scratch.note);
        let records = broker.session_scratch_records();
        assert_eq!(records.len(), 1, "{records:#?}");
        assert!(records.contains_key(&away.key()), "the record is kept");

        let removed = absent_record(owner.path(), session.id, Volume::Mounted);
        only_record(&broker, &removed);
        let scratch = broker.ensure_session_scratch(session.id);
        let fresh = scratch.path.unwrap_or_else(|| panic!("{}", scratch.note));
        assert!(fresh.is_dir());
        let records = broker.session_scratch_records();
        assert_eq!(records.len(), 1, "{records:#?}");
        assert!(!records.contains_key(&removed.key()), "forgotten");
    }

    /// Restores the classification budget when dropped.
    struct ClassifyBudget;

    impl ClassifyBudget {
        fn set(budget: Duration) -> Self {
            super::CLASSIFY_BUDGET_FOR_TEST.with(|cell| cell.set(Some(budget)));
            Self
        }
    }

    impl Drop for ClassifyBudget {
        fn drop(&mut self) {
            super::CLASSIFY_BUDGET_FOR_TEST.with(|cell| cell.set(None));
        }
    }

    /// With no classification budget, each pass lists one due record and
    /// the next pass resumes after it: every finished run is reached within
    /// as many passes as there are due records. The busy cadence holds while
    /// a pass retires something, not merely because listing did not finish;
    /// a record whose listing shows nothing leaves the due set, and once
    /// none is left a pass lists nothing.
    #[test]
    fn a_listing_cut_at_its_budget_resumes_and_reaches_every_finished_run() {
        let (_owner, _storage, mut broker) = fixture();
        let sessions = sessions_in_record_order(&mut broker, 3, "scratch listing cut");
        let runs = sessions
            .iter()
            .map(|session| finished_run(&broker, session))
            .collect::<Vec<_>>();
        let _budget = ClassifyBudget::set(Duration::ZERO);

        for (pass, run) in runs.iter().enumerate() {
            let report = run_retirement(&mut broker);
            assert!(report.scratch.classify_incomplete, "{report:#?}");
            assert_eq!(report.scratch.listed, 1, "{report:#?}");
            assert_eq!(
                report.scratch.command_temps_retired, 1,
                "pass {pass}: {report:#?}"
            );
            assert!(report.scratch.more_remaining, "{report:#?}");
            assert!(!run.exists(), "pass {pass} reaches the next record");
        }
        // Each record is listed once more, shows nothing and leaves.
        for _ in 0..runs.len() {
            let report = run_retirement(&mut broker);
            assert_eq!(report.scratch.listed, 1, "{report:#?}");
            assert_eq!(report.scratch.command_temps_retired, 0, "{report:#?}");
            assert!(!report.scratch.more_remaining, "{report:#?}");
        }
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.listed, 0, "{report:#?}");
        assert_eq!(report.scratch.listing_due, 0, "{report:#?}");
        assert!(!report.scratch.classify_incomplete, "{report:#?}");
    }

    /// A pass whose open-file observation failed judges nothing, and the
    /// finished run its consumed signal made due stays due: the next pass
    /// retires it with no new signal.
    #[test]
    fn a_failed_observation_keeps_a_finished_run_due() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, scratch) = started(&mut broker, "scratch due unobserved");
        let run = finished_run(&broker, &session);
        let pool = scratch.parent().unwrap().parent().unwrap().to_path_buf();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Incomplete {
                reason: "lsof refused".into(),
                observed: Vec::new(),
            },
        ));

        let report = run_retirement(&mut broker);
        assert!(report.scratch.process_use_unknown, "{report:#?}");
        assert_eq!(report.scratch.command_temps_retired, 0, "{report:#?}");
        assert_eq!(report.scratch.listing_due, 1, "{report:#?}");
        assert!(run.is_dir());
        assert!(
            crate::session_scratch::list_container(&pool)
                .signals
                .is_empty(),
            "the signal was consumed"
        );

        nobody_using();
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.signals, 0, "{report:#?}");
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        assert!(!run.exists());
    }

    /// A closed session's record whose directory is proven gone on a
    /// mounted volume is forgotten in classification, with no open-file
    /// observation at all (here it would fail); a record on a volume that
    /// is away is never forgotten that way, and still waits for an
    /// observation.
    #[test]
    fn a_gone_directory_is_forgotten_without_an_observation_unless_its_volume_is_away() {
        let (owner, _storage, mut broker) = fixture();
        let (session, path) = started(&mut broker, "scratch gone early");
        broker
            .close_abandoning_unpushed(session.id, "scratch fixture")
            .unwrap();
        std::fs::remove_dir(&path).unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Incomplete {
                reason: "lsof refused".into(),
                observed: Vec::new(),
            },
        ));

        let report = run(&mut broker);
        assert_eq!(report.scratch.forgotten_missing, 1, "{report:#?}");
        assert_eq!(report.scratch.probed, 1, "{report:#?}");
        assert!(!report.scratch.process_use_unknown, "{report:#?}");
        assert!(broker.session_scratch_records().is_empty());

        let away = absent_record(owner.path(), session.id, Volume::Away);
        only_record(&broker, &away);
        let report = run(&mut broker);
        assert_eq!(report.scratch.forgotten_missing, 0, "{report:#?}");
        assert!(report.scratch.process_use_unknown, "{report:#?}");
        assert!(broker.session_scratch_records().contains_key(&away.key()));

        nobody_using();
        let report = run(&mut broker);
        assert_eq!(
            report.scratch.kept.get("pool_unavailable"),
            Some(&1),
            "{report:#?}"
        );
        assert!(broker.session_scratch_records().contains_key(&away.key()));
    }

    /// The sessions' states read in one store query classify every record
    /// exactly as one lookup per record does: open, closed, replaced, and a
    /// session the store does not know; the query is chunked past 500 ids.
    #[test]
    fn batched_classification_equals_the_per_record_lookups() {
        let (owner, _storage, mut broker) = fixture();
        let (open, _) = started(&mut broker, "classes open");
        let (closed, _) = started(&mut broker, "classes closed");
        let (replaced, _) = started(&mut broker, "classes replaced");
        broker
            .close_abandoning_unpushed(closed.id, "scratch fixture")
            .unwrap();
        broker.fresh_session_scratch(replaced.id);
        let unknown = absent_record(owner.path(), 999_999, Volume::Mounted);
        broker
            .update_meta_json(
                super::SESSION_SCRATCH_RECORDS_KEY,
                |records: &mut crate::session_scratch::ScratchRecords| {
                    records.insert(unknown.key(), unknown.clone());
                },
            )
            .unwrap();
        let records = broker.session_scratch_records();

        let batched = broker.scratch_record_classes(&records);
        let per_record = records
            .iter()
            .map(|(key, record)| {
                (
                    key.as_str(),
                    super::record_class(record, broker.scratch_session_status(record.session_id)),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(batched, per_record);
        let classes = batched.values().copied().collect::<Vec<_>>();
        assert_eq!(
            classes
                .iter()
                .filter(|class| **class == super::RecordClass::Open)
                .count(),
            2,
            "the open session and the replaced session's fresh directory: {classes:?}"
        );
        assert_eq!(
            classes
                .iter()
                .filter(|class| **class == super::RecordClass::Retire)
                .count(),
            3,
            "closed, replaced and unknown: {classes:?}"
        );

        let ids = (1..=1200).chain([999_999]).collect::<Vec<i64>>();
        let statuses = broker.store_ref().session_statuses(&ids).unwrap();
        for id in [open.id, closed.id, replaced.id] {
            assert_eq!(
                statuses.get(&id).copied(),
                Some(broker.store_ref().session(id).unwrap().status),
                "session {id}"
            );
        }
        assert!(!statuses.contains_key(&999_999));
    }

    /// Once every record was listed, a pass with nothing new lists nothing
    /// and probes nothing; a finished run's signal makes only its record
    /// due, the next pass retires the run and clears the signal.
    #[test]
    fn an_idle_pass_lists_nothing_and_a_new_marker_is_picked_up() {
        let (_owner, _storage, mut broker) = fixture();
        let (first, scratch) = started(&mut broker, "scratch idle first");
        let (_second, _) = started(&mut broker, "scratch idle second");
        let pool = scratch.parent().unwrap().parent().unwrap().to_path_buf();

        let report = run_retirement(&mut broker);
        assert!(report.scratch.full_listing, "{report:#?}");
        assert_eq!(report.scratch.listed, 2, "{report:#?}");
        let report = run_retirement(&mut broker);
        assert!(!report.scratch.full_listing, "{report:#?}");
        assert_eq!(
            (
                report.scratch.listed,
                report.scratch.probed,
                report.scratch.signals
            ),
            (0, 0, 0),
            "{report:#?}"
        );
        assert!(!report.scratch.classify_incomplete, "{report:#?}");

        let run = finished_run(&broker, &first);
        assert_eq!(
            crate::session_scratch::list_container(&pool).signals,
            vec![scratch.file_name().unwrap().to_string_lossy().into_owned()],
            "finishing the run signals its record"
        );
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.signals, 1, "{report:#?}");
        assert_eq!(report.scratch.listed, 1, "only the signaled record");
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        assert!(!run.exists());
        assert!(
            crate::session_scratch::list_container(&pool)
                .signals
                .is_empty(),
            "the signal is cleared"
        );
        assert!(report.scratch.unrecorded.is_empty(), "{report:#?}");

        // Listed once more (its last listing showed a run), then idle.
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.listed, 1, "{report:#?}");
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.listed, 0, "{report:#?}");
    }

    /// A marker whose signal is missing (a broker without signals wrote it,
    /// or writing the signal failed) is found by the hourly full listing.
    #[test]
    fn a_marker_without_its_signal_is_found_by_the_full_listing() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, scratch) = started(&mut broker, "scratch backstop");
        run_retirement(&mut broker);
        let run = finished_run(&broker, &session);
        let pool = scratch.parent().unwrap().parent().unwrap().to_path_buf();
        let entry = scratch.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            crate::session_scratch::clear_finished_signals(&pool, &[entry]),
            1
        );

        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.listed, 0, "{report:#?}");
        assert!(run.is_dir(), "no signal, no listing before the lap");

        broker
            .update_meta_json(
                super::SESSION_SCRATCH_CURSOR_KEY,
                |cursor: &mut super::ScratchRetireCursor| {
                    cursor.full_listing_started_ms = Some(
                        crate::clock::epoch_ms() - super::SCRATCH_FULL_LISTING_INTERVAL_MS - 1,
                    );
                },
            )
            .unwrap();
        let report = run_retirement(&mut broker);
        assert!(report.scratch.full_listing, "{report:#?}");
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        assert!(!run.exists());
    }

    /// The final cursor write merges the due set: a key another pass stored
    /// since this one read the cursor survives; keys this pass proved need
    /// no listing, and keys whose record is gone, leave.
    #[test]
    fn the_final_cursor_write_merges_the_due_set() {
        let set = |keys: &[&str]| {
            keys.iter()
                .map(|key| (*key).to_owned())
                .collect::<std::collections::BTreeSet<_>>()
        };
        let stored = super::ScratchRetireCursor {
            listing_due: set(&["a", "gained", "emptied", "gone"]),
            classify: Some("old".into()),
            ..super::ScratchRetireCursor::default()
        };
        let next = super::ScratchRetireCursor {
            listing_due: set(&["a", "d"]),
            classify: Some("d".into()),
            full_listing_started_ms: Some(7),
            ..super::ScratchRetireCursor::default()
        };
        let merged = super::merged_cursor(&stored, &next, &set(&["emptied"]), |key| key != "gone");
        assert_eq!(merged.listing_due, set(&["a", "d", "gained"]));
        assert_eq!(merged.classify.as_deref(), Some("d"));
        assert_eq!(merged.full_listing_started_ms, Some(7));
    }

    /// Which signals a pass clears: those of records stored as due, of
    /// records it retires, and orphans whose entry is gone; never one of a
    /// record it did not read (created since) or could not classify.
    #[test]
    fn only_signals_this_pass_accounted_for_are_cleared() {
        let pool = PathBuf::from("/pools/p");
        let key = |entry: &str| {
            pool.join(crate::session_scratch::SCRATCH_CONTAINER)
                .join(entry)
                .to_string_lossy()
                .into_owned()
        };
        let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let listing = crate::session_scratch::ContainerListing {
            entries: names(&["s1-a", "s2-b", "s4-d", "s5-e"]),
            signals: names(&["s1-a", "s2-b", "s3-c", "s4-d", "s5-e"]),
        };
        let due = std::collections::BTreeSet::from([key("s1-a")]);
        let classes = std::collections::BTreeMap::from([
            (key("s1-a"), super::RecordClass::Open),
            (key("s2-b"), super::RecordClass::Retire),
            (key("s5-e"), super::RecordClass::Unknown),
        ]);
        let clear = super::signals_to_clear(&pool, &listing, &due, |k| classes.get(k).copied());
        assert_eq!(clear, names(&["s1-a", "s2-b", "s3-c"]));
    }

    /// A signal of a record created after the pass read the records stays
    /// for the next pass, which lists that record and clears it.
    #[test]
    fn a_signal_of_a_newer_record_survives_the_pass() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, scratch) = started(&mut broker, "scratch newer signal");
        let pool = scratch.parent().unwrap().parent().unwrap().to_path_buf();
        run_retirement(&mut broker);
        let newer = crate::session_scratch::create(&pool, session.id).unwrap();
        assert_eq!(
            crate::session_scratch::signal_finished_run(&newer.path()),
            Some(true)
        );

        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.listed, 0, "{report:#?}");
        assert_eq!(
            crate::session_scratch::list_container(&pool).signals,
            vec![newer.entry.clone()],
            "not cleared: its record was not read"
        );

        broker
            .update_meta_json(
                super::SESSION_SCRATCH_RECORDS_KEY,
                |records: &mut crate::session_scratch::ScratchRecords| {
                    records.insert(newer.key(), newer.clone());
                },
            )
            .unwrap();
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.signals, 1, "{report:#?}");
        assert_eq!(report.scratch.listed, 1, "{report:#?}");
        assert!(
            crate::session_scratch::list_container(&pool)
                .signals
                .is_empty()
        );
    }

    /// A done container that cannot be read says nothing: the record stays
    /// due and is listed again, counted.
    #[test]
    fn an_unreadable_done_container_keeps_its_record_due() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, scratch) = started(&mut broker, "scratch unreadable done");
        std::fs::write(scratch.join(crate::command_temp::DONE_CONTAINER), b"").unwrap();
        for _ in 0..2 {
            let report = run_retirement(&mut broker);
            assert_eq!(report.scratch.listed, 1, "{report:#?}");
            assert_eq!(report.scratch.listing_unknown, 1, "{report:#?}");
            assert_eq!(report.scratch.listing_due, 1, "{report:#?}");
        }
    }

    /// A cursor written before these fields existed starts a full listing.
    #[test]
    fn a_cursor_from_an_older_broker_starts_a_full_listing() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, _) = started(&mut broker, "scratch old cursor");
        broker
            .store_ref()
            .meta_set(
                super::SESSION_SCRATCH_CURSOR_KEY,
                r#"{"classify":"x","closed":"y"}"#,
            )
            .unwrap();
        let report = run_retirement(&mut broker);
        assert!(report.scratch.full_listing, "{report:#?}");
        assert_eq!(report.scratch.listed, 1, "{report:#?}");
    }

    #[test]
    fn a_full_listing_is_due_hourly_or_when_the_clock_went_back() {
        let hour = super::SCRATCH_FULL_LISTING_INTERVAL_MS;
        assert!(super::full_listing_due(None, 0));
        assert!(!super::full_listing_due(Some(1_000), 1_000 + hour - 1));
        assert!(super::full_listing_due(Some(1_000), 1_000 + hour));
        assert!(super::full_listing_due(Some(1_000), 999));
    }

    /// A lap owes its share of the records by how far into its spread it
    /// is, minus what it reached, and never less than the minimum; past the
    /// spread it owes the rest, and a clock that went back owes the minimum.
    #[test]
    fn a_lap_owes_its_paced_share_and_at_least_the_minimum() {
        let spread = super::SCRATCH_LAP_SPREAD_MS;
        let min = super::SCRATCH_LAP_MIN_PER_PASS;
        assert_eq!(super::lap_quota(600, 0, 0), min);
        assert_eq!(super::lap_quota(600, 0, spread / 10), 60);
        assert_eq!(super::lap_quota(600, 50, spread / 10), min.max(10));
        assert_eq!(super::lap_quota(600, 100, spread / 2), 200);
        assert_eq!(super::lap_quota(600, 590, spread * 3), min.max(10));
        assert_eq!(super::lap_quota(600, 0, -5), min);
        assert_eq!(
            super::lap_quota(3, 0, 0),
            min,
            "a small lap goes round at once"
        );
    }

    /// A lap starts when one is due and none is in progress; an unfinished
    /// lap goes on past the interval instead of starting over.
    #[test]
    fn an_unfinished_lap_goes_on_instead_of_starting_over() {
        let hour = super::SCRATCH_FULL_LISTING_INTERVAL_MS;
        let mut cursor = super::ScratchRetireCursor {
            full_listing_started_ms: Some(1_000),
            ..super::ScratchRetireCursor::default()
        };
        assert!(!super::lap_starts(&cursor, 1_000 + hour - 1));
        assert!(super::lap_starts(&cursor, 1_000 + hour));
        cursor.lap_open = true;
        cursor.lap_after = Some("k".into());
        assert!(!super::lap_starts(&cursor, 1_000 + 5 * hour));
        assert!(super::lap_starts(&super::ScratchRetireCursor::default(), 0));
    }

    /// Restores the lap's per-pass minimum when dropped.
    struct LapMinimum;

    impl LapMinimum {
        fn set(min: usize) -> Self {
            super::LAP_MIN_PER_PASS_FOR_TEST.with(|cell| cell.set(Some(min)));
            Self
        }
    }

    impl Drop for LapMinimum {
        fn drop(&mut self) {
            super::LAP_MIN_PER_PASS_FOR_TEST.with(|cell| cell.set(None));
        }
    }

    /// The full listing lap is spread over passes: each pass lists its
    /// share (here one record) after where the lap stopped, a marker
    /// without its signal is found when the lap reaches its record, and once
    /// the lap went round a pass lists nothing until the next one is due.
    #[test]
    fn the_full_listing_lap_is_spread_over_passes() {
        let (_owner, _storage, mut broker) = fixture();
        let sessions = sessions_in_record_order(&mut broker, 3, "scratch paced lap");
        let run = finished_run(&broker, &sessions[2]);
        let scratch = broker.session_scratch_dir(sessions[2].id).unwrap();
        let pool = scratch.parent().unwrap().parent().unwrap().to_path_buf();
        let entry = scratch.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            crate::session_scratch::clear_finished_signals(&pool, &[entry]),
            1
        );
        let _min = LapMinimum::set(1);

        let report = run_retirement(&mut broker);
        assert!(report.scratch.full_listing, "{report:#?}");
        assert_eq!(
            (report.scratch.listed, report.scratch.lap_listed),
            (1, 1),
            "{report:#?}"
        );
        assert_eq!(report.scratch.lap_remaining, 2, "{report:#?}");
        assert!(!report.scratch.classify_incomplete, "{report:#?}");
        assert!(!report.scratch.more_remaining, "pacing is not a backlog");

        let report = run_retirement(&mut broker);
        assert!(!report.scratch.full_listing, "the lap goes on: {report:#?}");
        assert_eq!(report.scratch.lap_listed, 1, "{report:#?}");
        assert_eq!(report.scratch.lap_remaining, 1, "{report:#?}");
        assert!(run.is_dir(), "not reached yet");

        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.lap_listed, 1, "{report:#?}");
        assert_eq!(report.scratch.lap_remaining, 0, "{report:#?}");
        assert_eq!(report.scratch.command_temps_retired, 1, "{report:#?}");
        assert!(!run.exists());

        // Listed once more as due (its listing showed a run), then idle.
        let report = run_retirement(&mut broker);
        assert_eq!(
            (report.scratch.listed, report.scratch.lap_listed),
            (1, 0),
            "{report:#?}"
        );
        let report = run_retirement(&mut broker);
        assert_eq!(report.scratch.listed, 0, "{report:#?}");
        let cursor: super::ScratchRetireCursor =
            broker.meta_json(super::SESSION_SCRATCH_CURSOR_KEY);
        assert!(!cursor.lap_open, "{cursor:?}");
        assert!(cursor.listing_due.is_empty(), "{cursor:?}");
    }

    /// The probes of closed records start where the closed phase resumes,
    /// at least one per pass with no budget left: a gone directory behind
    /// the cursor is not probed before the ones after it.
    #[test]
    fn probes_start_where_the_closed_phase_resumes() {
        let (_owner, _storage, mut broker) = fixture();
        let sessions = sessions_in_record_order(&mut broker, 2, "scratch probe order");
        for session in &sessions {
            let path = broker.session_scratch_dir(session.id).unwrap();
            broker
                .close_abandoning_unpushed(session.id, "scratch fixture")
                .unwrap();
            std::fs::remove_dir(&path).unwrap();
        }
        let keys = broker
            .session_scratch_records()
            .into_keys()
            .collect::<Vec<_>>();
        broker
            .update_meta_json(
                super::SESSION_SCRATCH_CURSOR_KEY,
                |cursor: &mut super::ScratchRetireCursor| {
                    cursor.closed = Some(keys[0].clone());
                },
            )
            .unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Incomplete {
                reason: "lsof refused".into(),
                observed: Vec::new(),
            },
        ));
        let _budget = ClassifyBudget::set(Duration::ZERO);

        let report = run(&mut broker);
        assert_eq!(
            (report.scratch.probed, report.scratch.forgotten_missing),
            (1, 1),
            "{report:#?}"
        );
        let left = broker.session_scratch_records();
        assert!(left.contains_key(&keys[0]), "behind the cursor: {left:?}");
        assert!(!left.contains_key(&keys[1]), "after the cursor: {left:?}");

        let report = run(&mut broker);
        assert_eq!(report.scratch.forgotten_missing, 1, "{report:#?}");
        assert!(broker.session_scratch_records().is_empty());
    }

    /// Restores the measurement's per-pass cap when dropped.
    struct MeasuredPerPass;

    impl MeasuredPerPass {
        fn set(cap: usize) -> Self {
            super::MEASURED_PER_PASS_FOR_TEST.with(|cell| cell.set(Some(cap)));
            Self
        }
    }

    impl Drop for MeasuredPerPass {
        fn drop(&mut self) {
            super::MEASURED_PER_PASS_FOR_TEST.with(|cell| cell.set(None));
        }
    }

    /// The measurement goes round over passes, resuming after the last
    /// record it measured; the ledger shows the lap in progress as partial
    /// until it went round, then the complete lap; a pass before the next
    /// lap is due walks nothing; once due, a new lap starts.
    #[test]
    fn the_measurement_goes_round_over_passes_then_rests() {
        let (_owner, _storage, mut broker) = fixture();
        let sessions = sessions_in_record_order(&mut broker, 3, "scratch measured");
        let last = broker.session_scratch_dir(sessions[2].id).unwrap();
        std::fs::write(last.join("output.bin"), vec![7_u8; 256 * 1024]).unwrap();
        let _cap = MeasuredPerPass::set(1);
        let lap = |broker: &crate::Broker| -> super::MeasureLap {
            broker.meta_json(super::SESSION_SCRATCH_MEASURE_KEY)
        };

        broker.record_session_scratch_usage(0);
        let first = lap(&broker);
        assert!(first.started_ms.is_some(), "{first:?}");
        assert_eq!(first.so_far.measured, 1, "{first:?}");
        assert_eq!(first.last, None, "{first:?}");
        broker.record_session_scratch_usage(0);
        assert_eq!(lap(&broker).so_far.measured, 2);
        broker.record_session_scratch_usage(0);
        let done = lap(&broker);
        assert_eq!(done.started_ms, None, "went round: {done:?}");
        let totals = done.last.clone().unwrap();
        assert_eq!(totals.measured, 3, "{done:?}");
        assert!(totals.bytes >= 256 * 1024, "{done:?}");
        assert_eq!(totals.largest_session_id, Some(sessions[2].id));
        assert!(!totals.partial, "{done:?}");

        broker.record_session_scratch_usage(0);
        assert_eq!(lap(&broker), done, "not due: nothing walked or written");

        broker
            .update_meta_json(
                super::SESSION_SCRATCH_MEASURE_KEY,
                |stored: &mut super::MeasureLap| {
                    stored.last_completed_ms =
                        Some(crate::clock::epoch_ms() - super::SCRATCH_MEASURE_INTERVAL_MS - 1);
                },
            )
            .unwrap();
        broker.record_session_scratch_usage(0);
        let again = lap(&broker);
        assert!(again.started_ms.is_some(), "a new lap: {again:?}");
        assert_eq!(again.so_far.measured, 1, "{again:?}");
        assert_eq!(again.last, done.last, "the complete lap is still shown");
    }

    #[test]
    fn a_measurement_is_due_between_laps_only_after_the_interval() {
        let interval = super::SCRATCH_MEASURE_INTERVAL_MS;
        let rested = super::MeasureLap {
            last_completed_ms: Some(1_000),
            ..super::MeasureLap::default()
        };
        assert!(super::measure_due(&super::MeasureLap::default(), 0));
        assert!(!super::measure_due(&rested, 1_000 + interval - 1));
        assert!(super::measure_due(&rested, 1_000 + interval));
        assert!(super::measure_due(&rested, 999), "the clock went back");
        let running = super::MeasureLap {
            started_ms: Some(1_000),
            ..rested
        };
        assert!(super::measure_due(&running, 1_001), "a lap in progress");
    }

    /// Every directory kept in a pass has its keep recorded exactly once
    /// for that pass: one attempt per pass, whatever else the pass did.
    #[test]
    fn keeps_are_recorded_once_per_pass() {
        let (_owner, _storage, mut broker) = fixture();
        let paths = (0..2)
            .map(|index| {
                let (session, path) = started(&mut broker, &format!("scratch kept {index}"));
                broker
                    .close_abandoning_unpushed(session.id, "scratch fixture")
                    .unwrap();
                path
            })
            .collect::<Vec<_>>();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(
                paths
                    .iter()
                    .map(|path| crate::reclaim::OpenFileUse {
                        pid: std::process::id(),
                        command: "cargo".into(),
                        descriptor: "cwd".into(),
                        file_type: Some("DIR".into()),
                        path: std::fs::canonicalize(path).unwrap(),
                    })
                    .collect(),
            ),
        ));

        for pass in 1..=2_u32 {
            let report = run(&mut broker);
            assert_eq!(
                report.scratch.kept.get("process_using_scratch"),
                Some(&2),
                "{report:#?}"
            );
            let records = broker.session_scratch_records();
            assert_eq!(records.len(), 2);
            for record in records.values() {
                assert_eq!(record.keep.as_deref(), Some("process_using_scratch"));
                assert_eq!(record.attempts, pass, "{record:?}");
            }
        }
        nobody_using();
        assert!(paths.iter().all(|path| path.is_dir()));
    }

    /// A scratch directory whose pool root is not there (a volume that is
    /// not mounted) is kept and counted, never forgotten as gone.
    #[test]
    fn an_unmounted_pool_keeps_its_records() {
        let (owner, _storage, mut broker) = fixture();
        let (session, _path) = started(&mut broker, "scratch unmounted");
        broker
            .close_abandoning_unpushed(session.id, "scratch fixture")
            .unwrap();
        let absent = absent_record(owner.path(), session.id, Volume::Away);
        broker
            .update_meta_json(
                super::SESSION_SCRATCH_RECORDS_KEY,
                |records: &mut crate::session_scratch::ScratchRecords| {
                    records.insert(absent.key(), absent.clone());
                },
            )
            .unwrap();

        let report = run(&mut broker);

        assert_eq!(
            report.scratch.kept.get("pool_unavailable"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(report.scratch.forgotten_missing, 0, "{report:#?}");
        let records = broker.session_scratch_records();
        let kept = records.get(&absent.key()).expect("the record stays");
        assert_eq!(kept.keep.as_deref(), Some("pool_unavailable"));
        assert_eq!(kept.attempts, 1);
    }

    /// Opening a directory on a recorded path: only `ENOENT`, `ELOOP` and
    /// `ENOTDIR` judge the path; anything else (out of descriptors) is a
    /// failed call, counted by cause and systemic.
    #[test]
    fn open_errors_other_than_missing_or_not_a_directory_are_failures() {
        use crate::session_scratch::{MoveStep, Refusal, open_refusal};
        let refusal = |errno| open_refusal(&std::io::Error::from_raw_os_error(errno));
        assert_eq!(refusal(libc::ENOENT), Refusal::Missing);
        assert_eq!(refusal(libc::ELOOP), Refusal::NotARealDirectory);
        assert_eq!(refusal(libc::ENOTDIR), Refusal::NotARealDirectory);
        let Refusal::Failed(failure) = refusal(libc::EMFILE) else {
            panic!("EMFILE is a failure, not a refusal");
        };
        assert_eq!(failure.step, MoveStep::Open);
        assert_eq!(failure.key(), "open.too_many_open_files");
        assert!(failure.systemic());
        assert!(matches!(refusal(libc::EACCES), Refusal::Failed(_)));
    }

    /// When the run's open-file observation failed, nothing is judged: no
    /// sweep of every record as `process_use_unknown`, no record rewritten,
    /// the cursors left alone.
    #[test]
    fn a_failed_observation_judges_nothing() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, path) = started(&mut broker, "scratch no observation");
        broker
            .close_abandoning_unpushed(session.id, "scratch fixture")
            .unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Incomplete {
                reason: "lsof refused".into(),
                observed: Vec::new(),
            },
        ));

        let report = run(&mut broker);

        assert!(report.scratch.process_use_unknown, "{report:#?}");
        assert_eq!(report.scratch.examined, 0, "{report:#?}");
        assert!(report.scratch.kept.is_empty(), "{report:#?}");
        assert!(path.is_dir());
        let record = broker
            .session_scratch_records()
            .into_values()
            .next()
            .unwrap();
        assert_eq!(record.keep, None, "no record rewritten");
        nobody_using();
    }

    #[test]
    fn a_closed_session_gets_no_new_scratch_directory() {
        let (_owner, _storage, mut broker) = fixture();
        let session = broker.start_worktree("scratch closed", None).unwrap();
        broker
            .close_abandoning_unpushed(session.id, "scratch fixture")
            .unwrap();
        let scratch = broker.ensure_session_scratch(session.id);
        assert_eq!(scratch.path, None);
        assert!(broker.session_scratch_records().is_empty());
    }
}
