//! Landed-lane declines remembered between passes.

use super::*;

/// The memo key's HEAD comes from the pass's worktree listing without
/// touching the checkout: the path below does not exist, so only the
/// listing can answer. A path the listing does not hold exactly, a
/// branch with no tip and a malformed detached id all decline (and the
/// files, then Git, answer, as before).
#[test]
fn the_memo_head_comes_from_the_worktree_listing_not_the_checkout() {
    use std::collections::{BTreeMap, HashMap};
    use std::path::PathBuf;

    let ghost = PathBuf::from("/nonexistent-memo-head/listed");
    let oid = "a".repeat(40);
    let detached = "b".repeat(40);
    let tips = BTreeMap::from([("refs/heads/work".to_string(), oid.clone())]);
    let listing = HashMap::from([
        (ghost.clone(), ListedHead::Branch("refs/heads/work".into())),
        (
            PathBuf::from("/nonexistent-memo-head/detached"),
            ListedHead::Detached(detached.clone()),
        ),
        (
            PathBuf::from("/nonexistent-memo-head/no-tip"),
            ListedHead::Branch("refs/heads/unborn".into()),
        ),
        (
            PathBuf::from("/nonexistent-memo-head/short"),
            ListedHead::Detached("abc".into()),
        ),
    ]);
    let memo = LandedDeclineMemo {
        branch_tips: Some(tips),
        worktree_heads: Some(listing),
        ..LandedDeclineMemo::default()
    };
    assert_eq!(memo.head_of(&ghost), Some(oid));
    assert_eq!(
        memo.head_of(Path::new("/nonexistent-memo-head/detached")),
        Some(detached)
    );
    for declined in ["no-tip", "short", "unlisted"] {
        assert_eq!(
            memo.head_of(&Path::new("/nonexistent-memo-head").join(declined)),
            None,
            "{declined}"
        );
    }
    // Without a listing nothing answers for the missing checkout.
    let without = LandedDeclineMemo {
        branch_tips: memo.branch_tips.clone(),
        ..LandedDeclineMemo::default()
    };
    assert_eq!(without.head_of(&ghost), None);
}

/// One landed-lane pass under a fresh telemetry recorder: the report and
/// the pass's `phase_counts`.
#[cfg(unix)]
fn counted_landed_pass(
    broker: &mut crate::Broker,
) -> (AutoCleanupReport, std::collections::BTreeMap<String, u64>) {
    let recorder = crate::phase_telemetry::Recorder::default();
    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.auto_cleanup_now(None).unwrap().unwrap()
    };
    (report, recorder.totals().1)
}

/// Move the fetched default-branch tip by landing an unrelated session.
#[cfg(unix)]
fn move_default_tip(broker: &mut crate::Broker, label: &str) {
    landed_lane_session(
        broker,
        label,
        Some(aethyme_testkit::MergeStyle::MergeCommit),
    );
}

/// A session that never committed has no work to have landed whatever the
/// default branch does, so its `no_session_commits` decline survives a
/// tip move: no proof runs, and the skip is counted.
#[cfg(unix)]
#[test]
fn a_no_session_commits_decline_is_remembered_across_a_tip_move() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let session = broker.start_worktree("never committed", None).unwrap();
    quiet_with_gone_holder(&mut broker, &session, 30);
    let (first, _) = counted_landed_pass(&mut broker);
    assert_eq!(first.landed_sessions_examined, 1, "{first:#?}");
    assert_eq!(
        first.landed_sessions_declined.get("no_session_commits"),
        Some(&1),
        "{first:#?}"
    );

    move_default_tip(&mut broker, "moves the default branch");
    let (second, counts) = counted_landed_pass(&mut broker);
    assert_eq!(
        counts.get("landed_decline_memo_skips"),
        Some(&1),
        "{counts:?}"
    );
    assert_eq!(
        second.landed_sessions_examined, 0,
        "no proof runs: {second:#?}"
    );
    assert_eq!(
        second.landed_sessions_declined.get("no_session_commits"),
        Some(&1),
        "{second:#?}"
    );
}

/// The tipless memo is bound to the head: once the session commits it is
/// proved again.
#[cfg(unix)]
#[test]
fn a_no_session_commits_decline_is_proved_again_after_the_session_commits() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let session = broker.start_worktree("commits later", None).unwrap();
    quiet_with_gone_holder(&mut broker, &session, 30);
    counted_landed_pass(&mut broker);
    move_default_tip(&mut broker, "moves the default branch");

    let worktree = PathBuf::from(&session.worktree_path);
    std::fs::write(worktree.join("later.txt"), "later\n").unwrap();
    git(&worktree, &["add", "later.txt"]);
    git(&worktree, &["commit", "-qm", "later"]);
    // The same holder event: only the head changed.
    age_session_activity(&mut broker, &session, 30);
    let (report, counts) = counted_landed_pass(&mut broker);
    assert_eq!(counts.get("landed_decline_memo_skips"), None, "{counts:?}");
    assert_eq!(report.landed_sessions_examined, 1, "{report:#?}");
    assert_eq!(
        report.landed_sessions_declined.get("no_landing_evidence"),
        Some(&1),
        "{report:#?}"
    );
}

/// The tipless memo is bound to the merged-pull-request state: a merged
/// pull request makes the same head provably landed.
#[cfg(unix)]
#[test]
fn a_no_session_commits_decline_is_proved_again_when_a_pull_request_merges() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let session = broker.start_worktree("merged elsewhere", None).unwrap();
    quiet_with_gone_holder(&mut broker, &session, 30);
    counted_landed_pass(&mut broker);
    move_default_tip(&mut broker, "moves the default branch");
    record_merged_pull_request(&mut broker, session.id, 31);

    let (report, counts) = counted_landed_pass(&mut broker);
    assert_eq!(counts.get("landed_decline_memo_skips"), None, "{counts:?}");
    assert_eq!(report.landed_sessions_examined, 1, "{report:#?}");
    assert_eq!(report.landed_sessions_closed, 1, "{report:#?}");
}

/// A decline that does read the tip (`no_landing_evidence`) is still
/// keyed on it, and the memo says why it missed.
#[cfg(unix)]
#[test]
fn decline_memo_misses_are_attributed_to_their_cause() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (session, _) = landed_lane_session(&mut broker, "never lands", None);
    quiet_with_gone_holder(&mut broker, &session, 30);
    let (_, first) = counted_landed_pass(&mut broker);
    assert_eq!(
        first.get("landed_decline_memo_miss_no_record"),
        Some(&1),
        "{first:?}"
    );

    let (_, same) = counted_landed_pass(&mut broker);
    assert_eq!(same.get("landed_decline_memo_skips"), Some(&1), "{same:?}");

    move_default_tip(&mut broker, "moves the default branch");
    let (_, moved) = counted_landed_pass(&mut broker);
    assert_eq!(
        moved.get("landed_decline_memo_miss_tip_changed"),
        Some(&1),
        "{moved:?}"
    );
    assert_eq!(moved.get("landed_decline_memo_skips"), None, "{moved:?}");
}

/// A decline the memo cannot remember (here an unmerged pull request) is
/// counted by kind, so the next lap's `no_record` misses are attributable;
/// a remembered decline is not counted.
#[cfg(unix)]
#[test]
fn unrecordable_declines_are_attributed_by_kind() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (never_lands, _) = landed_lane_session(&mut broker, "never lands", None);
    quiet_with_gone_holder(&mut broker, &never_lands, 30);
    let (open_pr, _) = landed_lane_session(&mut broker, "open pull request", None);
    quiet_with_gone_holder(&mut broker, &open_pr, 30);
    broker
        .store()
        .connection()
        .execute(
            "INSERT INTO pull_request_session_links (repository, pr_number, session_id, linked_at, link_source) VALUES ('fixture', 7, ?1, 1, 'watch')",
            [open_pr.id],
        )
        .unwrap();

    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.auto_cleanup_now(None).unwrap().unwrap();
    }
    let attachments = recorder.attachments();
    let unrecorded = attachments
        .get("landed_decline_memo_unrecorded")
        .expect("the unmerged-pull-request decline is not remembered");
    assert_eq!(
        unrecorded["pull_request_unmerged"]["count"],
        serde_json::json!(1),
        "{unrecorded}"
    );
    assert!(
        unrecorded.get("no_landing_evidence").is_none(),
        "a remembered decline is not unrecorded: {unrecorded}"
    );
}

/// `broker status` shows the last pass's landed-lane counts per reason.
#[cfg(unix)]
#[test]
fn status_reports_landed_lane_counts_per_reason() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (session, _) = landed_lane_session(&mut broker, "never landed", None);
    quiet_with_gone_holder(&mut broker, &session, 30);
    let fresh = broker.status(now_ms()).unwrap();
    assert!(
        fresh.landed_session_retirement.is_none(),
        "nothing is reported before the landed lane judged a session"
    );

    broker.auto_cleanup_now(None).unwrap().unwrap();

    let view = broker.status(now_ms()).unwrap();
    let landed = view
        .landed_session_retirement
        .as_ref()
        .expect("status reports the landed lane");
    assert_eq!(landed.examined, 1);
    assert_eq!(landed.closed, 0);
    assert_eq!(landed.declined.get("no_landing_evidence"), Some(&1));
    let json = serde_json::to_value(&view).unwrap();
    assert_eq!(
        json["landed_session_retirement"]["declined"]["no_landing_evidence"],
        1
    );
}
