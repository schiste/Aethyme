//! Closing sessions nobody works in any more.

use super::*;

/// A not-due time is at most one window ahead, however far in the
/// future the checkout's Git metadata is dated.
#[test]
fn a_not_due_time_is_clamped_to_one_window() {
    let window = 72 * 3_600_000;
    assert_eq!(clamp_not_due(1_000 + 5, 1_000, window), 1_005);
    assert_eq!(clamp_not_due(i64::MAX, 1_000, window), 1_000 + window);
    assert_eq!(clamp_not_due(5_000, 1_000, -1), 1_000);
}

#[test]
fn unknown_session_retirement_cursor_version_resets_scheduling_state() {
    let cursor = decode_session_retirement_cursor(Some(
        r#"{"version":9,"after_session_id":7,"high_water_session_id":12}"#,
    ));
    assert_eq!(cursor, SessionRetirementCursor::default());

    let checkpoint = SessionRetirementCursor {
        version: SESSION_RETIREMENT_CURSOR_VERSION,
        after_session_id: 7,
        high_water_session_id: 12,
    };
    let encoded = serde_json::to_string(&checkpoint).unwrap();
    assert_eq!(decode_session_retirement_cursor(Some(&encoded)), checkpoint);
}

#[test]
fn session_retirement_report_fields_are_optional_for_legacy_json() {
    let legacy = r#"{"enabled":true,"config_error":null,"evaluated_at_ms":1,"removed":[],"kept":[],"deferred":0}"#;
    let report: AutoCleanupReport = serde_json::from_str(legacy).unwrap();
    assert_eq!(report.sessions_retired, 0);
    assert!(report.retirement_deferred_reasons.is_empty());
    let serialized = serde_json::to_value(report).unwrap();
    assert!(serialized.get("sessions_retired").is_none());
    assert!(serialized.get("retirement_deferred_reasons").is_none());
}

#[cfg(unix)]
#[test]
fn open_session_pages_advance_by_id_without_materializing_the_inventory() {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Auto cleanup test"]);
    git(
        &root,
        &["config", "user.email", "auto-cleanup@example.invalid"],
    );
    git(&root, &["commit", "--allow-empty", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let first = broker.start_worktree("retirement page one", None).unwrap();
    let second = broker.start_worktree("retirement page two", None).unwrap();
    let third = broker
        .start_worktree("retirement page three", None)
        .unwrap();
    let high_water = broker.store().open_session_max_id().unwrap();

    let first_page = broker.store().open_session_page(0, high_water, 1).unwrap();
    assert_eq!(first_page.len(), 1);
    assert_eq!(first_page[0].id, first.id);
    let second_page = broker
        .store()
        .open_session_page(first_page[0].id, high_water, 1)
        .unwrap();
    assert_eq!(second_page.len(), 1);
    assert_eq!(second_page[0].id, second.id);
    let tail = broker
        .store()
        .open_session_page(second_page[0].id, high_water, 128)
        .unwrap();
    assert_eq!(
        tail.iter().map(|session| session.id).collect::<Vec<_>>(),
        vec![third.id]
    );
    assert!(
        broker
            .store()
            .open_session_page(third.id, high_water, 1)
            .unwrap()
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn automatic_retirement_closes_old_unbound_sessions_after_the_existing_window() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    age_open_session(&mut broker, &session);

    let summary = broker.retire_abandoned_sessions(None).unwrap();
    assert_eq!(summary.retired, 1);
    assert_eq!(summary.deferred, 0);
    assert_eq!(
        broker.store().session(session.id).unwrap().cleanup_state,
        SessionCleanupState::Closed
    );
}

#[cfg(unix)]
#[test]
fn busy_retirement_only_skips_an_uncached_open_file_listing() {
    use crate::broker::AbandonedSessionCloseOutcome::{DatabaseBusy, OperationEvidenceUnavailable};

    let (_owner, _storage, mut broker, session) = retirement_fixture();
    age_open_session(&mut broker, &session);
    let writer = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    let mut table = crate::session_holder::RecordedHolderProcessTable::default();
    table.install_process_table_for_test(crate::session_holder::ProcessTable::parse(""));
    crate::session_holder::queue_process_use_snapshots_for_tests(
        vec![crate::reclaim::OpenFileSnapshot::Incomplete {
            reason: "injected observation failure".into(),
            observed: Vec::new(),
        }],
        false,
    );
    let mut attempt = || {
        broker
            .try_close_abandoned_session(
                session.id,
                now_ms(),
                72 * 3_600_000,
                &mut table,
                true,
                None,
            )
            .unwrap()
    };
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(attempt(), DatabaseBusy);
    writer.execute_batch("ROLLBACK").unwrap();
    // The next pass must still consult the unused observation and keep
    // the session when it cannot prove the checkout is idle.
    assert_eq!(attempt(), OperationEvidenceUnavailable);
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(
        attempt(),
        OperationEvidenceUnavailable,
        "reuse the cached observation"
    );
    assert_eq!(
        broker.store().session(session.id).unwrap().cleanup_state,
        SessionCleanupState::Open
    );
}

#[cfg(unix)]
#[test]
fn automatic_retirement_defers_a_busy_database_writer_without_waiting() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    age_open_session(&mut broker, &session);
    let writer = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let mut process_table = crate::session_holder::RecordedHolderProcessTable::default();
    // The pass's process listing is taken before this bound is measured:
    // it is about not waiting on the writer, not about `ps`.
    process_table.install_process_table_for_test(crate::session_holder::ProcessTable::parse(""));

    let started = Instant::now();
    let outcome = broker
        .try_close_abandoned_session(
            session.id,
            now_ms(),
            72 * 3_600_000,
            &mut process_table,
            true,
            None,
        )
        .unwrap();
    assert_eq!(
        outcome,
        crate::broker::AbandonedSessionCloseOutcome::DatabaseBusy
    );
    // The attempt reads the session's work class with Git (and checks
    // its checkout) before it reaches the database write, which takes a
    // few hundred milliseconds on a loaded runner; waiting on the writer
    // would take the store's busy timeout (ten seconds). The bound sits
    // between the two.
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "a competing database writer defers retirement without delaying maintenance"
    );
    assert_eq!(
        broker.store().session(session.id).unwrap().cleanup_state,
        SessionCleanupState::Open
    );
}

#[cfg(unix)]
#[test]
fn busy_retirement_skips_checkout_planning_and_keeps_its_cursor() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    age_open_session(&mut broker, &session);
    let holder = crate::session_holder::AgentProcess {
        pid: i64::MAX,
        started: "Mon Oct 26 08:42:41 2026".into(),
        command: "/opt/codex app-server --listen local".into(),
    };
    broker
        .store()
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session.id),
            Some(&crate::events::session_holder_bound_payload(
                &holder,
                "registered",
                None,
            )),
        )
        .unwrap();
    broker
        .store()
        .claim_lease(session.id, "busy-retirement.rs", None)
        .unwrap();
    let cursor = SessionRetirementCursor {
        version: SESSION_RETIREMENT_CURSOR_VERSION,
        after_session_id: 0,
        high_water_session_id: session.id,
    };
    let raw_cursor = serde_json::to_string(&cursor).unwrap();
    broker
        .store()
        .meta_set(SESSION_RETIREMENT_CURSOR_KEY, &raw_cursor)
        .unwrap();

    let writer = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let started = Instant::now();
    let report = broker.auto_remove_disposable_checkouts(None).unwrap();

    assert!(
        started.elapsed()
            < crate::session_holder::PROCESS_TABLE_TIMEOUT + Duration::from_millis(250),
        "a busy retirement pass may take one process snapshot but does not wait on the writer"
    );
    assert_eq!(report.deferred, 1);
    assert!(matches!(
        report.retirement_deferred_reasons.as_slice(),
        [SessionRetirementDeferredReason::DatabaseBusy { session_id }]
            if *session_id == session.id
    ));
    assert_eq!(
        broker
            .store()
            .meta_get(SESSION_RETIREMENT_CURSOR_KEY)
            .unwrap(),
        Some(raw_cursor)
    );
    assert_eq!(
        broker.store().session(session.id).unwrap().cleanup_state,
        SessionCleanupState::Open
    );
}

#[cfg(unix)]
#[test]
fn busy_first_retirement_pass_defers_without_creating_its_cursor() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    age_open_session(&mut broker, &session);
    let writer = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let started = Instant::now();

    let report = broker.auto_remove_disposable_checkouts(None).unwrap();

    assert!(
        started.elapsed() < Duration::from_secs(1),
        "first-run cursor creation must defer instead of waiting on a writer"
    );
    assert_eq!(report.deferred, 1);
    assert!(matches!(
        report.retirement_deferred_reasons.as_slice(),
        [SessionRetirementDeferredReason::CursorBusy]
    ));
    assert_eq!(
        broker
            .store()
            .meta_get(SESSION_RETIREMENT_CURSOR_KEY)
            .unwrap(),
        None,
        "failed initialization leaves the durable cursor unchanged"
    );
    assert_eq!(
        broker.store().session(session.id).unwrap().cleanup_state,
        SessionCleanupState::Open
    );
}

#[cfg(unix)]
#[test]
fn automatic_retirement_keeps_a_session_with_unreadable_holder_evidence_open() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    age_open_session(&mut broker, &session);
    broker
        .store()
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session.id),
            Some("not-json"),
        )
        .unwrap();

    let summary = broker.retire_abandoned_sessions(None).unwrap();
    assert_eq!(summary.retired, 0);
    assert_eq!(summary.deferred, 1);
    assert!(matches!(
        summary.reasons.as_slice(),
        [SessionRetirementDeferredReason::HolderLivenessUnavailable { session_id }]
            if *session_id == session.id
    ));
    assert_eq!(
        broker.store().session(session.id).unwrap().cleanup_state,
        SessionCleanupState::Open
    );
}

#[cfg(unix)]
#[test]
fn invalid_retention_policy_defers_session_retirement_explicitly() {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Auto cleanup test"]);
    git(
        &root,
        &["config", "user.email", "auto-cleanup@example.invalid"],
    );
    git(&root, &["commit", "--allow-empty", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 'invalid'\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();

    let report = broker.auto_remove_disposable_checkouts(None).unwrap();
    assert_eq!(report.sessions_retired, 0);
    assert_eq!(report.deferred, 1);
    assert!(matches!(
        report.retirement_deferred_reasons.as_slice(),
        [SessionRetirementDeferredReason::RetentionPolicyUnavailable { .. }]
    ));
}
