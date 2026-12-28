//! The share of a pass each lane gets, and what removal leaves behind.

use super::*;

/// `finish` walks the checkout for the size it reports before it takes
/// the repository-wide lifecycle claim, so no other session's start,
/// finish or cleanup waits on the walk, and still reports that size.
#[cfg(unix)]
#[test]
fn finish_sizes_the_checkout_before_taking_the_lifecycle_claim() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    let walks_at_claim = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = std::sync::Arc::clone(&walks_at_claim);
    broker.worktree_lifecycle_test_observer = Some(std::sync::Arc::new(move |_| {
        let counts = crate::phase_telemetry::active()
            .map(|recorder| recorder.totals().1)
            .unwrap_or_default();
        observed.lock().unwrap().push(
            counts
                .get("finish_size_walk_unlocked")
                .copied()
                .unwrap_or(0),
        );
    }));
    let recorder = crate::phase_telemetry::Recorder::default();
    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.finish(session.id).unwrap()
    };
    assert!(
        report.cleanup.completed && report.cleanup.worktree_removed,
        "{report:#?}"
    );
    assert!(
        report.cleanup.reclaimed_bytes > 0,
        "the walked size is still the reported one: {report:#?}"
    );
    let (_, counts) = recorder.totals();
    assert_eq!(
        counts.get("finish_size_walk_unlocked"),
        Some(&1),
        "{counts:?}"
    );
    let walks_at_claim = walks_at_claim.lock().unwrap();
    // The removal's claim is the last one finish takes.
    assert_eq!(
        walks_at_claim.last(),
        Some(&1),
        "the walk finished before the removal's lifecycle claim: {walks_at_claim:?}"
    );
}

/// The busiest repository's starvation: a retirement lap that uses every
/// millisecond it is given no longer leaves the removal lane nothing.
/// Before the lanes had shares, retirement ran to the pass deadline and
/// the planner deferred with `removed: []` and `kept: []`.
#[cfg(unix)]
#[test]
fn removal_keeps_its_share_when_retirement_exhausts_its_own() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, worktree) = closed_landed_checkout(&mut broker, "retirement exhausts its share");
    RETIREMENT_EXHAUSTS_ITS_SHARE.with(|flag| flag.set(true));
    let report =
        broker.auto_remove_disposable_checkouts(Some(Instant::now() + Duration::from_secs(30)));
    RETIREMENT_EXHAUSTS_ITS_SHARE.with(|flag| flag.set(false));
    let report = report.unwrap();
    assert!(
        report
            .retirement_deferred_reasons
            .iter()
            .any(|reason| matches!(
                reason,
                SessionRetirementDeferredReason::DeadlineExceeded { .. }
            )),
        "{report:#?}"
    );
    let lanes = report.lanes.expect("a maintenance pass reports its lanes");
    assert!(!lanes.capacity_pressure, "{lanes:?}");
    assert!(
        (14_000..=15_000).contains(&lanes.retirement_budget_ms),
        "retirement gets half of the pass: {lanes:?}"
    );
    assert!(lanes.removal_budget_ms > 0, "{lanes:?}");
    assert!(lanes.removal_examined >= 1, "{lanes:?}");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!worktree.exists(), "the closed landed checkout is removed");
}

/// The removal lane removes the artifact-use layout of the checkout it
/// removed in the same step, once nothing is left in its marker directory.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_removal_lane_removes_the_artifact_use_layout_of_the_checkout_it_removed() {
    // Git only: a jj-colocated checkout keeps `.jj/` as unknown ignored
    // content on machines that have jj installed.
    let (_owner, _storage, mut broker) = landed_lane_fixture(Some("[vcs]\nbackend = \"git\"\n"));
    let (session, worktree) =
        closed_landed_checkout(&mut broker, "removal lane removes the layout");
    let runtime = broker
        .main_root()
        .join(".aethyme")
        .join("run")
        .join("artifact-use");
    drop(
        crate::file_lock::artifact_use::begin_artifact_use(
            broker.main_root(),
            &worktree,
            session.id,
            "test:finished-removal-lane-gate",
        )
        .unwrap(),
    );
    for entry in std::fs::read_dir(
        std::fs::read_dir(&runtime)
            .unwrap()
            .find_map(|entry| {
                let path = entry.unwrap().path();
                path.to_string_lossy().ends_with(".markers").then_some(path)
            })
            .unwrap(),
    )
    .unwrap()
    {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    assert!(std::fs::read_dir(&runtime).unwrap().count() > 0);

    // Retirement uses up its share, so the removal lane removes it.
    RETIREMENT_EXHAUSTS_ITS_SHARE.with(|flag| flag.set(true));
    let report =
        broker.auto_remove_disposable_checkouts(Some(Instant::now() + Duration::from_secs(30)));
    RETIREMENT_EXHAUSTS_ITS_SHARE.with(|flag| flag.set(false));
    let report = report.unwrap();
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!worktree.exists());
    let left: Vec<_> = std::fs::read_dir(&runtime)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "layout left behind: {left:?}");
}

/// A selection that runs to its deadline still leaves the apply step
/// time: before the removal lane held part of its budget back, apply's
/// path verification found the deadline already expired and the pass
/// deferred every checkout it had selected, removing none.
#[cfg(unix)]
#[test]
fn a_selection_that_uses_its_whole_share_still_removes() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (_session, worktree) = closed_landed_checkout(&mut broker, "selection exhausts its share");
    SELECTION_EXHAUSTS_ITS_SHARE.with(|flag| flag.set(true));
    let report =
        broker.auto_remove_disposable_checkouts(Some(Instant::now() + Duration::from_secs(8)));
    SELECTION_EXHAUSTS_ITS_SHARE.with(|flag| flag.set(false));
    let report = report.unwrap();
    let lanes = report.lanes.expect("a maintenance pass reports its lanes");
    assert_eq!(lanes.removal_selected, 1, "{report:#?}");
    assert!(lanes.removal_apply_reserve_ms > 0, "{lanes:?}");
    assert_eq!(report.removed.len(), 1, "{report:#?}");
    assert!(!worktree.exists(), "the selected checkout is removed");
}

#[test]
fn lane_shares_give_removal_the_larger_part_under_capacity_pressure() {
    use std::time::{Duration, Instant};
    let started = Instant::now();
    let end = started + Duration::from_secs(40);
    assert_eq!(
        lane_deadline(started, Some(end), retirement_share(false)),
        Some(started + Duration::from_secs(20))
    );
    assert_eq!(
        lane_deadline(started, Some(end), retirement_share(true)),
        Some(started + Duration::from_secs(10))
    );
    assert_eq!(lane_deadline(started, None, retirement_share(true)), None);
}

#[test]
fn keep_reasons_have_stable_codes() {
    for (reason, code) in [
        (
            "ignored content requires explicit cleanup: ignored path cache/ is not a recognised build-output directory",
            "ignored_content",
        ),
        (
            "changed before removal: 2 uncommitted or untracked path(s), first: a.txt",
            "uncommitted_changes",
        ),
        (
            "session 7 is within the 24 hour closed-worktree grace period",
            "in_grace",
        ),
        (
            "session 7 is still open (active) in this worktree",
            "session_open",
        ),
        (
            "commits are not contained in the remote default branch",
            "not_contained",
        ),
        (
            "no matching spawn-time worktree instance witness",
            "ownership_unproven",
        ),
        ("something new", "other"),
    ] {
        assert_eq!(kept_reason_code(reason), code, "{reason}");
    }
    let mut report = AutoCleanupReport {
        kept: vec![AutoKeptCheckout {
            reason: "pinned by [cleanup] keep".into(),
            ..Default::default()
        }],
        ..AutoCleanupReport::default()
    };
    report.assign_kept_codes();
    assert_eq!(report.kept[0].code, "pinned");
}
