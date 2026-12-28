use super::*;

mod abandon;
mod broker_worktree_checks;
mod cleanup_wake;
mod close;
mod delivery_retry;
mod entry;
mod finish_cleanup_removal;
mod handoff_lookup;
mod head_delivery_checks;
mod landed_queue_records;
mod landing_checks;
mod lease_holder;
mod ownership_paths;
mod pool_ownership;
mod queue_blockers;
mod report_facts;
mod report_records;

use cleanup_wake::checkout_cleanup_request_policy_for;
use cleanup_wake::finish_retention_warning;
use ownership_paths::canonical_path_or_missing;
use ownership_paths::ownership_inspection_error;

/// Bound on the ownership re-proof `finish` makes before recording its
/// recovery proof when no landing deadline is set.
const FINISH_REPROOF_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// The longest `finish` walks a checkout to report the bytes its removal
/// reclaims.
const FINISH_SIZE_WALK_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// The most commits the submission plan may walk, in either direction
/// between the integration branch and a session HEAD, when `finish` only
/// wants a count of unsubmitted commits.
pub(super) const HEAD_DELIVERY_PLAN_WALK_BOUND: u64 = 1_024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CheckoutCleanupRequestPolicy {
    pub(super) grace_hours: u32,
    pub(super) compact_checkout: bool,
}

/// What [`Broker::head_delivery`] found for one session HEAD.
pub(crate) struct HeadDelivery<'q> {
    /// The queue row recorded for exactly this HEAD.
    pub(crate) latest_for_head: Option<&'q MergeQueueEntry>,
    /// The queue row for this HEAD, else the session's latest one.
    pub(crate) visible_entry: Option<&'q MergeQueueEntry>,
    pub(crate) representation: Option<SessionRepresentation>,
    pub(crate) on_remote_default: bool,
    /// The fetched default branch holds this head's work, in a repository
    /// that does not promote: a merged pull request, whatever its style.
    pub(crate) default_landing: Option<DefaultBranchLanding>,
    /// Promoted, represented, or already on the remote default branch.
    pub(crate) head_is_delivered: bool,
    /// Commits not represented on any delivery target; `finish` refuses
    /// while this is above zero.
    pub(crate) unsubmitted_commits: u64,
}

/// Where a session's work landed on the fetched default branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DefaultBranchLanding {
    /// The default branch, e.g. `origin/main`.
    pub(crate) reference: String,
    /// The default branch's commit the landing was judged against.
    pub(crate) tip: String,
    /// The commit that carried the work, when the evidence names one.
    pub(crate) landed_by: Option<String>,
}

#[cfg(test)]
mod checkout_cleanup_grace_tests {
    use super::*;

    #[test]
    fn a_held_gc_lock_reports_reclaim_as_deferred_not_skipped() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["commit", "-q", "--allow-empty", "-m", "fixture"],
        ] {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(root)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();

        let mut free = FinishCleanupReport::default();
        broker.wake_checkout_cleanup_after_close(1, &mut free);
        assert!(!free.reclaim_deferred);
        assert_eq!(free.reclaim_worker_pid, None);
        let json = serde_json::to_value(&free).unwrap();
        assert!(
            json.get("reclaim_deferred").is_none() && json.get("reclaim_worker_pid").is_none(),
            "absent unless deferred, so existing finish shapes are unchanged: {json}"
        );

        // A live process (this one) holds the GC lock, as the background
        // reclaim worker does while it runs.
        std::fs::write(
            root.join(".aethyme/gc.lock"),
            format!("{}\n", std::process::id()),
        )
        .unwrap();
        let mut held = FinishCleanupReport::default();
        broker.wake_checkout_cleanup_after_close(1, &mut held);
        assert!(held.reclaim_deferred);
        assert_eq!(held.reclaim_worker_pid, Some(i64::from(std::process::id())));
        let json = serde_json::to_value(&held).unwrap();
        assert_eq!(json["reclaim_deferred"], true);
        assert_eq!(json["reclaim_worker_pid"], i64::from(std::process::id()));
        assert_eq!(json["attempted"], false);
        let saved: FinishCleanupReport =
            serde_json::from_str(r#"{"requested":true,"kept":false,"attempted":false,"completed":false,"reclaimed_bytes":0,"worktree_removed":false,"branch_removed":false,"branch_ref":null,"branch_tip":null,"failure":null,"recovery_action":null}"#)
                .unwrap();
        assert!(
            !saved.reclaim_deferred,
            "saved reports without the field still load"
        );
    }

    #[test]
    fn close_scheduling_uses_compact_opt_in_without_lowering_archive_retention() {
        let mut retention = crate::RetentionPolicy::default();
        assert_eq!(retention.closed_worktree_grace_hours, 24);
        assert_eq!(
            checkout_cleanup_request_policy_for(SessionOrigin::Spawned, &retention, true),
            Some(CheckoutCleanupRequestPolicy {
                grace_hours: 24,
                compact_checkout: false,
            })
        );

        retention.compact_closed_worktrees = true;
        assert_eq!(
            checkout_cleanup_request_policy_for(SessionOrigin::Spawned, &retention, true),
            Some(CheckoutCleanupRequestPolicy {
                grace_hours: 24,
                compact_checkout: true,
            })
        );
        assert_eq!(retention.closed_worktree_grace_hours, 24);
        assert_eq!(
            checkout_cleanup_request_policy_for(SessionOrigin::Adopted, &retention, true),
            None
        );
        assert_eq!(
            checkout_cleanup_request_policy_for(SessionOrigin::Spawned, &retention, false),
            None
        );

        retention.auto_cleanup_worktrees_on_finish = false;
        assert_eq!(
            checkout_cleanup_request_policy_for(SessionOrigin::Spawned, &retention, true),
            None
        );
    }
}

#[cfg(test)]
mod abandon_under_submission_tests {
    use super::*;

    fn git(repo: &std::path::Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A resubmission plans for minutes before it replaces the rejected
    /// entry. An abandon in that time would close the session under it, so
    /// the running submit itself refuses, and nothing is recorded.
    #[test]
    fn abandon_refuses_while_a_submit_that_has_no_entry_yet_is_running() {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
        git(&root, &["add", ".gitignore"]);
        git(&root, &["commit", "-qm", "fixture"]);
        aethyme_testkit::ensure_origin(&root);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let session = broker.start_worktree("resubmitting", None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        std::fs::write(worktree.join("work.txt"), "work\n").unwrap();
        git(&worktree, &["add", "work.txt"]);
        git(&worktree, &["commit", "-qm", "work"]);
        let head = GitRepo::discover(&worktree).unwrap().head_commit().unwrap();
        let base = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let entry = broker.store().submit(session.id, &head, &base).unwrap();
        broker
            .store()
            .set_merge_status(entry.id, MergeStatus::Rejected, None, None)
            .unwrap();
        let keep = FinishOptions {
            keep_worktree: true,
        };
        let abandoned = |broker: &mut Broker| {
            broker
                .store()
                .events_after(0, i64::MAX)
                .unwrap()
                .iter()
                .filter(|event| event.kind == crate::events::BROKER_SESSION_ABANDONED_UNPUSHED)
                .count()
        };
        let submit = crate::file_lock::ExclusiveFileLock::for_submission(
            &broker.main_root_path(),
            session.id,
        )
        .unwrap();

        let refused = broker
            .finish_abandoning_unpushed(session.id, keep, "not needed")
            .unwrap();

        assert_eq!(refused.status, FinishStatus::Blocked, "{refused:#?}");
        assert!(
            refused.warnings.contains(
                &"a submission is running for this session, and --abandon does not close under \
                  it; wait for it to end, then abandon"
                    .to_string()
            ),
            "{refused:#?}"
        );
        assert_eq!(
            refused.next_commands,
            [
                "aethyme broker advanced queue".to_string(),
                format!(
                    "aethyme broker finish --session {} --abandon --reason \"<why>\"",
                    session.id
                ),
            ]
        );
        assert_eq!(abandoned(&mut broker), 0);

        // Control: the submit ended, and its entry is still the rejected one.
        drop(submit);
        let closed = broker
            .finish_abandoning_unpushed(session.id, keep, "not needed")
            .unwrap();
        assert_eq!(closed.status, FinishStatus::Closed, "{closed:#?}");
        assert_eq!(abandoned(&mut broker), 1);
    }
}
