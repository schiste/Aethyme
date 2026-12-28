//! The priority queue: merged pull requests, due requests and its memo.

use super::*;

/// Every judged priority group is remembered, selected and deferred ones
/// included, so it is not picked first on the next pass; a deferred one
/// comes back sooner, and a changed merged state at once.
#[test]
fn the_priority_memo_remembers_selected_kept_and_deferred_groups() {
    let now = 1_000_000;
    let mut memo = PriorityMemo::default();
    memo.remember("/selected".into(), true, PriorityOutcome::Selected, now);
    memo.remember("/kept".into(), true, PriorityOutcome::Kept, now);
    memo.remember("/deferred".into(), false, PriorityOutcome::Deferred, now);
    for path in ["/selected", "/kept"] {
        assert!(
            memo.recently_judged(path, true, now + PRIORITY_REJUDGE_MS - 1),
            "{path}"
        );
        assert!(
            !memo.recently_judged(path, true, now + PRIORITY_REJUDGE_MS),
            "{path}"
        );
    }
    assert!(memo.recently_judged("/deferred", false, now + PRIORITY_DEFER_MS - 1));
    assert!(!memo.recently_judged("/deferred", false, now + PRIORITY_DEFER_MS));
    assert!(
        !memo.recently_judged("/deferred", true, now),
        "a pull request merging since is judged at once"
    );
    memo.prune(now + PRIORITY_DEFER_MS);
    assert!(!memo.entries.contains_key("/deferred"));
    assert!(memo.entries.contains_key("/selected"));
}

/// A merged closed checkout that selection picks but apply keeps (an
/// artifact-use marker only apply checks) must not hold the removal lane:
/// the next landed checkout is still removed by the following passes.
#[cfg(unix)]
#[test]
fn a_merged_checkout_kept_at_apply_does_not_block_the_next_removal() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (blocked_session, blocked) = closed_landed_checkout(&mut broker, "kept at apply");
    let (_session, landed) = closed_landed_checkout(&mut broker, "removable next");
    record_merged_pull_request(&mut broker, blocked_session.id, 77);
    let admission = crate::file_lock::artifact_use::begin_artifact_use(
        broker.main_root(),
        &blocked,
        blocked_session.id,
        "apply-only blocker",
    )
    .unwrap();
    let crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) = admission else {
        panic!("artifact-use protocol should be available for this test");
    };
    // The marker stays after the producer handle is dropped.
    drop(producer);
    let root = broker.main_root().to_path_buf();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[worktrees]\nmax_checkouts = 1\n",
    )
    .unwrap();
    for _ in 0..3 {
        if !landed.exists() {
            break;
        }
        let _ = broker.run_capacity_removal_slice(Instant::now()).unwrap();
    }
    assert!(!landed.exists(), "the next landed checkout must be removed");
    assert!(blocked.exists(), "the marked checkout stays");
    let memo = PriorityMemo::decode(
        broker
            .store()
            .meta_get(PRIORITY_MEMO_KEY)
            .unwrap()
            .as_deref(),
    );
    let key = std::fs::canonicalize(&blocked).unwrap();
    let entry = memo
        .entries
        .get(key.to_string_lossy().as_ref())
        .expect("the selected priority group is remembered");
    assert_eq!(entry.outcome, "selected");
    assert_eq!(entry.apply_code.as_deref(), Some("artifact_use"));
}

#[cfg(unix)]
#[test]
fn priority_groups_order_merged_pull_requests_then_due_requests() {
    let (_owner, _storage, mut broker, sessions) = closed_priority_fixture(3);
    let (plain, due, merged) = (&sessions[0], &sessions[1], &sessions[2]);
    record_merged_pull_request(&mut broker, merged.id, 41);
    let insert_request = |session_id: i64, not_before_ms: i64| {
        broker
            .store_ref()
            .connection()
            .execute(
                "INSERT INTO closed_checkout_cleanup_requests (
                         session_id, requested_at_ms, not_before_ms, last_progress_at_ms
                     ) VALUES (?1, 1, ?2, 1)",
                rusqlite::params![session_id, not_before_ms],
            )
            .unwrap();
    };
    insert_request(due.id, 1);
    insert_request(plain.id, i64::MAX);
    let order = broker
        .store()
        .cleanup_cohort_priority_groups(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            now_ms(),
            i64::MAX,
            16,
        )
        .unwrap()
        .into_iter()
        .map(|(_, first_session_id, merged)| (first_session_id, merged))
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        vec![(merged.id, true), (due.id, false)],
        "a merged pull request first, then a due request; a request still in grace is not a priority"
    );
}

#[cfg(unix)]
#[test]
fn under_capacity_pressure_a_merged_checkout_is_judged_before_the_lap() {
    let (_owner, _storage, mut broker, sessions) = closed_priority_fixture(3);
    let merged = sessions[2].id;
    record_merged_pull_request(&mut broker, merged, 42);
    broker.record_checkout_usage(900, 900);
    let judge = |broker: &mut crate::Broker| {
        let mut order = Vec::new();
        broker
            .auto_cleanup_plan_with_group_inspector(
                Some(Instant::now() + Duration::from_millis(900)),
                |_, group, _, _, _| {
                    order.push(group.cursor_session_id);
                    Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                        worktree: group.worktree.to_string_lossy().into_owned(),
                        sessions: group.sessions.iter().map(|session| session.id).collect(),
                        reason: "injected planner inspection".into(),
                        ..Default::default()
                    }))
                },
            )
            .unwrap();
        order
    };
    let first = judge(&mut broker);
    assert_eq!(first.first(), Some(&merged), "{first:?}");
    assert_eq!(
        first.iter().filter(|id| **id == merged).count(),
        1,
        "the lap does not judge it again in the same pass: {first:?}"
    );
    let memo = PriorityMemo::decode(
        broker
            .store()
            .meta_get(PRIORITY_MEMO_KEY)
            .unwrap()
            .as_deref(),
    );
    let merged_path = std::fs::canonicalize(&sessions[2].worktree_path).unwrap();
    assert!(memo.recently_judged(&merged_path.to_string_lossy(), true, now_ms()));
    // Kept, it yields to the rest of the lap instead of being judged
    // first on every pass.
    let second = judge(&mut broker);
    assert_ne!(second.first(), Some(&merged), "{second:?}");
}

/// A priority group kept for a reason only a state change can lift is
/// not judged ahead of the lap again while its state is unchanged; a
/// newly merged checkout is, and so is a kept one whose checkout changed.
#[cfg(unix)]
#[test]
fn stable_kept_priority_groups_are_skipped_until_their_state_changes() {
    let (_owner, _storage, mut broker, sessions) = closed_priority_fixture(10);
    for (index, session) in sessions.iter().take(8).enumerate() {
        record_merged_pull_request(&mut broker, session.id, 600 + index as i64);
    }
    let pass = |broker: &mut crate::Broker| {
        broker
            .auto_cleanup_plan_with_group_inspector_limited(
                None,
                1,
                RemovalSelection::Steady,
                false,
                |_, group, _, _, _| {
                    Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                        worktree: group.worktree.to_string_lossy().into_owned(),
                        sessions: group.sessions.iter().map(|session| session.id).collect(),
                        reason: OWNERSHIP_ADOPTED_ONLY.to_string(),
                        ..Default::default()
                    }))
                },
            )
            .unwrap()
            .report
            .lanes
            .unwrap()
    };
    let memo = |broker: &mut crate::Broker| {
        PriorityMemo::decode(
            broker
                .store()
                .meta_get(PRIORITY_MEMO_KEY)
                .unwrap()
                .as_deref(),
        )
    };
    let key = |session: &crate::Session| {
        std::fs::canonicalize(&session.worktree_path)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    let first = pass(&mut broker);
    assert_eq!(first.removal_priority_examined, 8, "{first:?}");
    let before = memo(&mut broker);
    for session in sessions.iter().take(8) {
        let entry = &before.entries[&key(session)];
        assert_eq!(
            entry.stable.as_ref().map(|stable| stable.code.as_str()),
            Some("ownership_adopted_only"),
            "{entry:?}"
        );
    }

    // A pull request merges, and one kept checkout's files change.
    record_merged_pull_request(&mut broker, sessions[9].id, 609);
    std::fs::write(
        PathBuf::from(&sessions[0].worktree_path).join("changed.txt"),
        "x",
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    let second = pass(&mut broker);
    assert_eq!(
        second.removal_priority_examined, 2,
        "the new merge and the changed checkout: {second:?}"
    );
    assert_eq!(second.removal_priority_memo_skips, 7, "{second:?}");
    let after = memo(&mut broker);
    for session in sessions.iter().take(8).skip(1) {
        assert_eq!(
            after.entries[&key(session)].judged_at_ms,
            before.entries[&key(session)].judged_at_ms,
            "an unchanged stable keep is not judged ahead of the lap again"
        );
    }
    assert!(after.entries.contains_key(&key(&sessions[9])));
    assert_ne!(
        after.entries[&key(&sessions[0])].judged_at_ms,
        before.entries[&key(&sessions[0])].judged_at_ms
    );
}

/// Only a keep no running process, timer or lock can lift is remembered
/// past the usual re-judge interval; a running gate, the grace period or
/// a held lease stays retryable after it, and a changed merged state
/// ends either at once.
#[test]
fn transient_priority_keeps_stay_retryable() {
    let group = AutoCleanupCheckoutGroup {
        worktree: std::path::PathBuf::from("/nonexistent/priority/checkout"),
        sessions: Vec::new(),
        complete: true,
        cursor_session_id: 1,
    };
    for code in [
        "gate_running",
        "in_grace",
        "lease_held",
        "process_use",
        "artifact_use",
        "not_contained",
    ] {
        assert!(
            StablePriorityKeep::for_kept_group(&group, code, &[]).is_none(),
            "{code}"
        );
    }
    assert!(
        StablePriorityKeep::for_kept_group(&group, "ignored_content", &[]).is_none(),
        "ignored content without its blockers has nothing to fingerprint"
    );
    let stable = StablePriorityKeep::for_kept_group(&group, "checkout_missing", &[])
        .expect("a missing checkout is a stable keep");
    assert!(stable.still_holds(&group.worktree, &[]));

    let now = 1_000_000;
    let mut memo = PriorityMemo::default();
    memo.remember_with(
        "/stable".into(),
        true,
        PriorityOutcome::Kept,
        Some(stable.clone()),
        now,
    );
    memo.remember_with("/gate".into(), true, PriorityOutcome::Kept, None, now);
    assert!(memo.recently_judged("/stable", true, now + PRIORITY_REJUDGE_MS));
    assert!(!memo.recently_judged("/stable", true, now + KEEP_MEMO_MAX_AGE_MS));
    assert!(!memo.recently_judged("/gate", true, now + PRIORITY_REJUDGE_MS));
    assert!(
        !memo.recently_judged("/stable", false, now),
        "merged state changed"
    );
    memo.remember_with(
        "/selected".into(),
        true,
        PriorityOutcome::Selected,
        Some(stable),
        now,
    );
    assert!(memo.entries["/selected"].stable.is_none());
}

/// A cleanup request that becomes due after the last steady slice makes
/// the next one due at once, without waiting out the idle back-off, so
/// removal follows the landing.
#[cfg(unix)]
#[test]
fn a_newly_due_cleanup_request_ends_the_idle_back_off() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_kept_session, kept) = closed_landed_checkout(&mut broker, "idle keeps notes");
    std::fs::write(kept.join("notes.txt"), "somebody's notes\n").unwrap();
    broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("a steady slice runs");
    let slice = broker.last_capacity_removal_slice().unwrap();
    assert_eq!(slice.retry_in_ms, Some(5 * 60_000), "{slice:#?}");
    assert!(!broker.steady_removal_due(now_ms()).unwrap());

    std::thread::sleep(Duration::from_millis(5));
    let (_session, landed) = closed_landed_checkout(&mut broker, "lands after idle");
    assert!(
        broker.steady_removal_due(now_ms()).unwrap(),
        "its grace (zero here) ended after the last steady slice"
    );
    let report = broker
        .run_capacity_removal_slice(Instant::now())
        .unwrap()
        .expect("due without waiting the back-off");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!landed.exists());
}

/// Groups the database keeps cost no judgment: none reaches the group
/// inspection, the lap reports each as `in_grace`, and a merged one is
/// left out of the priority lane instead of taking its share.
#[cfg(unix)]
#[test]
fn groups_the_database_keeps_cost_no_judgment_or_priority_share() {
    let (_owner, _storage, mut broker, sessions) = closed_priority_fixture(3);
    record_merged_pull_request(&mut broker, sessions[2].id, 501);
    let mut judged = 0_usize;
    let plan = broker
        .auto_cleanup_plan_with_group_inspector_limited(
            None,
            1,
            RemovalSelection::Steady,
            true,
            |_, group, _, _, _| {
                judged += 1;
                Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                    worktree: group.worktree.to_string_lossy().into_owned(),
                    sessions: group.sessions.iter().map(|session| session.id).collect(),
                    reason: "injected inspection".into(),
                    ..Default::default()
                }))
            },
        )
        .unwrap();
    assert_eq!(judged, 0, "every group is inside the default 24 hour grace");
    let lanes = plan.report.lanes.unwrap();
    assert_eq!(lanes.removal_examined, 0, "{lanes:?}");
    assert_eq!(lanes.removal_db_in_grace, 3, "{lanes:?}");
    assert_eq!(lanes.removal_priority_db_skips, 1, "{lanes:?}");
    assert_eq!(lanes.removal_priority_examined, 0, "{lanes:?}");
    assert_eq!(lanes.removal_check_timings.inspect.count, 0, "{lanes:?}");
    assert!(lanes.removal_check_timings.database.count >= 3, "{lanes:?}");
    assert_eq!(plan.report.kept.len(), 3, "{:#?}", plan.report);
    assert!(
        plan.report.kept.iter().all(|kept| kept.code == "in_grace"),
        "{:#?}",
        plan.report
    );
}

/// The priority lane orders candidates whose closed-worktree grace has
/// passed first: one still inside it would only be kept.
#[cfg(unix)]
#[test]
fn priority_candidates_past_their_grace_come_first() {
    let (_owner, _storage, mut broker, sessions) = closed_priority_fixture(2);
    record_merged_pull_request(&mut broker, sessions[0].id, 801);
    record_merged_pull_request(&mut broker, sessions[1].id, 802);
    let now = now_ms();
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET closed_at = ?1 WHERE id = ?2",
            rusqlite::params![now - 25 * 3_600_000, sessions[0].id],
        )
        .unwrap();
    let order = |broker: &mut crate::Broker, in_grace_after_ms: i64| {
        broker
            .store()
            .cleanup_cohort_priority_groups(
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                now,
                in_grace_after_ms,
                16,
            )
            .unwrap()
            .into_iter()
            .map(|(_, first_session_id, _)| first_session_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        order(&mut broker, i64::MAX),
        vec![sessions[1].id, sessions[0].id],
        "without a grace, the most recently closed first"
    );
    assert_eq!(
        order(&mut broker, now - 24 * 3_600_000),
        vec![sessions[0].id, sessions[1].id],
        "the one past its grace first"
    );
}
