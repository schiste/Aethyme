//! Pins on commits only a retired checkout held.

use super::*;

/// A detached HEAD's commit is pinned even when the worktree has no
/// HEAD reflog, and the missing reflog is recorded.
#[test]
fn a_detached_head_without_a_reflog_is_pinned() {
    let (_owner, _storage, mut broker) = fixture();
    let mut detached = String::new();
    let (session, worktree) = closed(&mut broker, "detached no reflog", |worktree| {
        git(worktree, &["checkout", "-q", "--detach"]);
        std::fs::write(worktree.join("detached.txt"), "only HEAD\n").unwrap();
        git(worktree, &["add", "detached.txt"]);
        git(worktree, &["commit", "-qm", "detached work"]);
        detached = git(worktree, &["rev-parse", "HEAD"]).trim().to_string();
    });
    let git_dir = crate::git::checked_worktree_git_dir(&worktree)
        .unwrap()
        .unwrap();
    std::fs::remove_file(git_dir.join("logs/HEAD")).unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker
            .pin_reflog_only_commits(session.id, &worktree)
            .unwrap();
    }
    assert_eq!(
        recorder
            .totals()
            .1
            .get("checkout_trash_worktree_reflog_missing")
            .copied(),
        Some(1)
    );
    git(
        broker.main_root(),
        &[
            "rev-parse",
            "--verify",
            &format!("refs/aethyme/retired/{}/{detached}", session.id),
        ],
    );
}

/// A retired-commit pin expires once another ref holds its commit, is
/// counted in status meanwhile, and is never pruned otherwise.
#[test]
fn retired_commit_pins_expire_only_when_held_elsewhere_or_old() {
    let (_owner, _storage, mut broker) = fixture();
    let mut lost = String::new();
    let (session, worktree) = closed(&mut broker, "pinned", |worktree| {
        std::fs::write(worktree.join("work.txt"), "only in the reflog\n").unwrap();
        git(worktree, &["add", "work.txt"]);
        git(worktree, &["commit", "-qm", "soon unreachable"]);
        lost = git(worktree, &["rev-parse", "HEAD"]).trim().to_string();
        git(worktree, &["reset", "-q", "--hard", "HEAD~1"]);
    });
    // Retirement leaves the pins to the snapshot now; the pins older
    // releases wrote are what this prunes.
    broker
        .pin_reflog_only_commits(session.id, &worktree)
        .unwrap();
    assert_eq!(run(&mut broker).retired_clean, 1);
    let pin = format!("refs/aethyme/retired/{}/{lost}", session.id);
    let root = broker.main_root().to_path_buf();
    assert_eq!(
        broker.prune_retired_pins().unwrap(),
        1,
        "kept while only it holds the commit"
    );
    assert_eq!(broker.checkout_retirement_progress().retired_pins, 1);
    let view = broker.status(crate::clock::epoch_ms()).unwrap();
    assert!(
        view.advice
            .iter()
            .any(|advice| advice.id == "cleanup.retired-pins")
    );

    // Another local branch (a session's, deleted later) is not enough.
    git(&root, &["branch", "keeps-it-for-now", &lost]);
    assert_eq!(broker.prune_retired_pins().unwrap(), 1);
    assert!(git_status(&root, &["rev-parse", "--verify", &pin]));
    // A remote-tracking ref holds it: the pin expires.
    git(
        &root,
        &["update-ref", "refs/remotes/origin/keeps-it", &lost],
    );
    assert_eq!(broker.prune_retired_pins().unwrap(), 0);
    assert!(!git_status(&root, &["rev-parse", "--verify", &pin]));
}

/// Pins are checked a bounded number per run, from a cursor: every pin
/// is reached across runs.
#[test]
fn retired_pins_are_checked_in_bounded_batches() {
    let (_owner, _storage, broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let base = git(&root, &["rev-parse", "origin/main"]).trim().to_string();
    for session in [901, 902, 903] {
        git(
            &root,
            &[
                "update-ref",
                &format!("refs/aethyme/retired/{session}/{base}"),
                &base,
            ],
        );
    }
    assert_eq!(
        broker.prune_retired_pins().unwrap(),
        1,
        "two checked this run"
    );
    assert_eq!(
        broker.prune_retired_pins().unwrap(),
        0,
        "the cursor reaches the third"
    );
}

/// Expiring retired-commit pins runs at most every half hour (it used
/// its whole 20 s budget on every run), and a closed backlog of 50 or
/// more checkouts gives the closed lap a 45 s floor instead of 20 s.
#[test]
fn pin_expiry_is_paced_and_a_closed_backlog_widens_the_lap() {
    let now = 1_800_000_000_000_i64;
    assert!(retire_pin_prune_due(None, now));
    assert!(!retire_pin_prune_due(Some(now - 60_000), now));
    assert!(retire_pin_prune_due(
        Some(now - RETIRE_PIN_PRUNE_INTERVAL_MS),
        now
    ));
    assert!(
        retire_pin_prune_due(Some(now + 60_000), now),
        "clock went back"
    );
    assert_eq!(closed_lap_floor(0), RETIRE_LAP_MIN_SHARE);
    assert_eq!(closed_lap_floor(49), RETIRE_LAP_MIN_SHARE);
    assert_eq!(closed_lap_floor(313), RETIRE_LAP_BACKLOG_MIN_SHARE);
}

/// A second retirement run within the interval does not expire pins
/// again.
#[test]
fn a_second_run_within_the_interval_skips_pin_expiry() {
    let (_owner, _storage, mut broker) = fixture();
    let _first = run(&mut broker);
    let stamped = broker
        .store_ref()
        .meta_get(CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY)
        .unwrap()
        .expect("the first run expired pins and stamped it");
    let _second = run(&mut broker);
    assert_eq!(
        broker
            .store_ref()
            .meta_get(CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY)
            .unwrap()
            .as_deref(),
        Some(stamped.as_str()),
        "not expired again within the interval"
    );
}
