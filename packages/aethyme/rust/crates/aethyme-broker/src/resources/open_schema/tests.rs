use std::time::Duration;

use super::*;

/// The trigger as binaries before the live-first join created it.
fn old_trigger_text() -> String {
    let old = SUPERVISED_HOLD_MIGRATION.replace(
        "FROM resource_leases l\n     CROSS JOIN resource_allocations a ON a.lease_id=l.lease_id",
        "FROM resource_allocations a\n     JOIN resource_leases l ON l.lease_id=a.lease_id",
    );
    assert_ne!(old, SUPERVISED_HOLD_MIGRATION);
    let start = old
        .find(&format!("CREATE TRIGGER {HOLD_INSERT_TRIGGER}"))
        .unwrap();
    let end = old[start..].find("\nEND;").unwrap() + 5;
    old[start..start + end].to_owned()
}

#[test]
fn a_current_database_opens_while_another_process_holds_the_write_lock() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("h.db");
    drop(HostResourceCoordinator::open(&path).unwrap());
    let writer = Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    HostResourceCoordinator::open_with_busy_timeout(&path, Duration::ZERO)
        .expect("a current schema needs no write lock");
}

#[test]
fn an_old_hold_trigger_is_replaced_once_and_still_enforces_the_limit() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("h.db");
    drop(HostResourceCoordinator::open(&path).unwrap());
    let old = Connection::open(&path).unwrap();
    old.execute_batch(&format!(
        "DROP TRIGGER {HOLD_INSERT_TRIGGER};\n{}\nPRAGMA user_version=0;",
        old_trigger_text()
    ))
    .unwrap();
    drop(old);
    let c = HostResourceCoordinator::open(&path).unwrap();
    let sql: String = c
        .conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name=?1",
            [HOLD_INSERT_TRIGGER],
            |row| row.get(0),
        )
        .unwrap();
    assert!(sql.contains("CROSS JOIN resource_allocations a"), "{sql}");
    c.conn
        .execute_batch(
            "INSERT INTO resource_leases VALUES
              ('held','r1','d','repo','w','run',101,'t','active',NULL,1,9,1,NULL),
              ('next','r2','d','repo','w','run',102,'t','active',NULL,1,9,1,NULL);
             INSERT INTO resource_allocations VALUES ('held','k','capacity','pool',4,6);
             INSERT INTO resource_supervised_capacity_holds VALUES ('held',101,1);",
        )
        .unwrap();
    let insert = |units: i64| {
        c.conn.execute(
            "INSERT INTO resource_allocations VALUES ('next','k','capacity','pool',?1,6)",
            [units],
        )
    };
    assert!(insert(3).is_err(), "4 + 3 units exceed a limit of 6");
    assert_eq!(insert(2).unwrap(), 1);
}

#[test]
fn opening_waits_out_a_lock_and_gives_up_only_at_the_deadline() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("h.db");
    drop(HostResourceCoordinator::open(&path).unwrap());
    // Force the next open to need the write lock.
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("PRAGMA user_version=0; BEGIN IMMEDIATE")
        .unwrap();
    let refused = HostResourceCoordinator::open_waiting(&path, Duration::ZERO, || Ok(()));
    assert!(refused.is_err_and(|error| error.is_busy()));
    let mut calls = 0;
    HostResourceCoordinator::open_waiting(&path, Duration::from_secs(60), || {
        calls += 1;
        writer.execute_batch("ROLLBACK")?;
        Ok(())
    })
    .expect("the lock was released within the wait");
    assert_eq!(calls, 1);
}
