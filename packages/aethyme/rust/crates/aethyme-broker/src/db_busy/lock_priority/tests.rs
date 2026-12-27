//! A throttled writer holds the write lock at an ordinary disk priority, and
//! every hold is measured and recorded until the lock is really released.
use std::path::PathBuf;

use rusqlite::Connection;

fn writer(dir: &tempfile::TempDir) -> (PathBuf, Connection) {
    let path = dir.path().join("broker.db");
    let mut conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "journal_mode", "wal").unwrap();
    conn.execute_batch("CREATE TABLE IF NOT EXISTS t (x INTEGER)")
        .unwrap();
    super::super::configure_writer(&mut conn, &path).unwrap();
    (path, conn)
}

#[test]
fn a_released_lock_keeps_the_next_writers_record_and_reports_its_hold() {
    let dir = tempfile::tempdir().unwrap();
    let (path, conn) = writer(&dir);
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    conn.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (1);")
        .unwrap();
    // What the next writer does as soon as the commit has released the lock.
    let next = super::super::WriterHolder {
        command: "push".into(),
        ..super::super::recorded_holder(&path).unwrap()
    };
    let record = super::super::holder_path(&path).unwrap();
    super::super::write_holder(&record, &next).unwrap();
    conn.execute_batch("COMMIT").unwrap();
    assert_eq!(super::super::recorded_holder(&path), Some(next));

    // A write whose rows are not read to the end commits when it is reset.
    let _: i64 = conn
        .query_row("INSERT INTO t VALUES (2) RETURNING x", [], |row| row.get(0))
        .unwrap();
    assert!(!record.exists(), "no record outlives a released lock");
    drop(installed);
    let metrics = recorder.attachments();
    assert_eq!(metrics["broker_db_write_hold"]["ordinary"]["count"], 2);
}

/// The Linux idle class is set per thread, so this test lowers only itself.
#[cfg(target_os = "linux")]
#[test]
fn a_throttled_writer_is_raised_only_while_it_holds_the_lock() {
    use crate::gc::background_priority::{LoweredPriority, current_io_policy};
    let dir = tempfile::tempdir().unwrap();
    std::thread::spawn(move || {
        let (_path, conn) = writer(&dir);
        super::restore_after_database_lock(LoweredPriority::IDLE_THREAD);
        assert_eq!(current_io_policy(), "idle");
        for end in ["COMMIT", "ROLLBACK"] {
            conn.execute_batch("BEGIN IMMEDIATE").unwrap();
            assert_eq!(current_io_policy(), "best_effort");
            conn.execute("INSERT INTO t VALUES (1)", []).unwrap();
            assert_eq!(current_io_policy(), "best_effort");
            conn.execute_batch(end).unwrap();
            assert_eq!(current_io_policy(), "idle", "{end}");
        }
        conn.execute("INSERT INTO t VALUES (1)", []).unwrap();
        assert_eq!(current_io_policy(), "idle", "an implicit write");
        let _: i64 = conn
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .unwrap();
        assert_eq!(current_io_policy(), "idle", "a read stays throttled");
    })
    .join()
    .unwrap();
}
