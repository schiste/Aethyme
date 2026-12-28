//! Work a merged pull request landed is delivered, whatever its merge style.
//!
//! In a repository that does not promote, the fetched default branch is the
//! only place work lands. A squash rewrites the session's commits, so only
//! their content reaches it; `finish` used to accept that content only behind
//! a promoted queue row or a hand-recorded representation, neither of which
//! such a repository ever produces, and blocked with advice that could not
//! resolve the state.

use std::path::{Path, PathBuf};
use std::process::Command;

mod common;

use aethyme_broker::{FinishOptions, FinishStatus, GcRowKind, MergeStatus, events};
use aethyme_testkit::MergeStyle;
use common::{FixtureRepository, open_fixture_repository_broker};

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A verify-only repository (the default) whose default branch is on a local
/// `origin` and authorizes pushing session branches.
fn fixture() -> (FixtureRepository, common::FixtureBroker) {
    let fixture = FixtureRepository::new();
    git(fixture.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(fixture.path().join("README.md"), "fixture\n").unwrap();
    std::fs::write(fixture.path().join("a.txt"), "a base\n").unwrap();
    std::fs::write(fixture.path().join("b.txt"), "b base\n").unwrap();
    std::fs::write(fixture.path().join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::create_dir_all(fixture.path().join(".aethyme")).unwrap();
    std::fs::write(
        fixture.path().join(".aethyme/config.toml"),
        "[delivery]\npush_session_branches = true\n",
    )
    .unwrap();
    git(fixture.path(), &["add", "-A"]);
    // `/.aethyme/` is ignored; the policy file is tracked on purpose.
    git(fixture.path(), &["add", "-f", ".aethyme/config.toml"]);
    git(fixture.path(), &["commit", "-qm", "init"]);
    aethyme_testkit::ensure_origin(fixture.path());
    let broker = open_fixture_repository_broker(&fixture).unwrap();
    (fixture, broker)
}

fn commit(worktree: &Path, file: &str, message: &str) {
    std::fs::write(worktree.join(file), format!("{message}\n")).unwrap();
    git(worktree, &["add", "-A"]);
    git(worktree, &["commit", "-qm", message]);
}

/// A session with one verified commit, landed by a pull request merged with
/// `style`. Returns the session id and its verified queue entry.
fn landed_session(broker: &mut common::FixtureBroker, style: MergeStyle) -> (i64, i64) {
    let session = broker.start_worktree("land by pull request", None).unwrap();
    let worktree = std::path::PathBuf::from(&session.worktree_path);
    commit(&worktree, "landed.txt", "landed work");
    let submitted = broker.submit(session.id).unwrap();
    assert_eq!(submitted.entry.status, MergeStatus::Verified);
    aethyme_testkit::land_as_pull_request(broker.main_root(), &session.branch, style);
    if style == MergeStyle::Squash {
        // "Delete branch on merge": the session head is now on no remote ref,
        // so only the default branch's content proves the work landed.
        aethyme_testkit::delete_remote_branch(broker.main_root(), &session.branch);
    }
    (session.id, submitted.entry.id)
}

fn keep() -> FinishOptions {
    FinishOptions {
        keep_worktree: true,
    }
}

#[test]
fn a_squash_merged_pull_request_finishes_the_session() {
    let (_fixture, mut broker) = fixture();
    let (session, entry) = landed_session(&mut broker, MergeStyle::Squash);

    let report = broker.finish_with_options(session, keep()).unwrap();

    assert_eq!(report.status, FinishStatus::Closed, "{report:#?}");
    assert!(report.closed);
    assert_eq!(report.unsubmitted_commits, 0, "{report:#?}");
    assert!(report.delivery.published, "{report:#?}");
    assert!(report.representation.is_none(), "no record was needed");
    assert!(
        !report
            .next_commands
            .iter()
            .any(|command| command.contains("representation")),
        "{report:#?}"
    );
    assert_eq!(
        broker.store().merge_queue_entry(entry).unwrap().status,
        MergeStatus::ExternallyLanded
    );
}

/// The pull request merged after the last fetch: `finish` fetches the default
/// branch itself instead of refusing work that already landed.
#[test]
fn a_merge_newer_than_the_last_fetch_finishes_the_session() {
    for style in [MergeStyle::Squash, MergeStyle::MergeCommit] {
        let (fixture, mut broker) = fixture();
        let before = git(fixture.path(), &["rev-parse", "origin/main"]);
        let (session, _) = landed_session(&mut broker, style);
        let merged = git(fixture.path(), &["rev-parse", "origin/main"]);
        assert_ne!(before, merged);
        git(
            fixture.path(),
            &["update-ref", "refs/remotes/origin/main", &before],
        );

        let report = broker.finish_with_options(session, keep()).unwrap();

        assert_eq!(report.status, FinishStatus::Closed, "{report:#?}");
        assert!(report.delivery.published, "{report:#?}");
        assert_eq!(
            git(fixture.path(), &["rev-parse", "origin/main"]),
            merged,
            "the fetch moved the tracking ref"
        );
    }
}

/// A merge commit already finished by ancestry; it must keep doing so, and
/// its verified entry becomes terminal too.
#[test]
fn a_merge_commit_pull_request_finishes_the_session() {
    let (_fixture, mut broker) = fixture();
    let (session, entry) = landed_session(&mut broker, MergeStyle::MergeCommit);

    let report = broker.finish_with_options(session, keep()).unwrap();

    assert_eq!(report.status, FinishStatus::Closed, "{report:#?}");
    assert!(report.delivery.published, "{report:#?}");
    assert_eq!(
        report.latest_queue_status,
        Some(MergeStatus::ExternallyLanded)
    );
    assert_eq!(
        broker.store().merge_queue_entry(entry).unwrap().status,
        MergeStatus::ExternallyLanded
    );
}

/// Work only partly on the default branch is not landed: finish still
/// refuses, names steps that can change that, and honours `--abandon`.
#[test]
fn work_partly_on_the_default_branch_blocks_with_a_resolvable_next_step() {
    let (_fixture, mut broker) = fixture();
    let (session, entry) = landed_session(&mut broker, MergeStyle::Squash);
    let worktree = std::path::PathBuf::from(broker.store().session(session).unwrap().worktree_path);
    commit(&worktree, "later.txt", "work after the merge");

    let blocked = broker.finish_with_options(session, keep()).unwrap();

    assert_eq!(blocked.status, FinishStatus::Blocked, "{blocked:#?}");
    assert!(!blocked.closed);
    assert!(blocked.unsubmitted_commits > 0, "{blocked:#?}");
    assert!(!blocked.delivery.published, "{blocked:#?}");
    assert_eq!(
        blocked.next_commands,
        vec![
            format!("aethyme broker push --session {session} --pr"),
            format!("aethyme broker finish --session {session} --abandon --reason \"<why>\""),
        ]
    );
    assert_eq!(
        broker.store().merge_queue_entry(entry).unwrap().status,
        MergeStatus::Verified,
        "nothing landed the current head, so its entry is not terminal"
    );

    let abandoned = broker
        .finish_abandoning_unpushed(session, keep(), "superseded by another change")
        .unwrap();
    assert_eq!(abandoned.status, FinishStatus::Closed, "{abandoned:#?}");
    assert!(abandoned.closed);
    let recorded = broker
        .store()
        .events_after(0, i64::MAX)
        .unwrap()
        .into_iter()
        .filter(|event| {
            event.kind == events::BROKER_SESSION_ABANDONED_UNPUSHED
                && event.session_id == Some(session)
        })
        .count();
    assert_eq!(recorded, 1, "the abandonment is recorded exactly once");
}

/// A verified entry used to stay verified forever, outside every retention
/// rule. Once finish makes it terminal, retention prunes it.
#[test]
fn a_landed_verified_entry_is_pruned_by_retention() {
    let (fixture, mut broker) = fixture();
    let (session, entry) = landed_session(&mut broker, MergeStyle::Squash);
    assert!(broker.finish_with_options(session, keep()).unwrap().closed);
    drop(broker);

    let database =
        rusqlite::Connection::open(fixture.path().join(aethyme_broker::BROKER_DB_RELPATH)).unwrap();
    database
        .execute(
            "UPDATE merge_queue SET created_at = 1, updated_at = 1 WHERE id = ?1",
            [entry],
        )
        .unwrap();
    drop(database);

    let mut broker = open_fixture_repository_broker(&fixture).unwrap();
    let plan = broker.gc_plan().unwrap();
    assert!(
        plan.rows
            .iter()
            .any(|row| row.kind == GcRowKind::MergeQueue && row.id == entry),
        "{:#?}",
        plan.rows
    );
}

/// A live session with one commit made by `edit`. Returns the session id,
/// its branch and its worktree.
fn session_with(
    broker: &mut common::FixtureBroker,
    edit: impl FnOnce(&Path),
) -> (i64, String, PathBuf) {
    let session = broker.start_worktree("pull request work", None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    edit(&worktree);
    git(&worktree, &["add", "-A"]);
    git(&worktree, &["commit", "-qm", "session work"]);
    (session.id, session.branch, worktree)
}

/// Squash-merge `branch` on the remote and delete it there, as a provider's
/// "delete branch on merge" does.
fn squash_land(broker: &common::FixtureBroker, branch: &str) {
    aethyme_testkit::land_as_pull_request(broker.main_root(), branch, MergeStyle::Squash);
    aethyme_testkit::delete_remote_branch(broker.main_root(), branch);
}

fn write(worktree: &Path, file: &str, text: &str) {
    std::fs::write(worktree.join(file), text).unwrap();
}

/// What must survive a refused finish: the worktree, the branch at the
/// session's head, and that head commit.
fn assert_nothing_lost(broker: &common::FixtureBroker, branch: &str, worktree: &Path, head: &str) {
    assert!(worktree.exists(), "the worktree must survive");
    assert_eq!(
        git(
            broker.main_root(),
            &["rev-parse", &format!("refs/heads/{branch}")]
        ),
        head,
        "the branch must still point at the session head"
    );
    git(
        broker.main_root(),
        &["cat-file", "-e", &format!("{head}^{{commit}}")],
    );
}

fn abandonments(broker: &mut common::FixtureBroker, session: i64) -> usize {
    broker
        .store()
        .events_after(0, i64::MAX)
        .unwrap()
        .into_iter()
        .filter(|event| {
            event.kind == events::BROKER_SESSION_ABANDONED_UNPUSHED
                && event.session_id == Some(session)
        })
        .count()
}

/// A squash landed c1 (A and B); c2 then restored B to its base content. The
/// net diff covers only A, which the squash holds, but c2 exists only in this
/// worktree: finish must refuse, and nothing may be cleaned up.
#[test]
fn a_follow_up_restoring_a_path_after_a_squash_blocks_and_loses_nothing() {
    let (_fixture, mut broker) = fixture();
    let (session, branch, worktree) = session_with(&mut broker, |worktree| {
        write(worktree, "a.txt", "a changed\n");
        write(worktree, "b.txt", "b changed\n");
    });
    squash_land(&broker, &branch);
    write(&worktree, "b.txt", "b base\n");
    git(&worktree, &["commit", "-qam", "restore b"]);
    let head = git(&worktree, &["rev-parse", "HEAD"]);

    let report = broker.finish(session).unwrap();
    assert_eq!(report.status, FinishStatus::Blocked, "{report:#?}");
    assert!(!report.cleanup.worktree_removed);
    assert_nothing_lost(&broker, &branch, &worktree, &head);
    assert!(
        broker.cleanup(session, false).is_err(),
        "cleanup must refuse the open session"
    );
    assert_nothing_lost(&broker, &branch, &worktree, &head);
}

/// The same with a deletion: c2 deletes a file c1 added.
#[test]
fn a_follow_up_deleting_an_added_file_after_a_squash_blocks_and_loses_nothing() {
    let (_fixture, mut broker) = fixture();
    let (session, branch, worktree) = session_with(&mut broker, |worktree| {
        write(worktree, "a.txt", "a changed\n");
        write(worktree, "new.txt", "added\n");
    });
    squash_land(&broker, &branch);
    git(&worktree, &["rm", "-q", "new.txt"]);
    git(&worktree, &["commit", "-qm", "drop the new file"]);
    let head = git(&worktree, &["rev-parse", "HEAD"]);

    let report = broker.finish(session).unwrap();
    assert_eq!(report.status, FinishStatus::Blocked, "{report:#?}");
    assert_nothing_lost(&broker, &branch, &worktree, &head);
}

/// One commit changes A and B; the default branch gained only A.
#[test]
fn a_commit_only_partly_on_the_default_branch_blocks() {
    let (fixture, mut broker) = fixture();
    let (session, branch, worktree) = session_with(&mut broker, |worktree| {
        write(worktree, "a.txt", "a changed\n");
        write(worktree, "b.txt", "b changed\n");
    });
    let head = git(&worktree, &["rev-parse", "HEAD"]);
    write(fixture.path(), "a.txt", "a changed\n");
    git(fixture.path(), &["commit", "-qam", "only a"]);
    git(fixture.path(), &["push", "-q", "origin", "main"]);
    git(fixture.path(), &["fetch", "-q", "origin"]);
    git(fixture.path(), &["remote", "set-head", "origin", "main"]);

    let report = broker.finish(session).unwrap();
    assert_eq!(report.status, FinishStatus::Blocked, "{report:#?}");
    assert_nothing_lost(&broker, &branch, &worktree, &head);
}

/// Commits that change nothing net are not a landing, even though the
/// default branch "holds" their empty content: they exist only here.
#[test]
fn a_no_net_change_session_is_not_landed() {
    let (_fixture, mut broker) = fixture();
    let (session, branch, worktree) = session_with(&mut broker, |worktree| {
        write(worktree, "a.txt", "a changed\n");
    });
    write(&worktree, "a.txt", "a base\n");
    git(&worktree, &["commit", "-qam", "back to base"]);
    let head = git(&worktree, &["rev-parse", "HEAD"]);

    let report = broker.finish(session).unwrap();
    assert_eq!(report.status, FinishStatus::Blocked, "{report:#?}");
    assert_nothing_lost(&broker, &branch, &worktree, &head);
}

/// A landed session still refuses while its worktree holds uncommitted or
/// untracked work.
#[test]
fn uncommitted_or_untracked_work_on_a_landed_session_still_blocks() {
    let (_fixture, mut broker) = fixture();
    let (session, branch, worktree) = session_with(&mut broker, |worktree| {
        write(worktree, "a.txt", "a changed\n");
    });
    squash_land(&broker, &branch);

    write(&worktree, "scratch.txt", "untracked\n");
    let untracked = broker.finish(session).unwrap();
    assert_eq!(untracked.status, FinishStatus::Blocked, "{untracked:#?}");
    assert!(
        untracked
            .dirty_paths
            .iter()
            .any(|path| path == "scratch.txt")
    );
    std::fs::remove_file(worktree.join("scratch.txt")).unwrap();

    write(&worktree, "b.txt", "uncommitted\n");
    let modified = broker.finish(session).unwrap();
    assert_eq!(modified.status, FinishStatus::Blocked, "{modified:#?}");
    assert!(modified.dirty_paths.iter().any(|path| path == "b.txt"));
    assert!(worktree.exists());
}

/// Without `keep_worktree`, a squash-landed session closes and its worktree
/// and branch are removed: the work is on the default branch.
#[test]
fn a_squash_landed_session_is_cleaned_up() {
    let (_fixture, mut broker) = fixture();
    let (session, branch, worktree) = session_with(&mut broker, |worktree| {
        write(worktree, "a.txt", "a changed\n");
    });
    squash_land(&broker, &branch);

    let report = broker.finish(session).unwrap();
    assert!(report.closed, "{report:#?}");
    if worktree.exists() {
        broker.cleanup(session, false).unwrap();
    }
    assert!(!worktree.exists(), "the landed worktree is removed");
    assert!(
        git(broker.main_root(), &["branch", "--list", &branch]).is_empty(),
        "the landed branch is removed"
    );
    assert_eq!(
        git(broker.main_root(), &["show", "origin/main:a.txt"]),
        "a changed"
    );
}

/// A deletion and a pure rename land and finish like any other change.
#[test]
fn deletion_and_rename_landings_finish() {
    let (_fixture, mut broker) = fixture();
    let (deleted, branch, _) = session_with(&mut broker, |worktree| {
        std::fs::remove_file(worktree.join("b.txt")).unwrap();
    });
    squash_land(&broker, &branch);
    let report = broker.finish_with_options(deleted, keep()).unwrap();
    assert_eq!(report.status, FinishStatus::Closed, "{report:#?}");

    let (renamed, branch, _) = session_with(&mut broker, |worktree| {
        git(worktree, &["mv", "a.txt", "c.txt"]);
    });
    squash_land(&broker, &branch);
    let report = broker.finish_with_options(renamed, keep()).unwrap();
    assert_eq!(report.status, FinishStatus::Closed, "{report:#?}");
}

/// `--abandon --reason` records nothing while a refusal (a running gate)
/// keeps the session open, and records exactly once when it closes.
#[test]
fn abandon_records_only_when_the_session_closes() {
    let (_fixture, mut broker) = fixture();
    let (session, _branch, worktree) = session_with(&mut broker, |worktree| {
        write(worktree, "a.txt", "a changed\n");
    });
    assert!(worktree.exists());
    let gates = broker.main_root().join(".aethyme/run/gates");
    std::fs::create_dir_all(&gates).unwrap();
    // An unreadable pid record counts as a running gate.
    let pidfile = gates.join(format!("{session}-tests.pid"));
    std::fs::write(&pidfile, "unreadable\n").unwrap();

    let refused = broker
        .finish_abandoning_unpushed(session, keep(), "no longer needed")
        .unwrap();
    assert_eq!(refused.status, FinishStatus::Blocked, "{refused:#?}");
    assert_eq!(abandonments(&mut broker, session), 0);

    std::fs::remove_file(&pidfile).unwrap();
    let closed = broker
        .finish_abandoning_unpushed(session, keep(), "no longer needed")
        .unwrap();
    assert_eq!(closed.status, FinishStatus::Closed, "{closed:#?}");
    assert_eq!(abandonments(&mut broker, session), 1);
}

/// The recorded abandonments of `session`, as their payloads.
fn abandonment_payloads(
    broker: &mut common::FixtureBroker,
    session: i64,
) -> Vec<serde_json::Value> {
    broker
        .store()
        .events_after(0, i64::MAX)
        .unwrap()
        .into_iter()
        .filter(|event| {
            event.kind == events::BROKER_SESSION_ABANDONED_UNPUSHED
                && event.session_id == Some(session)
        })
        .map(|event| serde_json::from_str(event.payload_json.as_deref().unwrap()).unwrap())
        .collect()
}

/// A session with one commit whose latest submission is `status`.
fn session_submitted_as(
    broker: &mut common::FixtureBroker,
    status: MergeStatus,
    details: Option<&str>,
) -> (i64, String, PathBuf, String, i64) {
    let (session, branch, worktree) = session_with(broker, |worktree| {
        write(worktree, "a.txt", "a changed\n");
    });
    let head = git(&worktree, &["rev-parse", "HEAD"]);
    let base = git(broker.main_root(), &["rev-parse", "HEAD"]);
    let entry = broker.store().submit(session, &head, &base).unwrap().id;
    broker
        .store()
        .set_merge_status(entry, status, None, details)
        .unwrap();
    (session, branch, worktree, head, entry)
}

/// A submission that settled without landing stops a plain finish and not an
/// explicit abandon, which records the work it leaves and keeps the branch.
#[test]
fn abandon_closes_over_a_settled_submission_and_records_the_work() {
    for (status, details) in [
        (MergeStatus::Conflict, None),
        (MergeStatus::Rejected, None),
        (MergeStatus::Submitted, Some("{\"deferred\":true}")),
    ] {
        let (_fixture, mut broker) = fixture();
        let (session, branch, worktree, head, entry) =
            session_submitted_as(&mut broker, status, details);

        let plain = broker.finish_with_options(session, keep()).unwrap();
        assert_eq!(plain.status, FinishStatus::Blocked, "{plain:#?}");
        assert!(
            plain
                .warnings
                .iter()
                .any(|warning| warning.starts_with(&format!("latest submit qid {entry} "))),
            "the submission is what blocks a plain finish: {plain:#?}"
        );
        assert_eq!(abandonment_payloads(&mut broker, session).len(), 0);

        let closed = broker
            .finish_abandoning_unpushed(session, keep(), "superseded elsewhere")
            .unwrap();

        assert_eq!(
            closed.status,
            FinishStatus::Closed,
            "a settled submission ({status:?}) does not stop an abandon: {closed:#?}"
        );
        assert_eq!(closed.latest_queue_entry_id, Some(entry));
        let recorded = abandonment_payloads(&mut broker, session);
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        assert_eq!(recorded[0]["head"], head.as_str());
        assert_eq!(recorded[0]["unpushed_commits"], 1);
        assert_eq!(recorded[0]["reason"], "superseded elsewhere");
        assert_nothing_lost(&broker, &branch, &worktree, &head);
    }
}

/// An entry still in flight keeps the session open under `--abandon`, records
/// nothing, and names a way out that works.
#[test]
fn abandon_refuses_a_submission_in_flight_and_names_the_way_out() {
    for status in [MergeStatus::Submitted, MergeStatus::Simulating] {
        let (_fixture, mut broker) = fixture();
        let (session, branch, worktree, head, entry) =
            session_submitted_as(&mut broker, status, None);

        let refused = broker
            .finish_abandoning_unpushed(session, keep(), "no longer needed")
            .unwrap();

        assert_eq!(refused.status, FinishStatus::Blocked, "{refused:#?}");
        assert!(!refused.closed);
        assert!(
            refused.warnings.contains(&format!(
                "queue entry {entry} is still {}, and --abandon does not close under a \
                 submission in flight; wait for it to settle, or, when no submit is running for \
                 this session any more, submit again to replace the entry, then abandon",
                status.as_str()
            )),
            "{refused:#?}"
        );
        assert_eq!(
            refused.next_commands,
            [
                "aethyme broker advanced queue".to_string(),
                format!("aethyme broker submit --session {session}"),
                format!("aethyme broker finish --session {session} --abandon --reason \"<why>\""),
            ]
        );
        assert_eq!(abandonment_payloads(&mut broker, session).len(), 0);
        assert_nothing_lost(&broker, &branch, &worktree, &head);

        // What the refusal says to do: submitting again settles the entry.
        let submitted = broker.submit(session).unwrap();
        assert_eq!(submitted.entry.status, MergeStatus::Verified);
        let closed = broker
            .finish_abandoning_unpushed(session, keep(), "no longer needed")
            .unwrap();
        assert_eq!(closed.status, FinishStatus::Closed, "{closed:#?}");
        assert_eq!(abandonment_payloads(&mut broker, session).len(), 1);
    }
}

/// `finish close --abandon` never read the submissions: it closes over a
/// conflicted one and records the work it leaves.
#[test]
fn close_with_abandon_closes_over_a_conflicted_submission() {
    let (_fixture, mut broker) = fixture();
    let (session, branch, worktree, head, _) =
        session_submitted_as(&mut broker, MergeStatus::Conflict, None);

    broker
        .close_abandoning_unpushed(session, "superseded elsewhere")
        .unwrap();

    assert!(broker.store().session(session).unwrap().status.is_closed());
    let recorded = abandonment_payloads(&mut broker, session);
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert_eq!(recorded[0]["head"], head.as_str());
    assert_nothing_lost(&broker, &branch, &worktree, &head);
}
