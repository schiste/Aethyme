//! The hold on heavy lanes after a boot.

use super::*;

#[test]
fn the_post_boot_hold_override_only_shortens_it() {
    assert_eq!(
        artifact_worker_post_boot_hold(None),
        ARTIFACT_WORKER_POST_BOOT_HOLD
    );
    assert_eq!(
        artifact_worker_post_boot_hold(Some("1500")),
        Duration::from_millis(1500)
    );
    assert_eq!(artifact_worker_post_boot_hold(Some("0")), Duration::ZERO);
    assert_eq!(
        artifact_worker_post_boot_hold(Some("86400000")),
        ARTIFACT_WORKER_POST_BOOT_HOLD,
        "the override never lengthens the hold"
    );
    assert_eq!(
        artifact_worker_post_boot_hold(Some("soon")),
        ARTIFACT_WORKER_POST_BOOT_HOLD
    );
    assert_eq!(
        post_boot_hold_remaining(
            Some(Duration::from_secs(60)),
            ARTIFACT_WORKER_POST_BOOT_HOLD
        ),
        Some(ARTIFACT_WORKER_POST_BOOT_HOLD - Duration::from_secs(60))
    );
    assert_eq!(
        post_boot_hold_remaining(
            Some(ARTIFACT_WORKER_POST_BOOT_HOLD + Duration::from_secs(1)),
            ARTIFACT_WORKER_POST_BOOT_HOLD
        ),
        None
    );
    assert_eq!(
        post_boot_hold_remaining(
            Some(Duration::from_secs(1)),
            artifact_worker_post_boot_hold(Some("0"))
        ),
        None,
        "a zero override turns the hold off"
    );
    assert_eq!(
        post_boot_hold_remaining(None, ARTIFACT_WORKER_POST_BOOT_HOLD),
        None,
        "an unknown uptime skips the hold"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_post_boot_hold_defers_compaction_and_keeps_its_request() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "post boot hold");
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    broker
        .store()
        .request_closed_spawned_checkout_compactions(&[session_id], 0, now_ms())
        .unwrap();
    assert!(broker.compact_checkout_work_due(now_ms()).unwrap());

    POST_BOOT_UPTIME_FOR_TEST.with(|uptime| uptime.set(Some(Duration::from_secs(60))));
    let remaining = artifact_worker_post_boot_hold_now().expect("one minute after boot");
    assert!(remaining > Duration::from_secs(8 * 60), "{remaining:?}");
    broker
        .hold_heavy_artifact_worker_lanes_after_boot(remaining, None, true, false)
        .unwrap();

    assert!(
        !broker.compact_checkout_work_due(now_ms()).unwrap(),
        "compaction is not due until the hold ends"
    );
    assert!(
        broker.compact_checkout_work_pending().unwrap(),
        "the compaction request stays durable"
    );
    assert!(worktree.exists(), "nothing is removed during the hold");
    assert!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            .unwrap()
            .is_some_and(|status| status.starts_with("post_boot_hold")),
    );

    POST_BOOT_UPTIME_FOR_TEST.with(|uptime| {
        uptime.set(Some(
            ARTIFACT_WORKER_POST_BOOT_HOLD + Duration::from_secs(1),
        ))
    });
    assert_eq!(artifact_worker_post_boot_hold_now(), None);
}

/// The hold seen through the worker lanes: with compaction and steady
/// removal due one minute after boot, the run defers both (a retry at
/// the end of the hold), never enters the compaction pass, and removes
/// nothing.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_worker_lanes_hold_compaction_and_removal_after_boot() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "held by the lanes");
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = true\nstrict = false\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    broker
        .store()
        .request_closed_spawned_checkout_compactions(&[session_id], 0, now_ms())
        .unwrap();
    assert!(broker.compact_checkout_work_due(now_ms()).unwrap());

    WORKER_LANE_GATES_OPEN_FOR_TEST.with(|open| open.set(true));
    POST_BOOT_UPTIME_FOR_TEST.with(|uptime| uptime.set(Some(Duration::from_secs(60))));
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    let started = now_ms();
    let result = broker.run_artifact_sweep_recovery_worker_lanes();
    drop(installed);
    WORKER_LANE_GATES_OPEN_FOR_TEST.with(|open| open.set(false));
    result.unwrap();

    let counts = recorder.totals().1;
    assert_eq!(
        counts.get("artifact_worker_post_boot_hold"),
        Some(&1),
        "{counts:?}"
    );
    assert_eq!(
        counts.get("artifact_worker_compact_checkout_pass"),
        None,
        "the compaction lane never ran: {counts:?}"
    );
    assert_eq!(counts.get("auto_compact_cohort_index"), None, "{counts:?}");
    assert!(worktree.exists(), "nothing is removed during the hold");
    assert!(broker.compact_checkout_work_pending().unwrap());
    assert!(!broker.compact_checkout_work_due(now_ms()).unwrap());
    let retry_at = broker
        .store()
        .next_pending_checkout_compaction_at()
        .unwrap()
        .unwrap();
    let wait = retry_at - started;
    assert!(
        (8 * 60_000..=9 * 60_000 + 5_000).contains(&wait),
        "due again when the nine minutes left of the hold end: {wait}"
    );
}
