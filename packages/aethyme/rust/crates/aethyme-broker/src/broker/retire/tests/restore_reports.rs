//! What a restore reports when it is incomplete.

use super::*;

/// A restore whose cleanup fails leaves nothing at the session's path
/// (it was built at a sibling staging path) and a marker that refuses
/// any reuse there until the leftovers are removed.
#[test]
fn a_failed_restore_whose_undo_fails_blocks_reuse_until_resolved() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, worktree, _) = retired_with_archive(&mut broker, "failed undo");
    crate::cleanup_resolve::FAIL_AFTER_ADD_FOR_TEST.with(|cell| cell.set(true));
    crate::cleanup_resolve::FAIL_UNDO_FOR_TEST.with(|cell| cell.set(true));
    let failed = broker.recreate_retired_checkout(&worktree);
    crate::cleanup_resolve::FAIL_AFTER_ADD_FOR_TEST.with(|cell| cell.set(false));
    crate::cleanup_resolve::FAIL_UNDO_FOR_TEST.with(|cell| cell.set(false));
    let error = failed
        .expect_err("the injected failure refuses")
        .to_string();
    assert!(error.contains("could not be removed"), "{error}");
    // The session's path holds no partial tree: the tombstone is back.
    assert!(crate::broker::tombstone::is_checkout_tombstone(&worktree));
    let staging = crate::cleanup_resolve::restore_staging_path(&worktree);
    assert!(
        staging.join(".git").exists(),
        "the partial checkout is aside"
    );
    assert!(crate::cleanup_resolve::restore_incomplete(&worktree));
    // Reuse is refused while the marker is there.
    let refused = broker
        .recreate_retired_checkout(&worktree)
        .expect_err("an incomplete restore blocks reuse")
        .to_string();
    assert!(refused.contains("did not complete"), "{refused}");
    // Resolved by hand: the next reuse restores.
    git(
        broker.main_root(),
        &["worktree", "remove", "--force", &staging.to_string_lossy()],
    );
    std::fs::remove_file(crate::cleanup_resolve::restore_incomplete_marker(&worktree)).unwrap();
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert!(worktree.join("notes.txt").is_file());
    assert!(!crate::cleanup_resolve::restore_incomplete(&worktree));
}

/// After a restore the session's preparation reads stale, the session
/// gets the same session-scoped blocker as an idle strip, and the
/// command's output names the prepare command.
#[test]
fn a_restore_leaves_the_prepare_signal_and_next_action() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "restore prepares", |worktree| {
        std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
        std::fs::write(
            worktree.join(".aethyme/prepare.toml"),
            "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
                 inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
                 required_for_hooks = false\n",
        )
        .unwrap();
        git(worktree, &["add", "-f", ".aethyme/prepare.toml"]);
        git(
            worktree,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-qm",
                "declare preparation",
            ],
        );
        std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
    });
    let report = archive_run(&mut broker);
    assert_eq!(report.retired_archived, 1, "{report:#?}");
    crate::broker::take_last_checkout_restore();
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    let restored = crate::broker::take_last_checkout_restore().expect("a restore report");
    let command = format!("aethyme broker submit prepare --session {}", session.id);
    assert_eq!(restored.next_action.as_deref(), Some(command.as_str()));
    assert!(
        restored.lines().iter().any(|line| line.contains(&command)),
        "{:?}",
        restored.lines()
    );
    assert!(crate::preparation::stripped_since_prepared(
        broker.main_root(),
        session.id
    ));
}

/// When the branch moved after the archive was written, the restored
/// checkout is detached at the archived HEAD and the command's output
/// says so, with the branch tip and the commands to reconcile.
#[test]
fn a_restore_onto_a_moved_branch_reports_the_detached_checkout() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree, head) = retired_with_archive(&mut broker, "moved branch");
    let elsewhere = git(broker.main_root(), &["rev-parse", "HEAD"])
        .trim()
        .to_string();
    assert_ne!(elsewhere, head);
    git(
        broker.main_root(),
        &["branch", "-f", &session.branch, &elsewhere],
    );
    crate::broker::take_last_checkout_restore();
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
    let restored = crate::broker::take_last_checkout_restore().expect("a restore report");
    let detached = restored.detached.clone().expect("detached");
    assert_eq!(detached.branch_tip, elsewhere);
    assert_eq!(detached.archived_head, head);
    assert!(detached.reconcile_command.contains("switch -c"));
    let lines = restored.lines();
    assert!(lines[0].contains("DETACHED"), "{lines:?}");
    let value = serde_json::to_value(&restored).unwrap();
    assert_eq!(value["detached"]["branch_tip"], elsewhere.as_str());
}
