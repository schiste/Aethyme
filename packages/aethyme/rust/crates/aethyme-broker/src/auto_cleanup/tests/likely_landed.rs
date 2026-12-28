//! The likely-landed queue, and when the session lane rests.

use super::*;

/// The busiest repository's landed lane: the oldest-first cursor sat on
/// sessions that will never land while younger sessions with a merged
/// pull request were never reached. A likely-landed session now closes
/// in the first pass even while a lap over older sessions is in
/// progress, and the older sessions' unchangeable declines are
/// remembered instead of re-proved every lap.
#[cfg(unix)]
#[test]
fn a_likely_landed_session_behind_never_landing_older_ones_closes_first() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    git(&root, &["remote", "set-head", "origin", "main"]);
    let mut older = Vec::new();
    for index in 0..5 {
        let (session, _) = landed_lane_session(&mut broker, &format!("never lands {index}"), None);
        quiet_with_gone_holder(&mut broker, &session, 30);
        older.push(session);
    }
    let (landed, _) = landed_lane_session(
        &mut broker,
        "landed behind older sessions",
        Some(aethyme_testkit::MergeStyle::MergeCommit),
    );
    record_merged_pull_request(&mut broker, landed.id, 21);
    quiet_with_gone_holder(&mut broker, &landed, 30);
    // A fixed-high-water lap over the older sessions is in progress: the
    // cursor alone would not reach the landed session in this pass.
    let lap = SessionRetirementCursor {
        version: SESSION_RETIREMENT_CURSOR_VERSION,
        after_session_id: 0,
        high_water_session_id: older.last().unwrap().id,
    };
    broker
        .store()
        .meta_set(
            SESSION_RETIREMENT_CURSOR_KEY,
            &serde_json::to_string(&lap).unwrap(),
        )
        .unwrap();

    let report = broker.auto_cleanup_now(None).unwrap().unwrap();
    assert_ne!(
        broker.store().session(landed.id).unwrap().cleanup_state,
        SessionCleanupState::Open,
        "{report:#?}"
    );
    assert!(report.landed_sessions_closed >= 1, "{report:#?}");
    for session in &older {
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Open,
            "an unlanded session stays open"
        );
    }
    let memo: std::collections::BTreeMap<i64, (String, String)> = serde_json::from_str(
        &broker
            .store()
            .meta_get(LANDED_DECLINE_MEMO_KEY)
            .unwrap()
            .expect("unchangeable declines are remembered"),
    )
    .unwrap();
    for session in &older {
        assert_eq!(
            memo.get(&session.id).map(|(_, code)| code.as_str()),
            Some("no_landing_evidence"),
            "{memo:?}"
        );
    }
}

/// The likely-landed queue reports its own per-session time, by outcome,
/// and the spans of its selection steps, apart from the oldest-first lap.
#[cfg(unix)]
#[test]
fn the_likely_landed_queue_attributes_its_time_by_outcome() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    git(&root, &["remote", "set-head", "origin", "main"]);
    let (landed, _) = landed_lane_session(
        &mut broker,
        "landed and attributed",
        Some(aethyme_testkit::MergeStyle::MergeCommit),
    );
    record_merged_pull_request(&mut broker, landed.id, 22);
    quiet_with_gone_holder(&mut broker, &landed, 30);
    let recorder = crate::phase_telemetry::Recorder::default();
    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.auto_cleanup_now(None).unwrap().unwrap()
    };
    assert!(report.landed_sessions_closed >= 1, "{report:#?}");
    let (_, counts) = recorder.totals();
    for name in [
        "landed_likely_session",
        "landed_likely_candidate_reads",
        "landed_likely_selection",
        "landed_likely_process_table_prime",
        "landed_likely_memo_key",
    ] {
        assert!(
            counts.get(name).is_some_and(|count| *count >= 1),
            "{name}: {counts:?}"
        );
    }
    let attachments = recorder.attachments();
    let by_outcome = attachments
        .get("landed_likely_session_by_outcome")
        .expect("per-outcome attribution");
    assert_eq!(by_outcome["closed"]["count"], 1, "{by_outcome}");
}

/// A session whose guarded command never reported its outcome stays open
/// and is reported, without a judgement of its own; once the receipt is
/// settled the same queue closes it.
#[cfg(unix)]
#[test]
fn the_likely_landed_queue_skips_an_unknown_command_outcome() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    git(&root, &["remote", "set-head", "origin", "main"]);
    let (landed, _) = landed_lane_session(
        &mut broker,
        "landed with an unknown outcome",
        Some(aethyme_testkit::MergeStyle::MergeCommit),
    );
    record_merged_pull_request(&mut broker, landed.id, 23);
    let receipt = broker
        .store()
        .begin_guarded_exec_receipt(landed.id)
        .unwrap();
    let settle = |broker: &mut crate::Broker, phase: &str, outcome: &str| {
        broker
            .store()
            .connection()
            .execute(
                "UPDATE guarded_exec_receipts SET phase = ?2, command_outcome = ?3
                     WHERE receipt_id = ?1",
                rusqlite::params![receipt, phase, outcome],
            )
            .unwrap();
    };
    settle(&mut broker, "outcome_unknown", "unknown");
    quiet_with_gone_holder(&mut broker, &landed, 30);
    let recorder = crate::phase_telemetry::Recorder::default();
    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.auto_cleanup_now(None).unwrap().unwrap()
    };
    assert_eq!(report.landed_sessions_closed, 0, "{report:#?}");
    let (_, counts) = recorder.totals();
    assert!(counts.contains_key("landed_likely_skipped_unknown_outcome"));
    assert!(!counts.contains_key("landed_likely_examined"), "{counts:?}");
    assert_eq!(
        broker.store().session(landed.id).unwrap().cleanup_state,
        SessionCleanupState::Open
    );

    // Once a restart ended the command and the checkout is parked clean,
    // the queue judges the session and closes it.
    let (lost, _) = landed_lane_session(
        &mut broker,
        "landed with an outcome lost to a restart",
        Some(aethyme_testkit::MergeStyle::MergeCommit),
    );
    record_merged_pull_request(&mut broker, lost.id, 24);
    let lost_receipt = broker.store().begin_guarded_exec_receipt(lost.id).unwrap();
    broker
        .store()
        .connection()
        .execute(
            "UPDATE guarded_exec_receipts SET phase = 'outcome_unknown',
                 created_at_ms = 1, updated_at_ms = 1 WHERE receipt_id = ?1",
            [&lost_receipt],
        )
        .unwrap();
    quiet_with_gone_holder(&mut broker, &lost, 30);
    broker.park_for_test(lost.id);
    crate::host_boot::set_boot_time_ms_for_tests(Some(now_ms() - 3_600_000));
    let report = broker.auto_cleanup_now(None).unwrap().unwrap();
    crate::host_boot::set_boot_time_ms_for_tests(None);
    assert_eq!(report.landed_sessions_closed, 1, "{report:#?}");
    assert_eq!(
        broker.store().session(landed.id).unwrap().cleanup_state,
        SessionCleanupState::Open
    );

    settle(&mut broker, "completed", "succeeded");
    quiet_with_gone_holder(&mut broker, &landed, 30);
    let report = broker.auto_cleanup_now(None).unwrap().unwrap();
    assert!(report.landed_sessions_closed >= 1, "{report:#?}");
}

/// The worker's checkout loop asks the session lane once, not on every
/// pass: after a whole round it rests and repeats what that round put
/// off, while a foreground pass still runs it. A round that was cut short
/// does not rest it, and the lane runs again once the rest is over.
#[cfg(unix)]
#[test]
fn a_whole_round_rests_the_session_lane_of_the_worker_only() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    // No work of its own, so only its running command keeps it open.
    let session = broker.start_worktree("command running", None).unwrap();
    let receipt = broker
        .store()
        .begin_guarded_exec_receipt(session.id)
        .unwrap();
    broker
        .store()
        .connection()
        .execute(
            "UPDATE guarded_exec_receipts SET phase = 'outcome_unknown'
                 WHERE receipt_id = ?1",
            [&receipt],
        )
        .unwrap();
    // A task lease: without one an abandoned session closes unasked.
    let holder = crate::session_holder::AgentProcess {
        pid: i64::MAX,
        started: "Mon Jan 1 00:00:00 2024".into(),
        command: "fixture-agent".into(),
    };
    broker
        .store()
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session.id),
            Some(&crate::events::session_holder_task_lease_bound_payload(
                &holder, "fixture", None,
            )),
        )
        .unwrap();
    age_session_activity(&mut broker, &session, 24 * 30);
    // Whether the lane ran, and the report of the pass.
    let pass = |broker: &mut crate::Broker, worker: bool| {
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let report = if worker {
            broker.auto_remove_disposable_checkouts_in_worker(None)
        } else {
            broker.auto_remove_disposable_checkouts(None)
        }
        .unwrap();
        let ran = recorder
            .totals()
            .1
            .contains_key("auto_cleanup_retirement_lane");
        (ran, report)
    };

    // An expired deadline judges nothing, so the lane is asked again.
    broker
        .auto_remove_disposable_checkouts_in_worker(Some(Instant::now()))
        .unwrap();
    assert!(broker.session_lane_rest(now_ms()).is_none());

    let (ran, judged) = pass(&mut broker, true);
    assert!(ran);
    let put_off = |report: &AutoCleanupReport| {
        report.retirement_deferred_reasons.iter().any(|reason| {
            matches!(
                reason,
                SessionRetirementDeferredReason::OperationActive { session_id }
                    if *session_id == session.id
            )
        })
    };
    assert!(put_off(&judged), "{judged:#?}");
    let (ran, resting) = pass(&mut broker, true);
    assert!(!ran, "the worker rests");
    assert!(resting.deferred > 0, "the cleanup request stays pending");
    assert!(put_off(&resting), "status keeps the reason: {resting:#?}");
    assert!(
        pass(&mut broker, false).0,
        "a foreground pass does not rest"
    );

    let mut rest = broker.session_lane_rest(now_ms()).unwrap();
    let now = now_ms();
    for (until_ms, rests) in [
        (now - 1, false),
        // Further away than one rest: written under another clock.
        (now + 2 * SESSION_LANE_REST_MS, false),
        (now + SESSION_LANE_REST_MS / 2, true),
    ] {
        rest.until_ms = until_ms;
        broker
            .store()
            .meta_set(
                SESSION_LANE_REST_KEY,
                &serde_json::to_string(&rest).unwrap(),
            )
            .unwrap();
        assert_eq!(!pass(&mut broker, true).0, rests, "{until_ms}");
    }
}

/// A round is whole only when every session was judged: a session put
/// off by its own evidence was, one the pass had no time for was not.
#[test]
fn only_a_round_that_judged_every_session_is_whole() {
    let whole = || SessionRetirementSummary {
        cursor: Some(SessionRetirementCursorPosition {
            after_session_id: 9,
            high_water_session_id: 9,
        }),
        ..SessionRetirementSummary::default()
    };
    assert!(whole().ended_whole_round());
    let with = |reason| SessionRetirementSummary {
        deferred: 1,
        reasons: vec![reason],
        ..whole()
    };
    assert!(
        with(SessionRetirementDeferredReason::OperationActive { session_id: 3 })
            .ended_whole_round()
    );
    assert!(
        !with(SessionRetirementDeferredReason::DeadlineExceeded {
            after_session_id: 3
        })
        .ended_whole_round()
    );
    let cut = SessionRetirementSummary {
        cut_short: true,
        ..whole()
    };
    assert!(!cut.ended_whole_round());
    assert!(!SessionRetirementSummary::default().ended_whole_round());
}

/// The retirement cursor resumes where the last pass stopped instead of
/// restarting from the oldest session, and the report says where it is.
#[cfg(unix)]
#[test]
fn landed_lane_resumes_from_the_retirement_cursor() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let mut sessions = Vec::new();
    for label in [
        "first never landed",
        "second never landed",
        "third never landed",
    ] {
        let (session, _) = landed_lane_session(&mut broker, label, None);
        quiet_with_gone_holder(&mut broker, &session, 30);
        sessions.push(session.id);
    }
    let high_water = broker.store().open_session_max_id().unwrap();
    // A previous pass stopped after the first session of this lap.
    let cursor = SessionRetirementCursor {
        version: SESSION_RETIREMENT_CURSOR_VERSION,
        after_session_id: sessions[0],
        high_water_session_id: high_water,
    };
    broker
        .store()
        .meta_set(
            SESSION_RETIREMENT_CURSOR_KEY,
            &serde_json::to_string(&cursor).unwrap(),
        )
        .unwrap();

    let resumed = broker.auto_cleanup_now(None).unwrap().unwrap();
    assert_eq!(
        resumed.landed_sessions_examined, 2,
        "the pass judges only the sessions after the cursor: {resumed:#?}"
    );
    assert_eq!(
        resumed.retirement_cursor,
        Some(SessionRetirementCursorPosition {
            after_session_id: high_water,
            high_water_session_id: high_water,
        })
    );

    let next_lap = broker.auto_cleanup_now(None).unwrap().unwrap();
    // The new lap starts again from the oldest session. The two
    // `no_landing_evidence` declines the last pass proved are remembered
    // (same head, tip and evidence), so only the first session is
    // proved; all three are still counted under their decline.
    assert_eq!(
        next_lap.landed_sessions_examined, 1,
        "a finished lap starts the next one from the oldest session: {next_lap:#?}"
    );
    assert_eq!(
        next_lap.landed_sessions_declined.get("no_landing_evidence"),
        Some(&3)
    );
}
