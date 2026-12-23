use crate::gate_log_retention::tests::{DAY, log, open_broker, register};

fn clean(broker: &crate::Broker, session: i64, closed_days_ago: i64) {
    let closed_at = crate::clock::epoch_ms() - closed_days_ago * 86_400_000;
    broker
        .store_ref()
        .connection()
        .execute(
            "UPDATE sessions SET cleanup_state = 'cleaned', status = 'cleaned', closed_at = ?2
             WHERE id = ?1",
            [session, closed_at],
        )
        .unwrap();
}

#[test]
fn only_idle_locks_of_long_cleaned_sessions_are_removed() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let ids: Vec<i64> = ["agent/old", "agent/recent", "agent/open"]
        .iter()
        .map(|branch| register(&mut broker, &root, branch))
        .collect();
    clean(&broker, ids[0], 5);
    clean(&broker, ids[1], 0);
    let run = crate::file_lock::repository_run_directory(&root).unwrap();
    let old = DAY * 3;
    let lock = |prefix: &str, id: i64| log(&run, &format!("{prefix}{id}.lock"), old, "");
    let gone = super::LOCK_PREFIXES[..3]
        .iter()
        .map(|prefix| lock(prefix, ids[0]))
        .collect::<Vec<_>>();
    let held = lock("checkout-retirement-", ids[0]);
    let kept = [
        lock("session-operation-", ids[1]),
        lock("session-operation-", ids[2]),
        lock("session-operation-", 999_999),
        log(&run, "session-operation-x.lock", old, ""),
        log(&run, "gate-verdict-001.lock", old, ""),
    ];
    let file = std::fs::File::options().write(true).open(&held).unwrap();
    file.lock().unwrap();

    let pass = broker.run_session_run_files_lane().expect("due");

    assert!(gone.iter().all(|path| !path.exists()), "{pass:?}");
    assert!(held.exists(), "a held lock stays");
    assert!(kept.iter().all(|path| path.exists()), "{pass:?}");
    assert_eq!((pass.locks.removed, pass.locks.in_use), (3, 1));
    assert_eq!(pass.locks.kept, 3);
    assert!(broker.run_session_run_files_lane().is_none(), "hourly");
}

#[test]
fn old_review_logs_go_a_bounded_number_per_pass() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let logs = root.join(".aethyme/logs");
    std::fs::create_dir_all(&logs).unwrap();
    for number in 1..=3 {
        log(
            &logs,
            &format!("review-on-push-pr{number}.log"),
            DAY * 8,
            "x",
        );
    }
    let young = log(&logs, "review-on-push-pr4.log", DAY * 6, "x");
    let other = log(&logs, "command-metrics.jsonl", DAY * 30, "x");

    let first = broker.run_session_run_files_lane_with(2).expect("due");
    let second = broker
        .run_session_run_files_lane_with(2)
        .expect("a stopped pass continues at once");

    assert_eq!(
        (first.review_logs.removed, first.review_logs.stopped),
        (2, true)
    );
    assert_eq!(
        (second.review_logs.removed, second.review_logs.stopped),
        (1, false)
    );
    assert!(young.exists() && other.exists());
}
