//! Retiring at close, and recreating a retired checkout.

use super::*;

/// An automatic close with time left retires the checkout inline.
#[test]
fn a_close_with_time_left_retires_inline() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "inline", |_| {});
    broker.retire_inline_after_close(session.id, Some(Instant::now() + Duration::from_secs(600)));
    assert!(retired_away(&worktree));
    assert!(is_cleaned(&broker, session.id));
}

/// `start --reuse` on a retired checkout recreates it from the session
/// branch; one with archived leftovers is restored from its archive.
#[test]
fn a_retired_checkout_is_recreated_for_reuse() {
    let (_owner, _storage, mut broker) = fixture();
    broker
        .store_ref()
        .meta_set(crate::broker::retire_deadline::FORCE_ENABLED_KEY, "true")
        .unwrap();
    let (clean, clean_path) = closed(&mut broker, "reuse clean", |_| {});
    let (dirty, dirty_path) = closed(&mut broker, "reuse dirty", |worktree| {
        std::fs::write(worktree.join("notes.txt"), "leftover\n").unwrap();
    });
    let report = run(&mut broker);
    assert_eq!(report.retired_clean, 2, "{report:#?}");
    assert!(is_cleaned(&broker, clean.id) && is_cleaned(&broker, dirty.id));

    assert!(broker.recreate_retired_checkout(&clean_path).unwrap());
    assert!(clean_path.join("base.txt").exists());
    assert!(broker.recreate_retired_checkout(&dirty_path).unwrap());
    assert_eq!(
        std::fs::read_to_string(dirty_path.join("notes.txt")).unwrap(),
        "leftover\n"
    );
    // Idempotent: a checkout that is back is left alone.
    assert!(!broker.recreate_retired_checkout(&dirty_path).unwrap());
}

/// Recreating a retired checkout takes the lifecycle claim: while
/// another holder has it, nothing is created.
#[test]
fn recreating_a_retired_checkout_takes_the_lifecycle_claim() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, path) = closed(&mut broker, "claimed", |_| {});
    assert_eq!(run(&mut broker).retired_clean, 1);
    let held = broker
        .try_claim_worktree_lifecycle("retire")
        .unwrap()
        .unwrap();
    let error = broker
        .recreate_retired_checkout(&path)
        .unwrap_err()
        .to_string();
    assert!(error.contains("lifecycle"), "{error}");
    assert!(!path.exists());
    drop(held);
    assert!(broker.recreate_retired_checkout(&path).unwrap());
}

/// Inline retirement at close takes only the clean path: a checkout that
/// needs an archive is left to the lane.
#[test]
fn inline_retirement_leaves_a_dirty_checkout_to_the_lane_until_enforcement() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "needs an archive", |worktree| {
        std::fs::write(worktree.join("notes.txt"), "leftover\n").unwrap();
    });
    broker
        .store_ref()
        .meta_set(crate::broker::retire_deadline::FORCE_ENABLED_KEY, "false")
        .unwrap();
    broker.retire_inline_after_close(session.id, Some(Instant::now() + Duration::from_secs(600)));
    assert!(worktree.join("notes.txt").exists());
    assert!(!is_cleaned(&broker, session.id));
    assert!(archives(&broker, session.id).is_empty());
    assert_eq!(
        broker.checkout_retirement_keeps()[&session.id].reason,
        "would_remove_dirty"
    );
    assert!(worktree.join("notes.txt").exists());
}
