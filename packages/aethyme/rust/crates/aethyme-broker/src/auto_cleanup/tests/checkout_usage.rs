//! Counting checkouts for capacity pressure.

use super::*;

/// A long pass's pressure probe answers from a count recorded moments
/// ago against the same limit, instead of counting again; a count taken
/// against another limit, or a stale one, is recounted.
#[test]
fn a_long_pass_pressure_probe_reuses_a_fresh_recorded_count_for_the_same_limit() {
    let (_owner, _storage, broker, _session) = retirement_fixture();
    std::fs::write(
        broker.main_root().join(".aethyme/config.toml"),
        "[worktrees]\nmax_checkouts = 100\n",
    )
    .unwrap();
    let long = || Some(Instant::now() + Duration::from_secs(30));
    assert!(
        !broker.checkout_capacity_pressure(long()),
        "one checkout of 100"
    );
    broker.record_checkout_usage(99, 100);
    assert!(
        broker.checkout_capacity_pressure(long()),
        "a fresh count for the same limit is reused"
    );
    broker.record_checkout_usage(99, 200);
    assert!(
        !broker.checkout_capacity_pressure(long()),
        "a count against another limit is not"
    );
    let stale = serde_json::json!({
        "count": 99,
        "maximum": 100,
        "at_ms": now_ms() - CHECKOUT_USAGE_REUSE_MS - 1,
    })
    .to_string();
    broker
        .store_ref()
        .meta_set(CHECKOUT_USAGE_KEY, &stale)
        .unwrap();
    assert!(
        !broker.checkout_capacity_pressure(long()),
        "a stale count is recounted"
    );
}

/// The checkout count is one read of this repository's registrations, the
/// records `git worktree list` enumerates, not the listing itself.
#[test]
fn the_checkout_count_reads_this_repositorys_registrations() {
    let (_owner, _storage, broker, _session) = retirement_fixture();
    let listed = broker.repo_handle().worktree_inventory().unwrap().len() - 1;
    assert_eq!(broker.registered_linked_checkout_count(), Some(listed));
    let common = broker.repo_handle().git_common_dir().unwrap();
    std::fs::create_dir_all(common.join("worktrees/registration-only")).unwrap();
    assert_eq!(broker.registered_linked_checkout_count(), Some(listed + 1));
    assert_eq!(
        broker
            .worktree_checkout_usage()
            .unwrap()
            .map(|(count, _)| count),
        Some(listed + 1)
    );
}

/// An inventory that is not ready says what it waited on, and the path
/// index work one pass did is resumed by the next instead of restarting,
/// so it converges over passes.
#[test]
fn an_unavailable_inventory_says_what_it_waited_on_and_resumes_its_progress() {
    let (_owner, _storage, mut broker, _first) = retirement_fixture();
    for index in 0..3 {
        broker
            .start_worktree(&format!("index lap {index}"), None)
            .unwrap();
    }
    let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
    while !broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap()
        .complete
    {}
    broker
        .store()
        .begin_cleanup_cohort_alias_refresh(namespace, now_ms())
        .unwrap();
    COHORT_SCAN_LIMITS.with(|limits| limits.set(Some((1, 1))));
    let first = broker.auto_cleanup_plan(None);
    let after_first = broker
        .store()
        .cleanup_cohort_scan_state(namespace)
        .unwrap()
        .unwrap();
    let expired = broker.auto_cleanup_plan(Some(Instant::now() - Duration::from_millis(1)));
    let second = broker.auto_cleanup_plan(None);
    let after_second = broker
        .store()
        .cleanup_cohort_scan_state(namespace)
        .unwrap()
        .unwrap();
    COHORT_SCAN_LIMITS.with(|limits| limits.set(None));
    let lanes = first.unwrap().report.lanes.unwrap();
    assert!(lanes.removal_inventory_unavailable, "{lanes:?}");
    assert_eq!(
        lanes.removal_inventory_wait,
        Some(InventoryWait::CohortIndex)
    );
    assert_eq!(
        expired
            .unwrap()
            .report
            .lanes
            .unwrap()
            .removal_inventory_wait,
        Some(InventoryWait::CapacityProbe),
        "a deadline gone before the scan began names the probe"
    );
    second.unwrap();
    assert!(
        after_second.complete || after_second.after_session_id > after_first.after_session_id,
        "the next pass resumes the lap: {after_first:?} then {after_second:?}"
    );
}

/// Removal reads the lock reason from the checkout's own registration
/// instead of listing every worktree; a checkout whose `.git` names no
/// registration of this repository is not read that way.
#[test]
fn the_lock_reason_comes_from_the_checkouts_own_registration() {
    let (_owner, _storage, broker, session) = retirement_fixture();
    let path = PathBuf::from(&session.worktree_path);
    let root = broker.main_root().to_path_buf();
    assert_eq!(
        broker.repo_handle().registration_lock_reason(&path),
        Ok(None)
    );
    git(
        &root,
        &[
            "worktree",
            "lock",
            "--reason",
            "fixture lock reason",
            path.to_str().unwrap(),
        ],
    );
    assert_eq!(
        broker.repo_handle().registration_lock_reason(&path),
        Ok(Some("fixture lock reason".into()))
    );
    git(&root, &["worktree", "unlock", path.to_str().unwrap()]);
    let stray = root.parent().unwrap().join("stray-checkout");
    std::fs::create_dir_all(&stray).unwrap();
    std::fs::write(stray.join(".git"), "gitdir: /nowhere\n").unwrap();
    assert_eq!(
        broker.repo_handle().registration_lock_reason(&stray),
        Err(())
    );
}

/// A pass too short to list checkouts reads the count `start` recorded:
/// at 861 of 900 it is under pressure, which it used to report as none.
#[test]
fn a_short_pass_sees_capacity_pressure_from_the_recorded_count() {
    let (_owner, _storage, broker) = landed_lane_fixture(None);
    let short = || Some(Instant::now() + Duration::from_millis(200));
    assert!(
        !broker.checkout_capacity_pressure(short()),
        "nothing recorded"
    );
    broker.record_checkout_usage(861, 900);
    assert!(broker.checkout_capacity_pressure(short()));
    assert!(broker.recorded_checkout_capacity_pressure());
    broker.record_checkout_usage(600, 900);
    assert!(!broker.checkout_capacity_pressure(short()));
    // A stale count is not evidence.
    let stale = serde_json::json!({
        "count": 861,
        "maximum": 900,
        "at_ms": now_ms() - CHECKOUT_USAGE_MAX_AGE_MS - 1,
    })
    .to_string();
    broker
        .store_ref()
        .meta_set(CHECKOUT_USAGE_KEY, &stale)
        .unwrap();
    assert!(!broker.checkout_capacity_pressure(short()));
    assert!(!broker.recorded_checkout_capacity_pressure());
}
