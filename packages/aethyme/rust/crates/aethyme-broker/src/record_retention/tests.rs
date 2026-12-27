use crate::gate_log_retention::tests::{open_broker, register};
use rusqlite::params;

/// A session whose cleanup state is `state`.
fn session(broker: &mut crate::Broker, root: &std::path::Path, name: &str, state: &str) -> i64 {
    let id = register(broker, root, name);
    let conn = broker.store_ref().connection();
    conn.execute(
        "UPDATE sessions SET cleanup_state = ?2 WHERE id = ?1",
        params![id, state],
    )
    .unwrap();
    // Registration wrote its own events: only the test's rows count.
    conn.execute("DELETE FROM events", []).unwrap();
    id
}

#[test]
fn old_events_go_and_what_a_reader_needs_stays() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let closed = session(&mut broker, &root, "agent/closed", "cleaned");
    let open = session(&mut broker, &root, "agent/open", "open");
    let unresolved = session(&mut broker, &root, "agent/unresolved", "closed");
    let now = crate::clock::epoch_ms();
    let conn = broker.store_ref().connection();
    conn.execute(
        "INSERT INTO coordinated_operations (session_id, provider, repository, scope, effect,
             status, command_json, pid, created_at, updated_at)
         VALUES (?1, 'git', 'r', 's', 'write', 'outcome_unknown', '[]', 1, ?2, ?2)",
        params![unresolved, now],
    )
    .unwrap();
    // (kind, session, age in days, whether it stays)
    let rows = [
        ("session.finished", closed, 100, true),
        ("guard.out_of_lease_write", closed, 100, true),
        ("session.holder_bound", closed, 40, false),
        ("session.holder_bound", closed, 39, true),
        // A clock that was wrong does not end the walk.
        ("lease.released", closed, -400, true),
        ("broker.command.failed", closed, 31, false),
        ("broker.command.failed", closed, 15, true),
        ("lease.released", closed, 15, false),
        ("operation.succeeded", closed, 15, false),
        ("operation.succeeded", unresolved, 15, true),
        ("lease.released", open, 15, true),
        ("lease.overlap", closed, 15, false),
        ("lease.released", closed, 13, true),
    ];
    let mut expected = Vec::new();
    for (kind, session, age, stays) in rows {
        conn.execute(
            "INSERT INTO events (schema_version, ts, kind, session_id, payload_json)
             VALUES (1, ?1, ?2, ?3, '{}')",
            params![now - age * super::rules::DAY_MS, kind, session],
        )
        .unwrap();
        if stays {
            expected.push(conn.last_insert_rowid());
        }
    }

    // Batches and windows smaller than the table must not change the result.
    let limits = super::Limits {
        window: 2,
        batch: 1,
        ..super::DEFAULT_LIMITS
    };
    let pass = broker.run_record_retention_lane_with(limits, now).unwrap();

    let left: Vec<i64> = broker
        .store_ref()
        .connection()
        .prepare("SELECT id FROM events ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(left, expected, "{pass:?}");
    assert!(!pass.capped, "{pass:?}");
    assert!(broker.run_record_retention_lane().is_none(), "hourly");
}

#[test]
fn finished_operations_receipts_and_caches_expire_with_their_session() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let closed = session(&mut broker, &root, "agent/closed", "cleaned");
    let open = session(&mut broker, &root, "agent/open", "open");
    let now = crate::clock::epoch_ms();
    let at = |days: i64| now - days * super::rules::DAY_MS;
    let conn = broker.store_ref().connection();
    // (session, effect, status, scope, reason, age in days, whether it stays)
    let train = "publish verified integration train t1";
    let mut expected = Vec::new();
    for (session, effect, status, scope, reason, age, stays) in [
        (closed, "read", "succeeded", "s", "", 100, false),
        (closed, "write", "succeeded", "s", "", 100, false),
        (closed, "write", "outcome_unknown", "s", "", 100, true),
        (closed, "write", "succeeded", "report:abc", "", 100, true),
        (closed, "write", "succeeded", "s", train, 100, true),
        (open, "read", "succeeded", "s", "", 100, true),
        (closed, "read", "failed", "s", "", 15, false),
        (closed, "write", "failed", "s", "", 15, true),
        // The newest row of the repository is its operation generation.
        (closed, "read", "succeeded", "s", "", 15, true),
    ] {
        conn.execute(
            "INSERT INTO coordinated_operations (session_id, provider, repository, scope,
                 effect, status, authorization_reason, command_json, pid,
                 created_at, updated_at, finished_at)
             VALUES (?1, 'git', 'r', ?2, ?3, ?4, ?5, '[]', 1, ?6, ?6, ?6)",
            params![session, scope, effect, status, reason, at(age)],
        )
        .unwrap();
        if stays {
            expected.push(conn.last_insert_rowid());
        }
    }
    for (id, session, phase, outcome, age) in [
        ("a", closed, "completed", "succeeded", 15),
        ("b", closed, "completed", "unknown", 15),
        ("c", closed, "outcome_unknown", "unknown", 15),
        ("d", closed, "completed", "succeeded", 13),
        ("e", open, "completed", "succeeded", 15),
    ] {
        conn.execute(
            "INSERT INTO guarded_exec_receipts (receipt_id, session_id, phase, command_outcome,
                 ownership_audit, process_group_cleanup, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'not_run', 'unknown', ?5, ?5)",
            params![id.repeat(32), session, phase, outcome, at(age)],
        )
        .unwrap();
    }
    for key in [
        format!("pr_overlap.checked.{closed}"),
        format!("main_drift.{closed}"),
        format!("pr_overlap.checked.{open}"),
        "main_drift.1x".to_string(),
        format!("session_push.{closed}"),
    ] {
        broker.store_ref().meta_set(&key, "{}").unwrap();
    }

    let pass = broker.run_record_retention_lane().expect("due");

    let column = |sql: &str| -> Vec<String> {
        let mut statement = broker.store_ref().connection().prepare(sql).unwrap();
        let rows = statement.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    let expected: Vec<String> = expected.iter().map(i64::to_string).collect();
    assert_eq!(
        column("SELECT CAST(id AS TEXT) FROM coordinated_operations ORDER BY id"),
        expected,
        "{pass:?}"
    );
    assert_eq!(
        column("SELECT substr(receipt_id, 1, 1) FROM guarded_exec_receipts ORDER BY 1"),
        ["b", "c", "d", "e"]
    );
    let mut caches = vec![
        format!("pr_overlap.checked.{open}"),
        "main_drift.1x".to_string(),
        format!("session_push.{closed}"),
    ];
    caches.sort();
    assert_eq!(
        column(
            "SELECT key FROM meta WHERE key GLOB 'pr_overlap.*' OR key GLOB 'main_drift.*'
                 OR key GLOB 'session_push.*' ORDER BY key"
        ),
        caches
    );
}

#[test]
fn deleted_pages_leave_a_file_created_for_it_and_a_capped_pass_continues() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let closed = session(&mut broker, &root, "agent/closed", "cleaned");
    let now = crate::clock::epoch_ms();
    let conn = broker.store_ref().connection();
    conn.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
         INSERT INTO events (schema_version, ts, kind, session_id, payload_json)
         SELECT 1, ?1, 'lease.released', ?2, printf('%.*c', 4000, 'x') FROM n",
        params![now - 20 * super::rules::DAY_MS, closed],
    )
    .unwrap();
    let limits = super::Limits {
        rows_per_rule: 1_000,
        ..super::DEFAULT_LIMITS
    };

    let first = broker.run_record_retention_lane_with(limits, now).unwrap();
    assert!(first.capped);
    let deleted = first.rules["observation_events"].deleted;
    assert!((1_000..3_000).contains(&deleted), "{first:?}");
    let rest = broker
        .run_record_retention_lane_with(super::DEFAULT_LIMITS, now)
        .expect("a capped pass continues at once");

    assert!(!rest.capped, "{rest:?}");
    assert!(rest.space.incremental, "new databases can shrink in steps");
    assert!(first.space.returned_pages + rest.space.returned_pages > 0);
}
