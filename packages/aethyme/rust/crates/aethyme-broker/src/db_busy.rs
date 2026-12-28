//! One lock-wait policy for every broker-database connection.
//!
//! The broker database is shared by every agent process on a repository:
//! short CLI commands, `broker advanced exec` wrappers that live for hours,
//! GC workers and watchers. Connections used to wait at most 5 s for another
//! writer (SQLite's `busy_timeout`), and on the busiest repository 63 commands
//! failed with `database is locked` in six hours, with nothing in their
//! metric lines to say how long they had waited or who held the lock.
//!
//! This module gives every connection the same policy:
//!
//! - a busy handler that retries with jittered exponential backoff for up to
//!   [`BUSY_WAIT_BUDGET`] (normal contention clears well inside it);
//! - writable connections start every `transaction()` with `BEGIN
//!   IMMEDIATE`, so a transaction that reads before it writes cannot fail at
//!   once with `SQLITE_BUSY_SNAPSHOT`, which SQLite never retries;
//! - a holder record (`<database>.writer`: pid, process start, command,
//!   since) written as soon as a connection holds the write lock (after
//!   `BEGIN IMMEDIATE`, or at the first changed row of an implicit write) and
//!   removed once the lock is released (the commit itself is disk work done
//!   under the lock) or the connection closes, so a timed-out waiter and
//!   `broker status` can name the writer;
//! - a throttled background process holds the lock at an ordinary disk
//!   priority ([`lock_priority`]);
//! - telemetry: `broker_db_busy_wait` (time slept waiting, one occurrence per
//!   retry), `broker_db_busy_retry` and `broker_db_busy_failure` counters, and
//!   the `broker_db_busy_wait_by_holder` attachment keyed by the holder's
//!   command name (never a path or an id), and `broker_db_write_hold`, how
//!   long this command held the write lock.

use rusqlite::{Connection, TransactionBehavior, ffi};
use std::cell::{Cell, RefCell};
use std::os::raw::{c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod backoff;
mod busy_errors;
mod handler_install;
mod holder_files;
mod holder_hooks;
mod holder_identity;
mod holder_liveness;
mod holder_parsing;
mod holder_reports;
mod holder_state;
mod lock_priority;
mod process_command;
mod writer_holder;

#[cfg(test)]
use backoff::backoff;
use backoff::busy_wait;
#[cfg(test)]
use busy_errors::is_busy;
pub(crate) use busy_errors::with_busy_context;
pub(crate) use handler_install::configure_writer;
pub(crate) use handler_install::install_handler;
use holder_files::MAX_HOLDER_RECORD_BYTES;
use holder_files::remove_own_record;
#[cfg(test)]
use holder_files::remove_temporary_leftovers;
use holder_files::sweep_temporary_records;
use holder_files::write_holder;
use holder_hooks::install_holder_hooks;
pub(crate) use holder_identity::holder_path;
use holder_identity::own_start;
use holder_liveness::holder_process_matches;
use holder_parsing::parse_holder;
use holder_parsing::read_holder_bytes;
pub(crate) use holder_reports::LongHeldWriteLock;
pub(crate) use holder_reports::long_held_write_lock;
use holder_reports::read_live_holder;
#[cfg(test)]
pub(crate) use holder_reports::recorded_holder;
use holder_reports::remove_record_file;
use holder_state::HolderState;
use process_command::process_command;
use process_command::sanitize_label;
pub(crate) use process_command::set_process_command;

/// Longest a statement waits for another connection's lock before failing.
/// Long enough to absorb ordinary contention between many agents, short
/// enough that a wedged holder surfaces as a named error instead of a hang.
pub(crate) const BUSY_WAIT_BUDGET: Duration = Duration::from_secs(30);

/// First retry delay; doubles per retry up to [`MAX_BACKOFF`].
const FIRST_BACKOFF: Duration = Duration::from_millis(2);

const MAX_BACKOFF: Duration = Duration::from_millis(250);

/// Suffix of the holder record beside the database (`broker.db.writer`).
pub(crate) const HOLDER_SUFFIX: &str = ".writer";

/// The longest command label kept in a holder record.
const MAX_COMMAND_LABEL: usize = 96;

thread_local! {
    /// When the current locking event started waiting.
    static WAIT_STARTED: Cell<Option<Instant>> = const { Cell::new(None) };
    /// The holder's command name read when the current wait started.
    static WAIT_HOLDER: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The last wait on this thread that ran out of budget, until the error
    /// it caused is converted (or a new wait starts).
    static LAST_FAILURE: RefCell<Option<BusyFailure>> = const { RefCell::new(None) };
    static JITTER_STATE: Cell<u64> = const { Cell::new(0) };
    #[cfg(test)]
    static TEST_BUDGET: Cell<Option<Duration>> = const { Cell::new(None) };
}

/// The command this process runs, as its metric surface (`gc.__trash-catchup`).
static PROCESS_COMMAND: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// One busy-handler context per database path, kept for the process's life
/// so SQLite may hold a plain pointer to it.
static BUSY_TARGETS: OnceLock<Mutex<Vec<&'static BusyTarget>>> = OnceLock::new();

/// What a connection's busy handler knows about its database.
struct BusyTarget {
    db_path: PathBuf,
    holder_path: Option<PathBuf>,
}

/// SQLite constants used here (stable since 3.14 and 3.34).
const TRACE_STMT: c_uint = 0x01;

const TRACE_PROFILE: c_uint = 0x02;

const TXN_WRITE: c_int = 2;

/// A failure older than this is not attached to an error: it belongs to an
/// earlier statement whose error was handled some other way.
const FAILURE_FRESHNESS: Duration = Duration::from_secs(1);

/// A wait that ran out of budget, as the error message reports it.
#[derive(Clone, Debug)]
pub(crate) struct BusyFailure {
    pub(crate) waited: Duration,
    pub(crate) holder: Option<WriterHolder>,
    at: Instant,
}

/// Who holds (or last took) the database write lock.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct WriterHolder {
    pub(crate) pid: u32,
    /// The holder's process start token (`gates::process_start_time`), so a
    /// record left by a crashed process is not mistaken for a later process
    /// that reused its pid. `None` where the platform cannot say.
    #[serde(default)]
    pub(crate) start: Option<u64>,
    /// The holder's command surface (`gc.__trash-catchup`), or `unknown`.
    pub(crate) command: String,
    pub(crate) since_ms: i64,
}

/// Run `f` with a shorter wait budget on this thread (tests only).
#[cfg(test)]
pub(crate) fn with_test_budget<T>(budget: Duration, f: impl FnOnce() -> T) -> T {
    let previous = TEST_BUDGET.with(|slot| slot.replace(Some(budget)));
    let result = f();
    TEST_BUDGET.with(|slot| slot.set(previous));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database(dir: &tempfile::TempDir) -> PathBuf {
        let path = dir.path().join("broker.db");
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "journal_mode", "wal").unwrap();
        conn.execute_batch("CREATE TABLE t (x INTEGER)").unwrap();
        path
    }

    fn writer(path: &Path) -> Connection {
        let mut conn = Connection::open(path).unwrap();
        configure_writer(&mut conn, path).unwrap();
        conn
    }

    #[test]
    fn a_waiter_outlasts_a_short_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let holder = Connection::open(&path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            holder.execute_batch("COMMIT").unwrap();
        });
        let conn = writer(&path);
        conn.execute("INSERT INTO t VALUES (1)", []).unwrap();
        release.join().unwrap();
    }

    #[test]
    fn a_timed_out_wait_names_the_recorded_holder() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        set_process_command(Some("gc.__trash-catchup".into()));
        let holder = writer(&path);
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        holder.execute("INSERT INTO t VALUES (1)", []).unwrap();
        let record = recorded_holder(&path).expect("holder recorded once it holds the lock");
        assert_eq!(record.pid, std::process::id());
        assert_eq!(record.command, "gc.__trash-catchup");

        let waiter = writer(&path);
        let error = with_test_budget(Duration::from_millis(150), || {
            waiter.execute("INSERT INTO t VALUES (2)", []).unwrap_err()
        });
        let message = crate::BrokerError::from(error).to_string();
        assert!(message.contains("database is locked"), "{message}");
        assert!(
            message.contains(&format!(
                "database write lock held by pid {} (`aethyme broker gc __trash-catchup`)",
                std::process::id()
            )),
            "{message}"
        );
        assert!(message.contains("after waiting 0 s"), "{message}");

        holder.execute_batch("COMMIT").unwrap();
        assert!(
            !holder_path(&path).unwrap().exists(),
            "commit removes the holder record"
        );
    }

    #[test]
    fn rollback_and_close_remove_the_holder_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let record = holder_path(&path).unwrap();
        let conn = writer(&path);
        conn.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (1);")
            .unwrap();
        assert!(record.exists());
        conn.execute_batch("ROLLBACK").unwrap();
        assert!(!record.exists());

        conn.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (1);")
            .unwrap();
        assert!(record.exists());
        drop(conn);
        assert!(
            !record.exists(),
            "closing mid-transaction removes the record"
        );
    }

    #[test]
    fn writer_transactions_begin_immediate_so_read_then_write_waits() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let mut conn = writer(&path);
        let other = writer(&path);
        // A deferred transaction that read before another connection
        // committed would fail its first write with SQLITE_BUSY_SNAPSHOT,
        // which no busy handler retries.
        let tx = conn.transaction().unwrap();
        let _: i64 = tx
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .unwrap();
        let blocked = with_test_budget(Duration::from_millis(100), || {
            other.execute("INSERT INTO t VALUES (9)", []).unwrap_err()
        });
        assert!(
            is_busy(&blocked),
            "the immediate transaction holds the lock"
        );
        tx.execute("INSERT INTO t VALUES (1)", []).unwrap();
        tx.commit().unwrap();
    }

    #[test]
    fn a_dead_holder_record_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let stale = WriterHolder {
            pid: i32::MAX as u32,
            start: None,
            command: "gc".into(),
            since_ms: 1,
        };
        write_holder(&holder_path(&path).unwrap(), &stale).unwrap();
        assert_eq!(recorded_holder(&path), None);
    }

    #[test]
    fn status_reports_only_a_long_held_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let record = holder_path(&path).unwrap();
        let mut holder = WriterHolder {
            pid: std::process::id(),
            start: own_start(),
            command: "gc.__continue-artifacts".into(),
            since_ms: crate::clock::epoch_ms(),
        };
        write_holder(&record, &holder).unwrap();
        assert!(
            long_held_write_lock(&path).is_none(),
            "a fresh hold is traffic"
        );
        holder.since_ms -= 42_000;
        write_holder(&record, &holder).unwrap();
        let lock = long_held_write_lock(&path).unwrap();
        assert_eq!(lock.command, "gc.__continue-artifacts");
        assert!(lock.held_ms >= 42_000);
        assert!(
            lock.message
                .contains("(`aethyme broker gc __continue-artifacts`) for 42 s"),
            "{}",
            lock.message
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_holder_path_is_replaced_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let record = holder_path(&path).unwrap();
        let target = dir.path().join("victim");
        std::fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, &record).unwrap();
        assert_eq!(
            recorded_holder(&path),
            None,
            "a symlinked record is not read"
        );

        let conn = writer(&path);
        conn.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (1);")
            .unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
        let metadata = std::fs::symlink_metadata(&record).unwrap();
        assert!(metadata.file_type().is_file(), "the link was replaced");
        assert_eq!(
            recorded_holder(&path).map(|holder| holder.pid),
            Some(std::process::id())
        );
        conn.execute_batch("COMMIT").unwrap();
        assert!(!record.exists());
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    }

    #[test]
    fn a_record_with_escape_sequences_or_control_characters_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let record = holder_path(&path).unwrap();
        // JSON escapes: ESC sequences and a newline decode into the field.
        for command in [
            r"\u001b[31mgc\u001b[0m",
            r"gc\nforged line",
            "../../etc",
            "",
        ] {
            let json = format!(
                "{{\"pid\":{},\"command\":\"{command}\",\"since_ms\":1}}",
                std::process::id()
            );
            let _ = std::fs::remove_file(&record);
            std::fs::write(&record, json).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            assert_eq!(recorded_holder(&path), None, "{command:?}");
        }
        let oversized = format!(
            "{{\"pid\":{},\"command\":\"gc\",\"since_ms\":1,\"pad\":\"{}\"}}",
            std::process::id(),
            "x".repeat(8192)
        );
        std::fs::write(&record, oversized).unwrap();
        assert_eq!(
            recorded_holder(&path),
            None,
            "an oversized record is rejected"
        );
    }

    #[test]
    fn a_failed_wait_is_reported_once_and_only_while_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let holder = Connection::open(&path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let waiter = writer(&path);
        let quick = Connection::open(&path).unwrap();
        quick.busy_timeout(Duration::ZERO).unwrap();
        let wait = || {
            with_test_budget(Duration::from_millis(80), || {
                waiter.execute("INSERT INTO t VALUES (1)", []).unwrap_err()
            })
        };
        let quick_message = || {
            crate::BrokerError::from(quick.execute("INSERT INTO t VALUES (2)", []).unwrap_err())
                .to_string()
        };

        let first = crate::BrokerError::from(wait()).to_string();
        assert!(first.contains("after waiting 0 s"), "{first}");
        let later = quick_message();
        assert!(later.contains("database is locked"), "{later}");
        assert!(!later.contains("after waiting"), "consumed once: {later}");

        // A failure no error claimed goes stale instead of being reported
        // by an unrelated later error.
        drop(wait());
        std::thread::sleep(FAILURE_FRESHNESS + Duration::from_millis(100));
        let stale = quick_message();
        assert!(!stale.contains("after waiting"), "{stale}");
        holder.execute_batch("COMMIT").unwrap();
    }

    #[test]
    fn a_wait_names_only_its_own_databases_holder() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let recorded = database(&first);
        let unrecorded = database(&second);
        let recorded_writer = writer(&recorded);
        recorded_writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(recorded_holder(&recorded).is_some());
        let plain = Connection::open(&unrecorded).unwrap();
        plain.execute_batch("BEGIN IMMEDIATE").unwrap();

        let waiter = writer(&unrecorded);
        let error = with_test_budget(Duration::from_millis(80), || {
            waiter.execute("INSERT INTO t VALUES (1)", []).unwrap_err()
        });
        let message = crate::BrokerError::from(error).to_string();
        assert!(message.contains("was not recorded"), "{message}");
        assert!(!message.contains("held by pid"), "{message}");
        plain.execute_batch("COMMIT").unwrap();
        recorded_writer.execute_batch("COMMIT").unwrap();
    }

    #[test]
    fn a_record_whose_process_start_differs_is_a_reused_pid() {
        let Some(start) = own_start() else {
            return; // the platform cannot tell process start times apart
        };
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let record = holder_path(&path).unwrap();
        let mut holder = WriterHolder {
            pid: std::process::id(),
            start: Some(start + 1),
            command: "gc".into(),
            since_ms: crate::clock::epoch_ms(),
        };
        write_holder(&record, &holder).unwrap();
        assert_eq!(recorded_holder(&path), None);
        holder.start = Some(start);
        write_holder(&record, &holder).unwrap();
        assert_eq!(recorded_holder(&path), Some(holder));
    }

    #[test]
    fn the_record_is_written_when_the_write_lock_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let record = holder_path(&path).unwrap();
        let mut conn = writer(&path);

        // A deferred read takes no write lock and records nothing.
        conn.execute_batch("BEGIN DEFERRED").unwrap();
        let _: i64 = conn
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .unwrap();
        assert!(!record.exists());
        conn.execute_batch("COMMIT").unwrap();

        // An immediate transaction that only reads (or computes) before it
        // writes is recorded from BEGIN on.
        let tx = conn.transaction().unwrap();
        assert!(record.exists(), "recorded at BEGIN IMMEDIATE");
        let _: i64 = tx
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            recorded_holder(&path).map(|holder| holder.pid),
            Some(std::process::id())
        );
        tx.commit().unwrap();
        assert!(!record.exists());
    }

    #[test]
    fn old_temporary_records_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(&dir);
        let record = holder_path(&path).unwrap();
        let old = dir.path().join("broker.db.writer.1.0.tmp");
        let fresh = dir.path().join("broker.db.writer.2.0.tmp");
        let unrelated = dir.path().join("other.1.0.tmp");
        for file in [&old, &fresh, &unrelated] {
            std::fs::write(file, b"{}").unwrap();
        }
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(120);
        for file in [&old, &unrelated] {
            std::fs::File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        }
        remove_temporary_leftovers(&record, "broker.db.writer");
        assert!(!old.exists(), "a leftover older than a minute is removed");
        assert!(fresh.exists(), "a writer may still be renaming a fresh one");
        assert!(unrelated.exists(), "only this record's leftovers");
    }

    #[test]
    fn labels_keep_only_command_characters() {
        assert_eq!(sanitize_label("gc.__trash-catchup"), "gc.__trash-catchup");
        assert_eq!(sanitize_label("../x y/z"), "..xyz");
        assert_eq!(sanitize_label(""), "unknown");
    }

    #[test]
    fn backoff_is_bounded_and_grows() {
        assert!(backoff(0) <= Duration::from_millis(3));
        assert!(backoff(30) <= MAX_BACKOFF * 3 / 2);
        assert!(backoff(30) >= MAX_BACKOFF / 2);
    }
}
