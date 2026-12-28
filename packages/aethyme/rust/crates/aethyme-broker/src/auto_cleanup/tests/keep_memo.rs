//! Keeps remembered until the checkout changes.

use super::*;

/// Lets a test remember a keep for files it wrote a moment ago, and
/// restores the settle time when it ends.
struct RememberFreshFiles;

/// The database alone keeps a group inside its closed-worktree grace or
/// one an open session uses, with the reasons and codes the full
/// judgment gives; a group past its grace that no open session uses is
/// left to the full judgment.
#[test]
fn the_database_alone_keeps_groups_in_grace_or_in_use() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    broker
        .close_abandoning_unpushed(session.id, "database keep fixture")
        .unwrap();
    let closed = broker.store().session(session.id).unwrap();
    let group = AutoCleanupCheckoutGroup {
        worktree: std::fs::canonicalize(&closed.worktree_path).unwrap(),
        sessions: vec![closed],
        complete: true,
        cursor_session_id: session.id,
    };
    let mut retention = crate::load_retention_policy(broker.main_root()).unwrap();
    let kept = database_keep(&group, &[], &[], &retention, now_ms())
        .expect("inside the default 24 hour grace");
    assert_eq!(kept.code, "in_grace", "{kept:?}");
    assert_eq!(kept_reason_code(&kept.reason), "in_grace");
    retention.closed_worktree_grace_hours = 0;
    assert!(database_keep(&group, &[], &[], &retention, now_ms()).is_none());

    let open = broker.start_worktree("open user", None).unwrap();
    let live = broker.store().live_sessions().unwrap();
    let live_worktrees = resolve_live_worktree_paths(&live, None).unwrap();
    assert!(
        database_keep(&group, &live, &live_worktrees, &retention, now_ms()).is_none(),
        "an open session elsewhere does not keep it"
    );
    let used = AutoCleanupCheckoutGroup {
        worktree: std::fs::canonicalize(&open.worktree_path).unwrap(),
        sessions: group.sessions.clone(),
        complete: true,
        cursor_session_id: session.id,
    };
    let kept = database_keep(&used, &live, &live_worktrees, &retention, now_ms())
        .expect("an open session uses it");
    assert_eq!(kept.code, "session_open", "{kept:?}");
}

/// A keep for uncommitted changes is remembered and reused without
/// inspecting the checkout again until the changed path changes; then
/// the checkout is judged again and, clean and landed, selected.
#[test]
fn an_uncommitted_keep_is_remembered_until_the_checkout_changes() {
    let _fresh = RememberFreshFiles::new();
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, worktree) = closed_checkout_with_notes(&mut broker, "remembered notes");
    let key = std::fs::canonicalize(&worktree)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let first = broker.auto_cleanup_plan(None).unwrap();
    assert_eq!(kept_for(&first.report, &key).code, "uncommitted_changes");
    let memo = decode_keep_memo(broker.store().meta_get(KEEP_MEMO_KEY).unwrap().as_deref());
    assert_eq!(
        memo.entries.get(&key).map(|entry| entry.code.as_str()),
        Some("uncommitted_changes"),
        "{memo:?}"
    );

    let second = broker.auto_cleanup_plan(None).unwrap();
    assert!(second.selected.is_empty(), "{:#?}", second.report);
    assert_eq!(kept_for(&second.report, &key).code, "uncommitted_changes");
    let lanes = second.report.lanes.unwrap();
    assert_eq!(lanes.removal_memo_hits.uncommitted_changes, 1, "{lanes:?}");
    assert_eq!(
        lanes.removal_check_timings.inspect.count, 0,
        "a memo hit runs no inspection: {lanes:?}"
    );

    std::fs::remove_file(worktree.join("notes.txt")).unwrap();
    let third = broker.auto_cleanup_plan(None).unwrap();
    let lanes = third.report.lanes.unwrap();
    assert_eq!(lanes.removal_memo_hits.uncommitted_changes, 0, "{lanes:?}");
    assert_eq!(third.selected_worktrees(), vec![key]);
}

/// A new commit moves HEAD and ends a remembered keep; the commit is then
/// remembered as not contained until the remote default branch tip
/// moves, and once the work lands there the checkout is selected.
#[test]
fn a_new_commit_or_a_newly_landed_tip_ends_a_remembered_keep() {
    let _fresh = RememberFreshFiles::new();
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    let (session, worktree) = closed_checkout_with_notes(&mut broker, "committed later");
    let key = std::fs::canonicalize(&worktree)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    broker.auto_cleanup_plan(None).unwrap();
    let hit = broker.auto_cleanup_plan(None).unwrap();
    assert_eq!(
        hit.report
            .lanes
            .unwrap()
            .removal_memo_hits
            .uncommitted_changes,
        1,
        "{:#?}",
        hit.report
    );

    git(&worktree, &["add", "notes.txt"]);
    git(&worktree, &["commit", "-qm", "notes"]);
    let committed = broker.auto_cleanup_plan(None).unwrap();
    let lanes = committed.report.lanes.unwrap();
    assert_eq!(lanes.removal_memo_hits.uncommitted_changes, 0, "{lanes:?}");
    assert!(lanes.removal_check_timings.inspect.count >= 1, "{lanes:?}");
    assert_eq!(kept_for(&committed.report, &key).code, "not_contained");

    let remembered = broker.auto_cleanup_plan(None).unwrap();
    assert!(remembered.selected.is_empty(), "{:#?}", remembered.report);
    assert_eq!(
        remembered
            .report
            .lanes
            .unwrap()
            .removal_memo_hits
            .not_contained,
        1,
        "{:#?}",
        remembered.report
    );

    aethyme_testkit::land_as_pull_request(
        &root,
        &session.branch,
        aethyme_testkit::MergeStyle::MergeCommit,
    );
    let landed = broker.auto_cleanup_plan(None).unwrap();
    assert_eq!(
        landed.report.lanes.unwrap().removal_memo_hits.not_contained,
        0,
        "{:#?}",
        landed.report
    );
    assert_eq!(landed.selected_worktrees(), vec![key]);
}

/// A memo hit only ever keeps: a removable checkout with a matching
/// remembered keep is kept, and selected once the memo is gone.
#[test]
fn a_remembered_keep_never_selects_a_checkout() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (session, worktree) = closed_landed_checkout(&mut broker, "removable, remembered");
    let canonical = std::fs::canonicalize(&worktree).unwrap();
    let key = canonical.to_string_lossy().into_owned();
    let memo_policy = keep_memo_policy(&AutoCleanupPolicy::load(broker.main_root()).unwrap());
    let ids = vec![session.id];
    let signal = fast_judging::checkout_signal(&canonical).expect("a linked checkout's files");
    let entry = fast_judging::keep_memo_entry_for(
        "uncommitted_changes",
        "1 uncommitted or untracked path(s), first: notes.txt",
        &fast_judging::MemoContext {
            worktree: &canonical,
            session_ids: &ids,
            policy: &memo_policy,
            upstream_tip: None,
            removal_attempt_recorded: false,
            now_ms: now_ms(),
        },
        Some(&signal),
        // As if judged long after every file here last changed.
        now_ms() + 3_600_000,
    )
    .expect("an unchanged checkout can be remembered");
    let mut memo = decode_keep_memo(None);
    memo.entries.insert(key.clone(), entry);
    broker
        .store()
        .meta_set(KEEP_MEMO_KEY, &serde_json::to_string(&memo).unwrap())
        .unwrap();

    let remembered = broker.auto_cleanup_plan(None).unwrap();
    assert!(remembered.selected.is_empty(), "{:#?}", remembered.report);
    assert_eq!(
        kept_for(&remembered.report, &key).code,
        "uncommitted_changes"
    );
    assert_eq!(
        remembered
            .report
            .lanes
            .unwrap()
            .removal_memo_hits
            .uncommitted_changes,
        1
    );

    broker.store().meta_set(KEEP_MEMO_KEY, "").unwrap();
    let judged = broker.auto_cleanup_plan(None).unwrap();
    assert_eq!(judged.selected_worktrees(), vec![key]);
}

/// A memo hit on a lap group still queued for the priority lane moves
/// the lap cursor on, as a full judgment does: when it is the lap's last
/// group, the lap ends in this pass instead of needing one more.
#[test]
fn a_memo_hit_on_a_queued_priority_group_moves_the_lap_on() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (first, _) = closed_checkout_with_notes(&mut broker, "judged first");
    let (last, last_worktree) = closed_checkout_with_notes(&mut broker, "remembered last");
    record_merged_pull_request(&mut broker, first.id, 901);
    record_merged_pull_request(&mut broker, last.id, 902);
    // The first group closed most recently, so the priority lane judges
    // it first; the remembered one waits behind it there, and is the
    // lap's last group.
    let now = now_ms();
    for (session_id, closed_at) in [(last.id, now - 3_600_000), (first.id, now - 60_000)] {
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET closed_at = ?1 WHERE id = ?2",
                rusqlite::params![closed_at, session_id],
            )
            .unwrap();
    }
    let canonical = std::fs::canonicalize(&last_worktree).unwrap();
    let key = canonical.to_string_lossy().into_owned();
    let memo_policy = keep_memo_policy(&AutoCleanupPolicy::load(broker.main_root()).unwrap());
    let ids = vec![last.id];
    let signal = fast_judging::checkout_signal(&canonical).expect("a linked checkout's files");
    let entry = fast_judging::keep_memo_entry_for(
        "uncommitted_changes",
        "1 uncommitted or untracked path(s), first: notes.txt",
        &fast_judging::MemoContext {
            worktree: &canonical,
            session_ids: &ids,
            policy: &memo_policy,
            upstream_tip: None,
            removal_attempt_recorded: false,
            now_ms: now_ms(),
        },
        Some(&signal),
        // As if judged long after every file here last changed.
        now_ms() + 3_600_000,
    )
    .expect("an unchanged checkout can be remembered");
    let mut memo = decode_keep_memo(None);
    memo.entries.insert(key.clone(), entry);
    broker
        .store()
        .meta_set(KEEP_MEMO_KEY, &serde_json::to_string(&memo).unwrap())
        .unwrap();
    while !broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .is_some_and(|state| state.complete)
    {}

    let mut judged = Vec::new();
    let plan = broker
        .auto_cleanup_plan_with_group_inspector_limited(
            None,
            1,
            RemovalSelection::Steady,
            true,
            |_, group, _, _, _| {
                judged.push(group.cursor_session_id);
                Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                    worktree: group.worktree.to_string_lossy().into_owned(),
                    sessions: group.sessions.iter().map(|session| session.id).collect(),
                    reason: "injected inspection".into(),
                    ..Default::default()
                }))
            },
        )
        .unwrap();
    assert_eq!(judged, vec![first.id], "{:#?}", plan.report);
    let lanes = plan.report.lanes.unwrap();
    assert_eq!(lanes.removal_memo_hits.uncommitted_changes, 1, "{lanes:?}");
    assert_eq!(kept_for(&plan.report, &key).code, "uncommitted_changes");
    let position = broker.capacity_removal_lap_position().unwrap();
    assert_eq!(position.after_session_id, last.id, "{position:?}");
    assert_eq!(position.lap_remaining, 0, "{position:?}");
}

/// An unmarked tracked deletion is remembered like uncommitted changes,
/// and the memo stops holding once a removal attempt is recorded for the
/// checkout (the record can make the deletions resumable): the checkout
/// is judged again.
#[test]
fn an_unmarked_deletion_keep_is_remembered_until_a_removal_attempt_is_recorded() {
    let _fresh = RememberFreshFiles::new();
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (session, worktree) = closed_landed_checkout(&mut broker, "remembered deletion");
    std::fs::remove_file(worktree.join("base.txt")).unwrap();
    let canonical = std::fs::canonicalize(&worktree).unwrap();
    let key = canonical.to_string_lossy().into_owned();
    let first = broker.auto_cleanup_plan(None).unwrap();
    assert_eq!(
        kept_for(&first.report, &key).code,
        "unmarked_tracked_deletions"
    );
    let memo = decode_keep_memo(broker.store().meta_get(KEEP_MEMO_KEY).unwrap().as_deref());
    assert_eq!(
        memo.entries.get(&key).map(|entry| entry.code.as_str()),
        Some("unmarked_tracked_deletions"),
        "{memo:?}"
    );

    let second = broker.auto_cleanup_plan(None).unwrap();
    let lanes = second.report.lanes.unwrap();
    assert_eq!(
        lanes.removal_memo_hits.unmarked_tracked_deletions, 1,
        "{lanes:?}"
    );
    assert_eq!(lanes.removal_check_timings.inspect.count, 0, "{lanes:?}");

    broker
        .record_removal_attempt(&canonical, session.id, &checkout_head_of(&worktree))
        .unwrap();
    let third = broker.auto_cleanup_plan(None).unwrap();
    let lanes = third.report.lanes.unwrap();
    assert_eq!(
        lanes.removal_memo_hits.unmarked_tracked_deletions, 0,
        "{lanes:?}"
    );
    assert!(lanes.removal_check_timings.inspect.count >= 1, "{lanes:?}");
    assert!(
        !third
            .report
            .kept
            .iter()
            .any(|kept| kept.worktree == key && kept.code == "unmarked_tracked_deletions"),
        "a recorded removal makes the deletion resumable: {:#?}",
        third.report
    );
}

/// A keep is remembered only if the checkout's change signal reads the
/// same before and after the judgment: one that moved during it (here
/// the index, as a `git add` while the checkout was being judged)
/// records nothing, and the next pass judges the checkout again.
#[test]
fn no_keep_is_remembered_when_the_checkout_changes_during_its_judgment() {
    let _fresh = RememberFreshFiles::new();
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, worktree) = closed_checkout_with_notes(&mut broker, "staged mid-judgment");
    let key = std::fs::canonicalize(&worktree)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut staged = false;
    let plan = broker
        .auto_cleanup_plan_with_group_inspector_limited(
            None,
            1,
            RemovalSelection::Probe,
            true,
            |broker, group, live, live_worktrees, deadline| {
                let inspection =
                    broker.auto_cleanup_candidate_for_group(group, live, live_worktrees, deadline);
                if !staged {
                    staged = true;
                    git(&worktree, &["add", "notes.txt"]);
                }
                inspection
            },
        )
        .unwrap();
    assert!(staged);
    assert_eq!(kept_for(&plan.report, &key).code, "uncommitted_changes");
    let memo = decode_keep_memo(broker.store().meta_get(KEEP_MEMO_KEY).unwrap().as_deref());
    assert!(!memo.entries.contains_key(&key), "{memo:?}");

    let next = broker.auto_cleanup_plan(None).unwrap();
    let lanes = next.report.lanes.unwrap();
    assert_eq!(lanes.removal_memo_hits.uncommitted_changes, 0, "{lanes:?}");
    assert!(lanes.removal_check_timings.inspect.count >= 1, "{lanes:?}");
    assert_eq!(kept_for(&next.report, &key).code, "uncommitted_changes");
}
