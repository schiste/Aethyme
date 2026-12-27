//! What a `submit prepare` is doing while it waits for, or holds, a
//! repository's shared preparation cache.
//!
//! Recovery of an unfinished rotation, the budget inventory and a rotation's
//! drain all run under the host-wide cache lease before any repository
//! command starts, and until 2026-11-14 they printed nothing. Measured in the
//! busiest repository, a drain that unlinked about 141,000 entries held the
//! lease for up to six minutes in silence while every other session's
//! prepare waited, and nobody could tell progress from a hang. This module
//! makes that work observable from one place:
//!
//! - a stderr line when an announced operation starts and then at a fixed
//!   interval while it runs (operation, items done of total, bytes, elapsed);
//! - a small JSON record beside the host resource database, rewritten at the
//!   same interval, which `submit prepare status` and a waiting prepare read
//!   to say what the holder is doing (and what a waiter waits on);
//! - one summary per operation for the prepare report and its command metric.
//!
//! The work reports through thread-local calls, like phase telemetry, so the
//! recovery and inventory code need no extra parameters, and every call is
//! free when no reporter is installed. The record is observational only: it
//! is never recovery or admission authority, and a missing, stale or
//! malformed record reads as "nothing reported". A record left behind by a
//! killed prepare is swept once it is stale, and a rerun of the same session
//! overwrites it.

use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

#[path = "preparation_cache_activity/guard.rs"]
mod guard;
#[path = "preparation_cache_activity/install.rs"]
mod install;
#[path = "preparation_cache_activity/operation_end.rs"]
mod operation_end;
#[path = "preparation_cache_activity/operation_text.rs"]
mod operation_text;
#[path = "preparation_cache_activity/phases.rs"]
mod phases;
#[path = "preparation_cache_activity/progress.rs"]
mod progress;
#[path = "preparation_cache_activity/progress_lines.rs"]
mod progress_lines;
#[path = "preparation_cache_activity/records.rs"]
mod records;
#[path = "preparation_cache_activity/reporter.rs"]
mod reporter;
#[path = "preparation_cache_activity/stale_record_removal.rs"]
mod stale_record_removal;

pub(crate) use install::install;
#[cfg(test)]
pub(crate) use install::install_with;
use install::with_reporter;
pub(crate) use operation_end::leave;
use operation_end::now_ms;
pub(crate) use phases::announce_now;
pub(crate) use phases::enter;
pub(crate) use phases::lease_acquired;
pub(crate) use phases::set_total;
pub(crate) use progress::last_operation;
pub(crate) use progress::observe;
pub(crate) use progress::set_outcome;
pub(crate) use progress::tick;
pub(crate) use progress_lines::describe_holder;
use progress_lines::progress_line;
use records::read_record;
use records::record_name;
use records::state_directory;
use records::write_record;
pub(crate) use stale_record_removal::read_current;
#[cfg(test)]
use stale_record_removal::record_files;
use stale_record_removal::sweep_stale;

/// Directory, beside the host resource database, holding the records.
pub(crate) const DIRECTORY: &str = "preparation-cache-activity";

const SCHEMA: &str = "aethyme.preparation-cache-activity/v1";

/// How often a running operation repeats its stderr line and rewrites its
/// record.
pub(crate) const PROGRESS_INTERVAL: Duration = Duration::from_secs(15);

/// A record not rewritten for this long belongs to a holder that stopped
/// reporting (it exited, or one filesystem call is stalled); readers skip it
/// and sweeps remove it.
pub(crate) const STALE_AFTER_MS: i64 = 90_000;

const MAX_RECORD_BYTES: u64 = 16 * 1024;

/// Directory entries one read or sweep looks at. Sweeps keep the directory
/// near one record per running prepare, so this is only a runaway bound.
const MAX_SCANNED_ENTRIES: usize = 4096;

/// Fresh records one read parses, newest first.
const MAX_RECORDS: usize = 64;

/// The work a preparation does while it waits for or holds the shared cache.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreparationCacheOperation {
    /// Waiting for another preparation to release the shared cache.
    WaitingForCache,
    /// Finishing a rotation that an earlier preparation left unfinished.
    RotationRecovery,
    /// Measuring the repository's shared store against `[shared_cache] max_bytes`.
    BudgetInventory,
    /// Removing the store this preparation has just rotated away.
    RotationDrain,
    /// Running one repository-declared preparation step.
    PreparationStep,
}

/// The live record a preparation rewrites while it waits or works. Readers
/// tolerate fields they do not know: brokers of mixed versions share a host.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreparationCacheActivity {
    pub schema: String,
    /// Repository identity: the store's directory name under the cache root.
    pub repository: String,
    pub session_id: i64,
    pub holder_pid: u32,
    pub operation: PreparationCacheOperation,
    /// The step name for `preparation_step`; null otherwise.
    pub detail: Option<String>,
    pub items_done: u64,
    /// What the operation expects to process; null when unknown.
    pub items_total: Option<u64>,
    /// True when `items_total` is a lower bound (its count stopped at a limit).
    pub items_total_is_lower_bound: bool,
    /// Logical bytes observed so far, for the budget inventory.
    pub bytes_observed: Option<u64>,
    /// When the cache lease was granted; null while still waiting for it.
    pub lease_acquired_at_ms: Option<i64>,
    pub operation_started_at_ms: i64,
    pub updated_at_ms: i64,
}

/// How long one operation ran and how much it did, for the report and the
/// command metric.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PreparationCacheOperationSummary {
    pub operation: PreparationCacheOperation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub elapsed_ms: u64,
    pub items_done: u64,
    /// Logical bytes observed, for the budget inventory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_observed: Option<u64>,
    /// How the operation ended, for the budget inventory: `absent`,
    /// `within_budget`, `over_budget`, `inconclusive_time_limit` or
    /// `inconclusive_entry_limit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<&'static str>,
}

struct Open {
    record: PreparationCacheActivity,
    started: Instant,
    announce: bool,
    outcome: Option<&'static str>,
}

struct Reporter {
    directory: Option<PathBuf>,
    path: Option<PathBuf>,
    repository: String,
    session_id: i64,
    lease_acquired: Option<Instant>,
    lease_acquired_at_ms: Option<i64>,
    interval: Duration,
    next_emit: Instant,
    open: Option<Open>,
    summaries: Vec<PreparationCacheOperationSummary>,
    sink: Box<dyn FnMut(&str)>,
    wrote_record: bool,
    warned_write: bool,
}

thread_local! {
    static ACTIVE: RefCell<Option<Reporter>> = const { RefCell::new(None) };
}

/// Stops reporting when dropped: closes the open operation, removes the
/// record, sweeps stale ones and restores any reporter installed before.
pub(crate) struct ActivityGuard {
    previous: Option<Reporter>,
    restored: bool,
}

impl Drop for ActivityGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    type Lines = Rc<RefCell<Vec<String>>>;
    type Sink = Box<dyn FnMut(&str)>;

    fn capture() -> (Lines, Sink) {
        let lines = Rc::new(RefCell::new(Vec::new()));
        let sink_lines = Rc::clone(&lines);
        (
            lines,
            Box::new(move |line: &str| sink_lines.borrow_mut().push(line.to_owned())),
        )
    }

    fn age(path: &Path, by: Duration) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - by).unwrap();
    }

    #[test]
    fn an_announced_operation_prints_when_it_starts_and_at_each_interval() {
        let (lines, sink) = capture();
        let guard = install_with(None, "repo", 7, Duration::ZERO, sink);
        lease_acquired();
        enter(PreparationCacheOperation::RotationDrain, None, true);
        announce_now();
        set_total(141_558, true);
        observe(61_234, None);
        tick();
        observe(90_000, None);
        tick();
        let summaries = guard.finish();
        let lines = lines.borrow();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines[0].starts_with(
                "preparation cache: removing the rotated shared cache for 0s: 0 entries unlinked"
            ),
            "{}",
            lines[0]
        );
        assert!(
            lines[1].contains("61234 of at least 141558 entries unlinked"),
            "{}",
            lines[1]
        );
        assert!(
            lines[2].contains("90000 of at least 141558"),
            "{}",
            lines[2]
        );
        assert!(lines[2].contains("lease held"));
        assert!(lines[2].contains("the next prepare resumes"));
        assert_eq!(summaries.len(), 1);
        assert_eq!(
            summaries[0].operation,
            PreparationCacheOperation::RotationDrain
        );
        assert_eq!(summaries[0].items_done, 90_000);
    }

    #[test]
    fn ticks_before_the_interval_print_nothing_more() {
        let (lines, sink) = capture();
        let guard = install_with(None, "repo", 7, Duration::from_secs(3600), sink);
        enter(PreparationCacheOperation::BudgetInventory, None, true);
        for done in 0..1000 {
            observe(done, Some(done * 10));
            tick();
        }
        announce_now();
        drop(guard);
        let lines = lines.borrow();
        assert_eq!(lines.len(), 1, "only the announced line: {lines:?}");
        assert!(lines[0].contains("not held yet"), "{}", lines[0]);
        assert!(
            lines[0].contains("nothing has been removed"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn an_unannounced_step_keeps_the_record_without_printing() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("host-resources.sqlite3");
        let (lines, sink) = capture();
        let guard = install_with(Some(&db), "abc123", 9, Duration::ZERO, sink);
        enter(
            PreparationCacheOperation::PreparationStep,
            Some("javascript-dependencies".into()),
            false,
        );
        tick();
        assert!(lines.borrow().is_empty());
        let current = read_current(&db, Some("abc123"), Some(9), now_ms());
        assert_eq!(current.len(), 1);
        assert_eq!(
            current[0].operation,
            PreparationCacheOperation::PreparationStep
        );
        assert_eq!(
            current[0].detail.as_deref(),
            Some("javascript-dependencies")
        );
        let summaries = guard.finish();
        assert_eq!(
            summaries[0].detail.as_deref(),
            Some("javascript-dependencies")
        );
        assert!(
            read_current(&db, Some("abc123"), Some(9), now_ms()).is_empty(),
            "the record is removed when the holder is done"
        );
    }

    #[test]
    fn readers_see_only_fresh_records_of_their_repository_and_session() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("host-resources.sqlite3");
        let guard = install_with(Some(&db), "repo-a", 3, Duration::ZERO, Box::new(|_| {}));
        lease_acquired();
        enter(PreparationCacheOperation::RotationRecovery, None, true);
        observe(12, None);
        tick();
        let now = now_ms();
        assert_eq!(read_current(&db, Some("repo-a"), None, now).len(), 1);
        assert_eq!(read_current(&db, Some("repo-a"), Some(3), now).len(), 1);
        assert!(read_current(&db, Some("repo-a"), Some(4), now).is_empty());
        assert!(read_current(&db, Some("repo-b"), None, now).is_empty());
        assert!(
            read_current(&db, Some("repo-a"), None, now + STALE_AFTER_MS + 1).is_empty(),
            "a record the holder stopped rewriting is not reported"
        );
        let record = &read_current(&db, Some("repo-a"), None, now)[0];
        let line = describe_holder(record, now);
        assert!(line.contains("session 3"), "{line}");
        assert!(
            line.contains("finishing an interrupted shared-cache rotation"),
            "{line}"
        );
        assert!(line.contains("12 entries unlinked"), "{line}");
        assert!(line.contains("has held the cache"), "{line}");
        drop(guard);
    }

    #[test]
    fn leftover_records_never_hide_the_live_one_and_are_swept() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("host-resources.sqlite3");
        let directory = state_directory(&db).unwrap();
        std::fs::create_dir_all(&directory).unwrap();
        // What killed prepares leave behind: many records that sort before
        // the live one by name and were last written long ago.
        let mut dead = Vec::new();
        for session in 0..200 {
            let path = directory.join(format!("aaaa-{session}.json"));
            std::fs::write(&path, b"{}").unwrap();
            age(&path, Duration::from_secs(3600));
            dead.push(path);
        }
        let partial = directory.join(".aaaa-1.json.99.tmp");
        std::fs::write(&partial, b"{").unwrap();
        age(&partial, Duration::from_secs(3600));

        let guard = install_with(Some(&db), "zzzz", 5, Duration::ZERO, Box::new(|_| {}));
        assert!(
            dead.iter().all(|path| !path.exists()) && !partial.exists(),
            "installing a reporter sweeps stale records"
        );
        // Records that arrive later, still old, are skipped before any cap.
        for path in &dead {
            std::fs::write(path, b"{}").unwrap();
            age(path, Duration::from_secs(3600));
        }
        enter(PreparationCacheOperation::RotationDrain, None, true);
        let current = read_current(&db, Some("zzzz"), None, now_ms());
        assert_eq!(current.len(), 1, "{current:?}");
        assert_eq!(current[0].session_id, 5);
        drop(guard);
        assert!(
            dead.iter().all(|path| !path.exists()),
            "finishing sweeps stale records too"
        );
    }

    #[test]
    fn a_rerun_of_the_same_session_overwrites_its_record() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("host-resources.sqlite3");
        assert_eq!(record_name("abcdef", 4), record_name("abcdef", 4));
        let guard = install_with(Some(&db), "abcdef", 4, Duration::ZERO, Box::new(|_| {}));
        enter(PreparationCacheOperation::BudgetInventory, None, true);
        // Leave the record behind as a killed prepare would.
        std::mem::forget(guard);
        ACTIVE.with(|active| active.borrow_mut().take());
        let rerun = install_with(Some(&db), "abcdef", 4, Duration::ZERO, Box::new(|_| {}));
        enter(PreparationCacheOperation::RotationDrain, None, true);
        let files: Vec<_> = record_files(&state_directory(&db).unwrap())
            .into_iter()
            .filter(|(_, _, temporary)| !temporary)
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let current = read_current(&db, Some("abcdef"), Some(4), now_ms());
        assert_eq!(
            current[0].operation,
            PreparationCacheOperation::RotationDrain
        );
        drop(rerun);
    }

    #[test]
    fn records_from_a_newer_broker_with_extra_fields_still_read() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("host-resources.sqlite3");
        let directory = state_directory(&db).unwrap();
        std::fs::create_dir_all(&directory).unwrap();
        let mut value = serde_json::to_value(PreparationCacheActivity {
            schema: SCHEMA.into(),
            repository: "repo".into(),
            session_id: 2,
            holder_pid: 1,
            operation: PreparationCacheOperation::PreparationStep,
            detail: Some("deps".into()),
            items_done: 0,
            items_total: None,
            items_total_is_lower_bound: false,
            bytes_observed: None,
            lease_acquired_at_ms: Some(now_ms()),
            operation_started_at_ms: now_ms(),
            updated_at_ms: now_ms(),
        })
        .unwrap();
        value["added_later"] = serde_json::json!(true);
        std::fs::write(
            directory.join("repo-2.json"),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
        assert_eq!(read_current(&db, Some("repo"), Some(2), now_ms()).len(), 1);
    }

    #[test]
    fn a_failed_record_write_warns_once_and_keeps_reporting() {
        let tmp = tempfile::tempdir().unwrap();
        // The record directory is a file, so every write fails.
        let db = tmp.path().join("host-resources.sqlite3");
        std::fs::write(state_directory(&db).unwrap(), b"not a directory").unwrap();
        let (lines, sink) = capture();
        let guard = install_with(Some(&db), "repo", 1, Duration::ZERO, sink);
        enter(PreparationCacheOperation::RotationDrain, None, true);
        for _ in 0..5 {
            tick();
        }
        let warned = ACTIVE.with(|active| {
            active
                .borrow()
                .as_ref()
                .is_some_and(|reporter| reporter.warned_write && !reporter.wrote_record)
        });
        assert!(warned, "the write failure is noted once, not per tick");
        drop(guard);
        assert_eq!(lines.borrow().len(), 5, "stderr progress continues");
    }

    #[test]
    fn calls_without_a_reporter_do_nothing() {
        enter(PreparationCacheOperation::RotationDrain, None, true);
        observe(1, None);
        set_outcome("within_budget");
        tick();
        leave();
        assert_eq!(
            last_operation(PreparationCacheOperation::BudgetInventory),
            None
        );
    }

    #[test]
    fn each_operation_is_summarized_in_order_with_its_outcome() {
        let guard = install_with(None, "repo", 1, Duration::from_secs(3600), Box::new(|_| {}));
        enter(PreparationCacheOperation::WaitingForCache, None, false);
        lease_acquired();
        enter(PreparationCacheOperation::RotationRecovery, None, true);
        enter(PreparationCacheOperation::BudgetInventory, None, true);
        observe(5, Some(50));
        set_outcome("inconclusive_time_limit");
        leave();
        assert_eq!(
            last_operation(PreparationCacheOperation::BudgetInventory)
                .map(|inventory| inventory.items_done),
            Some(5)
        );
        enter(
            PreparationCacheOperation::PreparationStep,
            Some("a".into()),
            false,
        );
        let summaries = guard.finish();
        let operations: Vec<_> = summaries.iter().map(|summary| summary.operation).collect();
        assert_eq!(
            operations,
            [
                PreparationCacheOperation::WaitingForCache,
                PreparationCacheOperation::RotationRecovery,
                PreparationCacheOperation::BudgetInventory,
                PreparationCacheOperation::PreparationStep,
            ]
        );
        assert_eq!(summaries[2].items_done, 5);
        assert_eq!(summaries[2].bytes_observed, Some(50));
        assert_eq!(summaries[2].outcome, Some("inconclusive_time_limit"));
        assert!(!PreparationCacheOperation::WaitingForCache.holds_cache());
        assert!(PreparationCacheOperation::RotationDrain.holds_cache());
    }
}
