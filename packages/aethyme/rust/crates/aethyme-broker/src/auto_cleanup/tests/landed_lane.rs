//! Closing and removing sessions whose work landed.

use super::*;

#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
#[test]
fn landed_retirement_sweep_keeps_dirty_work_and_honors_opt_out() {
    for (dirty, disabled) in [(false, false), (true, false), (false, true)] {
        let (_owner, _storage, mut broker, session) = retirement_fixture();
        let root = broker.main_root().to_path_buf();
        let checkout = PathBuf::from(&session.worktree_path);
        let head = GitRepo::discover(&checkout).unwrap().head_commit().unwrap();
        git(&root, &["update-ref", "refs/remotes/origin/main", &head]);
        git(
            &root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        broker
            .store()
            .record_session_representation(&crate::types::NewSessionRepresentation {
                session_id: session.id,
                session_head: head.clone(),
                representing_commit: Some(head),
                representing_ref: "refs/remotes/origin/main".into(),
                discovery: crate::types::RepresentationDiscovery::MergeTime,
                pr_number: None,
                paths_json: "[]".into(),
                evidence: "fixture".into(),
            })
            .unwrap();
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
                Some(&crate::events::session_holder_bound_payload(
                    &holder, "fixture", None,
                )),
            )
            .unwrap();
        if disabled {
            std::fs::write(
                root.join(".aethyme/broker.toml"),
                "[retention]\nsession_abandoned_after_hours = 72\nsession_landed_after_hours = 0\n",
            )
            .unwrap();
        }
        if dirty {
            std::fs::write(checkout.join("untracked-work"), "preserve").unwrap();
        }
        let old_time = std::time::SystemTime::now() - Duration::from_secs(30 * 60 * 60);
        let old_ms = old_time
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let git_dir = crate::git::checked_worktree_git_dir(&checkout)
            .unwrap()
            .unwrap();
        for name in ["index", "HEAD"] {
            std::fs::OpenOptions::new()
                .write(true)
                .open(git_dir.join(name))
                .unwrap()
                .set_modified(old_time)
                .unwrap();
        }
        crate::worktree_status_activity::age_tree_for_test(&checkout, old_time);
        broker.store().connection().execute("UPDATE sessions SET created_at = ?1, updated_at = ?1, last_activity_at = ?1 WHERE id = ?2", rusqlite::params![old_ms, session.id]).unwrap();
        let summary = broker.retire_abandoned_sessions(None).unwrap();
        assert_eq!(summary.retired, usize::from(!dirty && !disabled));
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state
                == SessionCleanupState::Closed,
            !dirty && !disabled
        );
        if dirty {
            assert!(checkout.join("untracked-work").exists());
        }
    }
}

/// The busiest repository's backlog: a session whose pull request merged
/// and whose agent moved on is closed and its checkout removed by
/// unattended maintenance, by merge commit and by squash, with no
/// `finish`.
#[test]
fn maintenance_closes_and_removes_a_landed_session_without_finish() {
    for style in [
        aethyme_testkit::MergeStyle::MergeCommit,
        aethyme_testkit::MergeStyle::Squash,
    ] {
        let (_owner, _storage, mut broker) = landed_lane_fixture(None);
        let (session, worktree) =
            landed_lane_session(&mut broker, "landed by pull request", Some(style));
        record_merged_pull_request(&mut broker, session.id, 11);
        // Past the landed window, well inside the abandonment window.
        quiet_with_gone_holder(&mut broker, &session, 30);

        let report = broker.auto_cleanup_now(None).unwrap().unwrap();
        assert_eq!(report.landed_sessions_examined, 1, "{style:?}: {report:#?}");
        assert_eq!(report.landed_sessions_closed, 1, "{style:?}: {report:#?}");
        assert_eq!(report.sessions_retired, 1, "{style:?}: {report:#?}");
        assert!(report.landed_sessions_declined.is_empty(), "{report:#?}");
        assert_ne!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Open,
            "{style:?}"
        );
        // Removal is the existing whole-checkout lane; a later pass may be
        // the one that reaches the newly closed checkout.
        for _ in 0..2 {
            if !worktree.exists() {
                break;
            }
            broker.auto_cleanup_now(None).unwrap().unwrap();
        }
        assert!(
            !worktree.exists(),
            "{style:?}: the landed checkout is removed without finish"
        );
    }
}

/// Every proof the landed lane cannot make keeps the session and its
/// checkout, and is counted under its own reason.
#[test]
fn maintenance_keeps_landed_lane_sessions_it_cannot_prove_and_says_why() {
    type Case = (
        &'static str,
        Option<&'static str>,
        fn(&mut crate::Broker) -> (crate::Session, PathBuf),
    );
    fn dirty(broker: &mut crate::Broker) -> (crate::Session, PathBuf) {
        let (session, worktree) = landed_lane_session(
            broker,
            "dirty after landing",
            Some(aethyme_testkit::MergeStyle::MergeCommit),
        );
        std::fs::write(worktree.join("unsaved.txt"), "keep me\n").unwrap();
        (session, worktree)
    }
    fn unmerged(broker: &mut crate::Broker) -> (crate::Session, PathBuf) {
        let (session, worktree) = landed_lane_session(
            broker,
            "open pull request",
            Some(aethyme_testkit::MergeStyle::MergeCommit),
        );
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO pull_request_session_links (repository, pr_number, session_id, linked_at, link_source) VALUES ('fixture', 21, ?1, 1, 'watch')",
                [session.id],
            )
            .unwrap();
        (session, worktree)
    }
    fn never_landed(broker: &mut crate::Broker) -> (crate::Session, PathBuf) {
        landed_lane_session(broker, "never landed", None)
    }
    fn follow_up_after_squash(broker: &mut crate::Broker) -> (crate::Session, PathBuf) {
        let (session, worktree) = landed_lane_session(
            broker,
            "squashed then continued",
            Some(aethyme_testkit::MergeStyle::Squash),
        );
        record_merged_pull_request(broker, session.id, 31);
        std::fs::write(worktree.join("follow-up.txt"), "only here\n").unwrap();
        git(&worktree, &["add", "follow-up.txt"]);
        git(&worktree, &["commit", "-qm", "follow-up after the squash"]);
        (session, worktree)
    }
    fn landed(broker: &mut crate::Broker) -> (crate::Session, PathBuf) {
        landed_lane_session(
            broker,
            "landed but removal disabled",
            Some(aethyme_testkit::MergeStyle::MergeCommit),
        )
    }
    fn spawned_process_alive(broker: &mut crate::Broker) -> (crate::Session, PathBuf) {
        let (session, worktree) = landed_lane_session(
            broker,
            "landed with its process running",
            Some(aethyme_testkit::MergeStyle::MergeCommit),
        );
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET pid = ?1 WHERE id = ?2",
                rusqlite::params![i64::from(std::process::id()), session.id],
            )
            .unwrap();
        (session, worktree)
    }
    let cases: [Case; 6] = [
        ("worktree_unclean", None, dirty),
        ("pull_request_unmerged", None, unmerged),
        ("no_landing_evidence", None, never_landed),
        ("not_landed", None, follow_up_after_squash),
        (
            "auto_remove_disabled",
            Some("[cleanup]\nauto_remove = false\n"),
            landed,
        ),
        ("process_alive", None, spawned_process_alive),
    ];
    for (reason, cleanup, make) in cases {
        let (_owner, _storage, mut broker) = landed_lane_fixture(cleanup);
        let (session, worktree) = make(&mut broker);
        quiet_with_gone_holder(&mut broker, &session, 30);

        let report = broker.auto_cleanup_now(None).unwrap().unwrap();

        assert_eq!(report.landed_sessions_examined, 1, "{reason}: {report:#?}");
        assert_eq!(report.landed_sessions_closed, 0, "{reason}: {report:#?}");
        assert_eq!(
            report.landed_sessions_declined.get(reason),
            Some(&1),
            "{reason}: {report:#?}"
        );
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Open,
            "{reason}"
        );
        assert!(worktree.exists(), "{reason}: the checkout is kept");
    }
}
