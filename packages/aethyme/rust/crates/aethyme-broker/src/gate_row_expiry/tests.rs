use super::*;
use crate::gate_log_retention::tests::{DAY, gate_dir, log, open_broker, register};
use std::path::Path;
use std::time::Duration;

fn close(broker: &crate::Broker, session: i64) {
    broker
        .store_ref()
        .connection()
        .execute(
            "UPDATE sessions SET cleanup_state = 'closed' WHERE id = ?1",
            [session],
        )
        .unwrap();
}

/// Insert a row of gate `gate` on tree `tree` that is `age_days` old and
/// names `log_path`; returns its id.
fn row(
    broker: &crate::Broker,
    gate: &str,
    tree: &str,
    log_path: Option<&Path>,
    session: Option<i64>,
    age_days: i64,
) -> i64 {
    let created_at = crate::clock::epoch_ms() - age_days * 86_400_000;
    let conn = broker.store_ref().connection();
    conn.execute(
        "INSERT INTO gate_results (gate_name, tree_hash, definition_hash, status,
                                   log_path, session_id, created_at)
         VALUES (?1, ?2, 'd', 'pass', ?3, ?4, ?5)",
        rusqlite::params![
            gate,
            tree,
            log_path.map(|path| path.to_string_lossy().into_owned()),
            session,
            created_at
        ],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn exists(broker: &crate::Broker, id: i64) -> bool {
    broker
        .store_ref()
        .connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM gate_results WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )
        .unwrap()
}

fn run(broker: &mut crate::Broker) -> GateRowPass {
    broker.run_gate_row_expiry_lane().expect("due")
}

#[test]
fn an_aged_row_of_a_closed_session_goes_with_its_log() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let closed = register(&mut broker, &root, "agent/closed");
    close(&broker, closed);
    let dir = gate_dir(&root);
    let aged_log = log(&dir, "aged.fail-1.log", 40 * DAY, "12345");
    let id = row(&broker, "g", "t1", Some(&aged_log), Some(closed), 40);
    let sessionless_log = log(&dir, "sessionless.log", 40 * DAY, "ab");
    let sessionless = row(&broker, "g", "t2", Some(&sessionless_log), None, 40);
    let no_log = row(&broker, "g", "t3", None, Some(closed), 40);

    let pass = run(&mut broker);

    assert!(!exists(&broker, id), "the aged row must go");
    assert!(!aged_log.exists(), "its log must go with it");
    assert!(
        !exists(&broker, sessionless),
        "a missing session is not open"
    );
    assert!(!sessionless_log.exists());
    assert!(!exists(&broker, no_log));
    assert_eq!(
        (pass.expired, pass.logs_removed, pass.bytes_removed),
        (3, 2, 7),
        "{pass:?}"
    );
    assert!(!pass.capped);
    assert!(
        broker
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .unwrap()
            .is_some()
    );
    assert_eq!(broker.run_gate_row_expiry_lane(), None, "not due again");
}

#[test]
fn an_aged_row_of_an_open_session_stays_with_its_log() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let open = register(&mut broker, &root, "agent/open");
    let dir = gate_dir(&root);
    let kept_log = log(&dir, "open.log", 40 * DAY, "o");
    let id = row(&broker, "g", "t1", Some(&kept_log), Some(open), 40);

    let pass = run(&mut broker);

    assert!(exists(&broker, id), "an open session's row stays");
    assert!(kept_log.exists());
    assert_eq!((pass.expired, pass.kept_open_session), (0, 1), "{pass:?}");
}

#[test]
fn a_young_row_stays_with_its_log() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let closed = register(&mut broker, &root, "agent/closed");
    close(&broker, closed);
    let dir = gate_dir(&root);
    let young_log = log(&dir, "young.log", 5 * DAY, "y");
    let id = row(&broker, "g", "t1", Some(&young_log), Some(closed), 5);

    let pass = run(&mut broker);

    assert!(exists(&broker, id), "a row inside the 30 days stays");
    assert!(young_log.exists());
    assert_eq!((pass.examined, pass.expired, pass.rows_aged), (0, 0, 0));
}

#[test]
fn an_unreadable_database_removes_nothing() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let dir = gate_dir(&root);
    let aged_log = log(&dir, "aged.log", 40 * DAY, "a");
    row(&broker, "g", "t1", Some(&aged_log), None, 40);
    broker
        .store_ref()
        .connection()
        .execute("ALTER TABLE sessions RENAME TO sessions_gone", [])
        .unwrap();

    let pass = run(&mut broker);

    assert!(aged_log.exists(), "unreadable rows remove nothing");
    assert_eq!((pass.expired, pass.logs_removed), (0, 0));
    assert_eq!(pass.rows_unreadable, 1, "{pass:?}");
    assert_eq!(
        broker.store_ref().meta_get(LAST_PASS_KEY).unwrap(),
        None,
        "the pass stays due"
    );
}

#[test]
fn a_pass_expires_at_most_the_cap_and_the_next_one_continues() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let dir = gate_dir(&root);
    let mut logs = Vec::new();
    for index in 0..5 {
        let path = log(&dir, &format!("l{index}.log"), 40 * DAY, "x");
        row(&broker, "g", &format!("t{index}"), Some(&path), None, 40);
        logs.push(path);
    }
    let limits = Limits {
        expire: 2,
        ..Limits::DEFAULT
    };

    let pass = broker.run_gate_row_expiry_lane_with(limits, None).unwrap();

    assert_eq!((pass.expired, pass.logs_removed), (2, 2), "{pass:?}");
    assert!(pass.capped);
    assert_eq!(logs.iter().filter(|path| path.exists()).count(), 3);
    assert_eq!(broker.store_ref().meta_get(LAST_PASS_KEY).unwrap(), None);
    // The oldest ids went first.
    let finished = run(&mut broker);
    assert_eq!(finished.expired, 3);
    assert!(logs.iter().all(|path| !path.exists()));
}

#[test]
fn a_log_outside_the_directory_or_a_link_is_never_unlinked() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let outside = tempfile::tempdir().unwrap();
    let dir = gate_dir(&root);
    let outside_log = log(outside.path(), "elsewhere.log", 40 * DAY, "e");
    let target = log(outside.path(), "target.log", 40 * DAY, "t");
    let link = dir.join("link.log");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let outside_row = row(&broker, "g", "t1", Some(&outside_log), None, 40);
    let link_row = row(&broker, "g", "t2", Some(&link), None, 40);
    let good_log = log(&dir, "good.log", 40 * DAY, "g");
    let good_row = row(&broker, "g", "t3", Some(&good_log), None, 40);

    let pass = run(&mut broker);

    assert!(outside_log.exists(), "a file outside the directory stays");
    assert!(target.exists(), "a link is never followed");
    assert!(
        std::fs::symlink_metadata(&link).is_ok(),
        "a link is never unlinked"
    );
    assert!(exists(&broker, outside_row) && exists(&broker, link_row));
    assert!(!exists(&broker, good_row) && !good_log.exists());
    assert_eq!((pass.kept_unsafe_log, pass.expired), (2, 1), "{pass:?}");
}

#[test]
fn a_log_another_row_still_names_stays() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let dir = gate_dir(&root);
    let shared = log(&dir, "shared.log", 40 * DAY, "s");
    let first = row(&broker, "g", "t1", Some(&shared), None, 40);
    let second = row(&broker, "g", "t2", Some(&shared), None, 40);
    // The cap leaves the second row for the next pass.
    let limits = Limits {
        expire: 1,
        ..Limits::DEFAULT
    };

    let pass = broker.run_gate_row_expiry_lane_with(limits, None).unwrap();

    assert!(!exists(&broker, first));
    assert!(exists(&broker, second));
    assert!(shared.exists(), "a log a remaining row names stays");
    assert_eq!((pass.expired, pass.log_still_named), (1, 1), "{pass:?}");

    run(&mut broker);
    assert!(!exists(&broker, second));
    assert!(!shared.exists(), "the last row's expiry takes the log");
}

#[test]
fn a_clearing_marker_stays_while_an_older_row_of_its_tree_remains() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let outside = tempfile::tempdir().unwrap();
    let dir = gate_dir(&root);
    // The older row stays because its log is a link, which is never unlinked.
    let target = log(outside.path(), "target.log", 50 * DAY, "o");
    let link = dir.join("older.log");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let older = row(&broker, "g", "t1", Some(&link), None, 50);
    let marker = row(&broker, "g", "t1", None, None, 40);
    broker
        .store_ref()
        .connection()
        .execute(
            "UPDATE gate_results SET cleared_at = 1, cleared_reason = 'r' WHERE id = ?1",
            [marker],
        )
        .unwrap();

    let pass = run(&mut broker);

    assert!(exists(&broker, older), "the unsafe-log row stays");
    assert!(
        exists(&broker, marker),
        "the marker that keeps the older row out of the cache stays"
    );
    assert_eq!((pass.expired, pass.kept_clear_marker), (0, 1), "{pass:?}");
}

#[test]
fn a_log_modified_recently_stays_when_its_expired_row_goes() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let dir = gate_dir(&root);
    // A re-run of the same gate and tree is writing this file right now.
    let fresh = log(&dir, "rerun.log", Duration::from_secs(5), "writing");
    let id = row(&broker, "g", "t1", Some(&fresh), None, 40);

    let pass = run(&mut broker);

    assert!(!exists(&broker, id), "the expired row goes");
    assert!(fresh.exists(), "a log modified just now stays");
    assert_eq!(
        (
            pass.expired,
            pass.logs_removed,
            pass.kept_log_recently_modified
        ),
        (1, 0, 1),
        "{pass:?}"
    );
}

#[test]
fn rows_kept_for_an_unsafe_log_do_not_fill_the_window_for_good() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let outside = tempfile::tempdir().unwrap();
    let dir = gate_dir(&root);
    for index in 0..3 {
        let target = log(outside.path(), &format!("t{index}.log"), 40 * DAY, "t");
        let link = dir.join(format!("link{index}.log"));
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        row(&broker, "g", &format!("u{index}"), Some(&link), None, 40);
    }
    let good_log = log(&dir, "good.log", 40 * DAY, "g");
    let good = row(&broker, "g", "tgood", Some(&good_log), None, 40);
    let limits = Limits {
        examine: 2,
        ..Limits::DEFAULT
    };

    let first = broker.run_gate_row_expiry_lane_with(limits, None).unwrap();
    assert!(first.capped && exists(&broker, good), "{first:?}");
    let second = broker.run_gate_row_expiry_lane_with(limits, None).unwrap();

    assert!(
        !exists(&broker, good),
        "the pass moved on past the unsafe rows: {first:?} {second:?}"
    );
    assert!(!good_log.exists());
    // Reaching the end wraps the cursor to the start.
    let third = broker.run_gate_row_expiry_lane_with(limits, None).unwrap();
    assert_eq!(third.cursor_to, 0, "{third:?}");
}
