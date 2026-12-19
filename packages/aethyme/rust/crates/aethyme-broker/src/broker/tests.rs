use super::{
    DoctorRepairStatus, DoctorReport, RepairCommandOutput, VersionRepairReport,
    WORKTREE_CARGO_CONFIG, active_version_matches, execute_version_repair_steps,
    local_cli_repair_step_specs, slugify, write_worktree_build_defaults,
};
use crate::types::{MergeQueueEntry, Session, SessionOrigin, SessionStatus};
use crate::version::{BinaryBuild, VersionDriftReport, VersionDriftStatus};
use std::path::{Path, PathBuf};

mod start_reservation_lifecycle;
mod storage_context_startup;

#[test]
fn routine_inventory_zero_budget_is_incomplete_and_cannot_authorize_cleanup() {
    let repo = tempfile::tempdir().unwrap();
    for args in [
        vec!["init", "-q", "-b", "main"],
        vec!["config", "user.name", "Test"],
        vec!["config", "user.email", "test@example.com"],
        vec!["commit", "--allow-empty", "-qm", "init"],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(repo.path())
                .status()
                .unwrap()
                .success()
        );
    }
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let session = broker.start_worktree("retained", None).unwrap();
    broker
        .store()
        .set_session_status(session.id, SessionStatus::Closed, None)
        .unwrap();
    let (plan, deferred) = broker
        .cleanup_plan_observed_with_budget(std::time::Duration::ZERO)
        .unwrap();
    assert_eq!(deferred, 1);
    assert!(plan.digest.is_empty());
    assert!(plan.worktrees.is_empty());
    assert_eq!(plan.eligible_worktree_count, 0);
    assert!(std::path::Path::new(&session.worktree_path).exists());
}

#[test]
fn deadline_scoped_finish_skips_retention_audit_but_still_checks_dirty_target() {
    let (repo, _) = landing_fixture();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let target = broker.start_worktree("target", None).unwrap();
    let unrelated_retained = broker.start_worktree("unrelated-retained", None).unwrap();
    broker
        .store()
        .set_session_status(unrelated_retained.id, SessionStatus::Closed, None)
        .unwrap();
    let dirty_path = Path::new(&target.worktree_path).join("uncommitted.txt");
    std::fs::write(&dirty_path, "preserve this work\n").unwrap();

    let _deadline =
        crate::git::limit_git_until(std::time::Instant::now() + std::time::Duration::from_secs(30));
    let audit_called = std::cell::Cell::new(false);
    let report = broker
        .finish_with_options_inner_with_retention_audit(
            target.id,
            crate::FinishOptions::default(),
            None,
            |_, _| {
                audit_called.set(true);
                panic!("deadline-scoped finish must not inspect unrelated retained Git state");
            },
        )
        .unwrap();

    assert!(
        !audit_called.get(),
        "the advisory retention audit was invoked"
    );
    assert_eq!(report.status, crate::FinishStatus::Blocked);
    assert!(!report.closed, "dirty target work must remain open");
    assert!(
        report
            .dirty_paths
            .iter()
            .any(|path| path == "uncommitted.txt")
    );
    assert!(std::path::Path::new(&target.worktree_path).exists());
    assert_eq!(
        broker.store().session(target.id).unwrap().status,
        SessionStatus::Active
    );
    assert!(report.warnings.iter().any(|warning| {
        warning.contains("retention audit deferred") && warning.contains("aethyme broker gc plan")
    }));
}

#[test]
fn deadline_scoped_finish_closes_clean_target_without_touching_unrelated_retained_worktree() {
    let (repo, _) = landing_fixture();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let target = broker.start_worktree("target", None).unwrap();
    let unrelated_retained = broker.start_worktree("unrelated-retained", None).unwrap();
    broker
        .store()
        .set_session_status(unrelated_retained.id, SessionStatus::Closed, None)
        .unwrap();

    let _deadline =
        crate::git::limit_git_until(std::time::Instant::now() + std::time::Duration::from_secs(30));
    let audit_called = std::cell::Cell::new(false);
    let report = broker
        .finish_with_options_inner_with_retention_audit(
            target.id,
            crate::FinishOptions {
                keep_worktree: true,
            },
            None,
            |_, _| {
                audit_called.set(true);
                panic!("deadline-scoped finish must not inspect unrelated retained Git state");
            },
        )
        .unwrap();

    assert!(
        !audit_called.get(),
        "the advisory retention audit was invoked"
    );
    assert_eq!(report.status, crate::FinishStatus::Closed);
    assert!(report.closed);
    assert!(report.cleanup.kept);
    assert!(std::path::Path::new(&target.worktree_path).exists());
    assert_eq!(
        broker.store().session(target.id).unwrap().status,
        SessionStatus::Closed
    );
    assert_eq!(
        broker
            .store()
            .session(unrelated_retained.id)
            .unwrap()
            .status,
        SessionStatus::Closed
    );
    assert!(std::path::Path::new(&unrelated_retained.worktree_path).exists());
    assert!(report.warnings.iter().any(|warning| {
        warning.contains("retention audit deferred") && warning.contains("aethyme broker gc plan")
    }));
}

#[test]
fn a_degraded_status_snapshot_keeps_git_refs_unknown_after_its_deadline() {
    let (repo, _) = landing_fixture();
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(repo.path()).unwrap();
    let _expired = crate::git::limit_git_until(
        std::time::Instant::now() - std::time::Duration::from_millis(1),
    );
    let started = std::time::Instant::now();

    let report = broker
        .status_current_snapshot(0)
        .expect("expired Git inspection returns a partial snapshot");

    assert!(
        report
            .deferred_checks
            .iter()
            .any(|check| check == "git_refs"),
        "{report:#?}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "snapshot outlived the expired inspection deadline: {:?}",
        started.elapsed()
    );
}

/// A temporary repository with a fixed identity, so `git commit` works
/// on a runner with no global configuration.
fn landing_fixture() -> (tempfile::TempDir, impl Fn(&[&str]) -> String) {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path().to_path_buf();
    let git = move |args: &[&str]| -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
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
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    (repo, git)
}

#[test]
fn finish_reuses_only_current_recorded_representation_without_a_history_walk() {
    let (repo, git) = landing_fixture();
    git(&["remote", "add", "origin", "."]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let session = broker.start_worktree("recorded-squash", None).unwrap();
    let worktree = Path::new(&session.worktree_path);
    let work_git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(worktree)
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
    };
    std::fs::write(worktree.join("feature.txt"), "work\n").unwrap();
    work_git(&["add", "feature.txt"]);
    work_git(&["commit", "-qm", "feature"]);
    std::fs::write(repo.path().join("feature.txt"), "work\n").unwrap();
    git(&["add", "feature.txt"]);
    git(&["commit", "-qm", "squash"]);
    let squash = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &squash]);
    let scan = broker.scan_session_representation(session.id).unwrap();
    assert_eq!(scan.search.landing().unwrap().commit, squash);
    broker
        .record_session_representation(session.id, &scan.digest)
        .unwrap();

    let checkout = crate::GitRepo::discover(worktree).unwrap();
    let head = checkout.head_commit().unwrap();
    let before = crate::representation::test_landing_search_calls();
    // A deep search is forbidden once the recorded proof has been verified.
    broker.landing_deadline.set(Some(std::time::Instant::now()));
    let delivery = broker
        .head_delivery(&session, &checkout, &head, &[])
        .unwrap();
    assert!(delivery.head_is_delivered);
    assert!(delivery.representation.is_some());
    assert_eq!(crate::representation::test_landing_search_calls(), before);

    // A later local commit must not inherit the old proof.
    std::fs::write(worktree.join("later.txt"), "unpublished\n").unwrap();
    work_git(&["add", "later.txt"]);
    work_git(&["commit", "-qm", "unpublished"]);
    let moved = checkout.head_commit().unwrap();
    assert!(
        broker
            .head_delivery(&session, &checkout, &moved, &[])
            .is_err()
    );
}

/// The landed lane asks the same (head, target) question every lap of one
/// gc pass; the broker's verdict cache answers the repeats, and any other
/// head or target (a tip that moved, one that does not descend from the
/// first, a head that moved) is searched in full.
#[test]
fn landing_on_delivery_targets_searches_each_exact_commit_pair_once() {
    let (repo, git) = landing_fixture();
    let base = git(&["rev-parse", "HEAD"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let session = broker.start_worktree("search-once", None).unwrap();
    let worktree = Path::new(&session.worktree_path);
    let work_git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(worktree)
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
    };
    std::fs::write(worktree.join("feature.txt"), "work\n").unwrap();
    work_git(&["add", "feature.txt"]);
    work_git(&["commit", "-qm", "feature"]);
    let head = crate::GitRepo::discover(worktree)
        .unwrap()
        .head_commit()
        .unwrap();
    // A squash lands the content under a different commit id.
    std::fs::write(repo.path().join("feature.txt"), "work\n").unwrap();
    git(&["add", "feature.txt"]);
    git(&["commit", "-qm", "squash"]);
    let squash = git(&["rev-parse", "HEAD"]);
    let searches = crate::representation::test_landing_search_calls;
    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());
    let counted = |name: &str| recorder.totals().1.get(name).copied().unwrap_or(0);

    let before = searches();
    let first = broker
        .landing_on_delivery_targets(&head, std::slice::from_ref(&squash))
        .unwrap()
        .expect("content landed");
    assert_eq!(first.1, crate::LandingEvidence::Content);
    assert_eq!(searches(), before + 1);
    assert_eq!(counted("landing_search_verdict_cache_miss"), 1);
    assert_eq!(counted("landing_search_verdict_cache_hit"), 0);
    // Every later lap reads the same verdict without a search.
    for _ in 0..3 {
        let again = broker
            .landing_on_delivery_targets(&head, std::slice::from_ref(&squash))
            .unwrap();
        assert_eq!(again, Some(first.clone()));
    }
    assert_eq!(searches(), before + 1);
    assert_eq!(counted("landing_search_verdict_cache_miss"), 1);
    assert_eq!(counted("landing_search_verdict_cache_hit"), 3);

    // A later tip that descends from the first is a different key: full search.
    std::fs::write(repo.path().join("other.txt"), "other\n").unwrap();
    git(&["add", "other.txt"]);
    git(&["commit", "-qm", "unrelated"]);
    let later = git(&["rev-parse", "HEAD"]);
    let moved = searches();
    assert!(
        broker
            .landing_on_delivery_targets(&head, std::slice::from_ref(&later))
            .unwrap()
            .is_some()
    );
    assert_eq!(searches(), moved + 1);

    // A tip that does not descend from the first, without the work: a full
    // search, and the remembered landing on the other tip is no evidence here.
    git(&["checkout", "-q", "-b", "elsewhere", &base]);
    std::fs::write(repo.path().join("elsewhere.txt"), "x\n").unwrap();
    git(&["add", "elsewhere.txt"]);
    git(&["commit", "-qm", "elsewhere"]);
    let elsewhere = git(&["rev-parse", "HEAD"]);
    let diverged = searches();
    assert_eq!(
        broker
            .landing_on_delivery_targets(&head, std::slice::from_ref(&elsewhere))
            .unwrap(),
        None
    );
    assert_eq!(searches(), diverged + 1);
    // The negative is answered from the cache too, and stays negative.
    assert_eq!(
        broker
            .landing_on_delivery_targets(&head, std::slice::from_ref(&elsewhere))
            .unwrap(),
        None
    );
    assert_eq!(searches(), diverged + 1);

    // A head that moved is a different key: full search against the old tip.
    std::fs::write(worktree.join("more.txt"), "more\n").unwrap();
    work_git(&["add", "more.txt"]);
    work_git(&["commit", "-qm", "more"]);
    let moved_head = crate::GitRepo::discover(worktree)
        .unwrap()
        .head_commit()
        .unwrap();
    let head_moved = searches();
    assert_eq!(
        broker
            .landing_on_delivery_targets(&moved_head, std::slice::from_ref(&squash))
            .unwrap(),
        None
    );
    assert_eq!(searches(), head_moved + 1);
}

#[test]
fn no_net_session_requires_a_current_remote_before_skipping_the_history_walk() {
    let (repo, git) = landing_fixture();
    let remote = tempfile::tempdir().unwrap();
    let remote_path = remote.path().to_str().unwrap();
    git(&["init", "-q", "--bare", "-b", "main", remote_path]);
    git(&["remote", "add", "origin", remote_path]);
    git(&["push", "-q", "origin", "main"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let session = broker.start_worktree("no-net-durable", None).unwrap();
    std::fs::write(repo.path().join("target.txt"), "other work\n").unwrap();
    git(&["add", "target.txt"]);
    git(&["commit", "-qm", "advance target"]);
    git(&["push", "-q", "origin", "main"]);
    let worktree = Path::new(&session.worktree_path);
    let work_git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(worktree)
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
    };
    work_git(&["commit", "--allow-empty", "-qm", "trigger"]);
    let checkout = crate::GitRepo::discover(worktree).unwrap();
    let head = checkout.head_commit().unwrap();
    broker.landing_deadline.set(Some(std::time::Instant::now()));
    assert!(broker.remote_durability_evidence(&head).is_none());
    let unpublished = broker.head_delivery(&session, &checkout, &head, &[]);
    if let Ok(result) = unpublished {
        assert!(!result.head_is_delivered);
        assert!(result.unsubmitted_commits > 0);
    }
    work_git(&["push", "-q", "origin", "HEAD:refs/heads/durable"]);
    let delivery = broker
        .head_delivery(&session, &checkout, &head, &[])
        .unwrap();
    assert_eq!(delivery.unsubmitted_commits, 0);
    let targets = broker.cleanup_delivery_targets().unwrap();
    let (_, reason) = broker
        .cleanup_provenance(&session, &head, &targets)
        .unwrap();
    assert!(
        reason.contains("verified current against the remote"),
        "{reason}"
    );
    assert!(
        !delivery.head_is_delivered,
        "remote durability must not claim the work landed"
    );
    git(&["push", "-q", "origin", ":refs/heads/durable"]);
    assert!(broker.remote_durability_evidence(&head).is_none());
    if let Ok(result) = broker.head_delivery(&session, &checkout, &head, &[]) {
        assert!(!result.head_is_delivered);
        assert!(result.unsubmitted_commits > 0);
    }
    std::fs::write(worktree.join("new.txt"), "unlanded work\n").unwrap();
    work_git(&["add", "new.txt"]);
    work_git(&["commit", "-qm", "unlanded work"]);
    work_git(&["push", "-q", "origin", "HEAD:refs/heads/durable"]);
    let changed = checkout.head_commit().unwrap();
    if let Ok(result) = broker.head_delivery(&session, &checkout, &changed, &[]) {
        assert!(!result.head_is_delivered);
        assert!(result.unsubmitted_commits > 0);
    }
}

#[test]
fn a_bulk_pass_proves_remote_durability_from_one_listing_per_remote() {
    let (repo, git) = landing_fixture();
    let remote = tempfile::tempdir().unwrap();
    let remote_path = remote.path().to_str().unwrap();
    git(&["init", "-q", "--bare", "-b", "main", remote_path]);
    git(&["remote", "add", "origin", remote_path]);
    git(&["push", "-q", "origin", "main"]);
    let mut heads = Vec::new();
    for name in ["one", "two", "three"] {
        git(&["switch", "-q", "-c", name, "main"]);
        std::fs::write(repo.path().join(format!("{name}.txt")), name).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", name]);
        git(&["push", "-q", "origin", name]);
        heads.push(git(&["rev-parse", "HEAD"]));
    }
    // `three` moves on, so its first commit is held below the branch tip.
    git(&["commit", "--allow-empty", "-qm", "later"]);
    git(&["push", "-q", "origin", "three"]);
    let three_tip = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-q", "main"]);
    // `two` is on the remote, but this repository holds no tracking ref.
    git(&["update-ref", "-d", "refs/remotes/origin/two"]);
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(repo.path()).unwrap();
    let queries = crate::git::test_remote_queries;

    // Outside a pass every check asks the remote, and only about refs this
    // repository tracks.
    let before = queries();
    assert!(broker.remote_durability_evidence(&heads[0]).is_some());
    assert!(broker.remote_durability_evidence(&heads[1]).is_none());
    assert_eq!(queries() - before, 1);

    let pass = broker.remote_heads_pass();
    let before = queries();
    assert_eq!(
        broker.remote_durability_evidence(&heads[0]),
        Some(("refs/remotes/origin/one".to_string(), heads[0].clone()))
    );
    assert!(
        broker.remote_durability_evidence(&heads[1]).is_none(),
        "a listed branch proves nothing without the tracking ref a push leaves"
    );
    assert_eq!(
        broker.remote_durability_evidence(&heads[2]),
        Some(("refs/remotes/origin/three".to_string(), three_tip)),
        "a commit below a current branch tip is found through the tracking ref"
    );
    assert_eq!(queries() - before, 1, "one listing answers every check");

    // A branch deleted mid-pass stops proving anything once the listing ages.
    git(&["push", "-q", "origin", ":refs/heads/one"]);
    broker.remote_heads.borrow_mut().as_mut().unwrap().max_age = std::time::Duration::ZERO;
    assert!(broker.remote_durability_evidence(&heads[0]).is_none());
    drop(pass);
    assert!(broker.remote_heads.borrow().is_none());

    // A remote that is this repository lists its own local branches. None of
    // them was pushed anywhere, so none is durable.
    git(&["remote", "set-url", "origin", "."]);
    git(&["switch", "-q", "-c", "local-only", "main"]);
    git(&["commit", "--allow-empty", "-qm", "never pushed"]);
    let local_only = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-q", "main"]);
    let _pass = broker.remote_heads_pass();
    assert!(broker.remote_durability_evidence(&local_only).is_none());
}

#[test]
fn a_merged_head_is_proved_by_ancestry_before_any_candidate_walk() {
    let (repo, git) = landing_fixture();
    let base = git(&["rev-parse", "HEAD"]);
    // A target that does not contain the head but gained commits since
    // the fork: a candidate walk over it has something to examine.
    git(&["switch", "-q", "-c", "diverged", &base]);
    for n in 0..3 {
        std::fs::write(repo.path().join(format!("other{n}.txt")), "x\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", &format!("other {n}")]);
    }
    let diverged = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-q", "-c", "feature", &base]);
    std::fs::write(repo.path().join("feature.txt"), "work\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "feature"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-q", "main"]);
    git(&["merge", "-q", "--no-ff", "-m", "merge feature", "feature"]);
    let merged = git(&["rev-parse", "HEAD"]);

    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(repo.path()).unwrap();
    // An expired deadline turns any candidate walk into an error, so
    // success here proves none ran -- with the non-containing target
    // deliberately listed first.
    broker.landing_deadline.set(Some(std::time::Instant::now()));
    let landed = broker
        .landing_on_delivery_targets(&head, &[diverged, merged.clone()])
        .unwrap()
        .expect("a merged head is landed");
    assert_eq!(landed.0, merged);
    assert_eq!(landed.1, crate::LandingEvidence::Ancestry);
    assert_eq!(landed.2, None);
}

#[test]
fn a_squash_landing_still_reaches_the_deep_proof() {
    let (repo, git) = landing_fixture();
    let base = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-q", "-c", "feature", &base]);
    std::fs::write(repo.path().join("feature.txt"), "work\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "feature"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-q", "main"]);
    git(&["merge", "-q", "--squash", "feature"]);
    git(&["commit", "-qm", "squash feature"]);
    let squashed = git(&["rev-parse", "HEAD"]);

    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(repo.path()).unwrap();
    let landed = broker
        .landing_on_delivery_targets(&head, std::slice::from_ref(&squashed))
        .unwrap()
        .expect("a squashed head is landed");
    assert_eq!(landed.1, crate::LandingEvidence::Content);
    assert_eq!(landed.2.as_deref(), Some(squashed.as_str()));
}

#[test]
#[cfg(unix)]
fn worktree_build_defaults_preserve_a_dangling_config_symlink() {
    let tmp = tempfile::tempdir().unwrap();
    let directory = tmp.path().join(".cargo");
    std::fs::create_dir(&directory).unwrap();
    let target = tmp.path().join("operator-missing-config");
    let config = directory.join("config.toml");
    std::os::unix::fs::symlink(&target, &config).unwrap();
    write_worktree_build_defaults(tmp.path()).unwrap();
    assert_eq!(std::fs::read_link(&config).unwrap(), target);
    assert!(!target.exists());
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
}

#[test]
#[cfg(unix)]
fn worktree_build_defaults_refuse_a_linked_cargo_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), tmp.path().join(".cargo")).unwrap();
    assert!(write_worktree_build_defaults(tmp.path()).is_err());
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn worktree_build_defaults_are_written_once_and_never_over_a_choice() {
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join(".cargo/config.toml");

    write_worktree_build_defaults(tmp.path()).unwrap();
    let written = std::fs::read_to_string(&config).unwrap();
    assert_eq!(written, WORKTREE_CARGO_CONFIG);
    assert!(written.contains("incremental = false"));
    assert!(written.contains("debug = \"line-tables-only\""));

    // Emptying the file is how an operator turns this off. Rewriting it on
    // the next session start would make that impossible to express.
    std::fs::write(&config, "").unwrap();
    write_worktree_build_defaults(tmp.path()).unwrap();
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "");

    // Nothing temporary is left behind for a later scan to puzzle over.
    let leftovers = std::fs::read_dir(tmp.path().join(".cargo"))
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name() != "config.toml")
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn a_worktree_directory_is_never_mistaken_for_broker_infrastructure() {
    // `is_worktree_root_infrastructure` skips dotted entries on the
    // grounds that `slugify` cannot produce one. If that ever stops being
    // true, the sweep silently stops reporting a whole class of drift.
    for task in [
        ".hidden",
        "...",
        "-.-",
        "   .leading space",
        "\u{2022} bullet",
        "",
    ] {
        let slug = super::slugify(task);
        assert!(
            !std::path::Path::new(&slug)
                .file_name()
                .map(super::is_worktree_root_infrastructure)
                .unwrap_or(false),
            "slugify({task:?}) produced {slug:?}, which the sweep would skip"
        );
    }
}

#[test]
fn verification_runtime_infrastructure_is_ignored_but_a_user_run_directory_is_visible() {
    let (repo, _) = landing_fixture();
    let storage = crate::test_storage::TestStorage::new();
    let worktree_root = storage.worktree_root();
    let runtime = worktree_root.join(".aethyme/run/merge-sim");
    let user_run = worktree_root.join("run");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::create_dir_all(&user_run).unwrap();

    let broker = storage.open(repo.path()).unwrap();
    let reconciliation = broker.reconcile_worktree_directories(false).unwrap();

    assert_eq!(reconciliation.unclaimed_count, 1);
    assert_eq!(reconciliation.unclaimed.len(), 1);
    assert_eq!(reconciliation.unclaimed[0].kind, "stray_directory");
    assert_eq!(
        reconciliation.unclaimed[0].path,
        user_run.to_string_lossy().into_owned()
    );
}

#[test]
fn slugify_is_safe_for_branches_and_paths() {
    assert_eq!(slugify("Fix auth bug!"), "fix-auth-bug");
    assert_eq!(slugify("  weird///name  "), "weird-name");
    assert_eq!(slugify("émojis 🎉 stripped"), "mojis-stripped");
    assert_eq!(slugify(""), "task");
    assert!(slugify(&"x".repeat(100)).len() <= 40);
}

/// Callers look for a checkout by the short name they chose; the branch keeps
/// the task's slug, which release checks and JJ workspace names are read from.
#[test]
fn a_new_worktree_folder_is_named_after_its_short_name() {
    let (repo, _) = landing_fixture();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let mut start = |task: &str, short_name: Option<&str>| {
        let session = broker
            .start_worktree_with_planned_paths_and_context(
                task,
                &[],
                None,
                crate::SessionContext::default().with_short_name(short_name.map(str::to_string)),
                None,
            )
            .unwrap()
            .session;
        let folder = std::path::Path::new(&session.worktree_path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        (folder, session.branch)
    };
    let pair = |folder: &str, branch: &str| (folder.to_string(), branch.to_string());

    assert_eq!(
        start("Review and approve the procedure", Some("Fix search PRs")),
        pair("fix-search-prs", "agent/review-and-approve-the-procedure")
    );
    // A taken name gets a number, like a taken slug.
    assert_eq!(
        start("Another task", Some("Fix search PRs")),
        pair("fix-search-prs-2", "agent/another-task")
    );
    // So does one that is another session's slug.
    assert_eq!(
        start("Yet another", Some("Another task")),
        pair("another-task-2", "agent/yet-another")
    );
    // Part of a word is still a name of its own.
    assert_eq!(
        start("Circular deps", Some("ci")),
        pair("ci", "agent/circular-deps")
    );
    // No name, one that cannot name a folder, or the task's own words.
    assert_eq!(
        start("Third task", None),
        pair("third-task", "agent/third-task")
    );
    assert_eq!(
        start("Fourth task", Some("\u{2022}\u{2022}")),
        pair("fourth-task", "agent/fourth-task")
    );
    assert_eq!(
        start("Fifth task here", Some("Fifth task")),
        pair("fifth-task-here", "agent/fifth-task-here")
    );
}

#[test]
fn integration_based_start_requires_an_explicit_pull_request_target() {
    assert!(super::Broker::reject_integration_based_review_task(None).is_ok());

    match super::Broker::reject_integration_based_review_task(Some(42)) {
        Err(super::BrokerOpError::ReviewRequiresPullRequestHead { pull_request }) => {
            assert_eq!(pull_request, 42)
        }
        other => panic!("expected a PR-head refusal, got {other:?}"),
    }
}

#[test]
fn doctor_healthy_accepts_successful_explicit_version_repair() {
    let report = doctor_report(
        VersionDriftStatus::BehindIntegration,
        Some(repair_report(DoctorRepairStatus::Pass)),
    );

    assert!(report.healthy());
}

#[test]
fn doctor_reports_rotation_recovery_without_counting_it_against_health() {
    let mut report = doctor_report(VersionDriftStatus::Current, None);
    let healthy = report.healthy();
    assert!(
        serde_json::to_value(&report)
            .unwrap()
            .get("preparation_rotation_recovery")
            .is_none(),
        "the field is omitted when no recovery is recorded"
    );
    report
        .preparation_rotation_recovery
        .push(crate::RotationRecoveryRecord {
            schema: "aethyme.preparation-rotation-recovery/v1".into(),
            cache_root: "/cache".into(),
            repository: "ab".repeat(32),
            retired_generation: Some("retired".into()),
            state: crate::RotationRecoveryState::Stalled,
            entries_unlinked_total: 41_213,
            attempts: 3,
            remaining_entries: Some(100_000),
            remaining_entries_is_lower_bound: true,
            last_progress_at_ms: Some(5),
            updated_at_ms: 6,
            last_stop_reason: Some("deadline".into()),
        });
    assert_eq!(report.healthy(), healthy);
    let json = serde_json::to_value(&report).unwrap();
    let recovery = &json["preparation_rotation_recovery"][0];
    assert_eq!(recovery["state"], "stalled");
    assert_eq!(recovery["entries_unlinked_total"], 41_213);
    assert_eq!(recovery["remaining_entries_is_lower_bound"], true);
}

#[test]
fn doctor_healthy_rejects_failed_explicit_version_repair() {
    let report = doctor_report(
        VersionDriftStatus::BehindIntegration,
        Some(repair_report(DoctorRepairStatus::Fail)),
    );

    assert!(!report.healthy());
}

#[test]
fn version_repair_targets_and_verifies_both_required_binaries() {
    let source = std::path::Path::new("/tmp/aethyme-release-source");
    let install_bin = std::path::Path::new("/tmp/cargo-root/bin");

    let specs = local_cli_repair_step_specs(Some(source), Some(install_bin));

    assert_eq!(specs.len(), 6);
    assert_eq!(
        specs
            .iter()
            .map(|spec| (spec.component, spec.action))
            .collect::<Vec<_>>(),
        vec![
            ("router", "install"),
            ("router", "verify"),
            ("router", "verify-active"),
            ("engine", "install"),
            ("engine", "verify"),
            ("engine", "verify-active"),
        ]
    );
    assert!(specs[0].command.join(" ").contains("aethyme-cli"));
    assert_eq!(
        specs[1].command,
        vec!["/tmp/cargo-root/bin/aethyme", "--version"]
    );
    assert_eq!(specs[2].command, vec!["aethyme", "--version"]);
    assert!(specs[3].command.join(" ").contains("aethyme-engine"));
    assert_eq!(
        specs[4].command,
        vec!["/tmp/cargo-root/bin/aethyme-engine-cli", "--version"]
    );
    assert_eq!(specs[5].command, vec!["aethyme-engine-cli", "--version"]);
}

#[test]
fn version_repair_requires_every_install_and_verification_step() {
    let specs = local_cli_repair_step_specs(None, None);

    for failed_index in 0..specs.len() {
        let mut observed = 0;
        let steps = execute_version_repair_steps(&specs, |_| {
            let current = observed;
            observed += 1;
            Ok(RepairCommandOutput {
                success: current != failed_index,
                exit_code: Some(if current == failed_index { 7 } else { 0 }),
                stdout: String::new(),
                stderr: String::new(),
            })
        });

        assert_eq!(observed, 6, "all outcomes must remain observable");
        assert!(!steps.iter().all(|step| step.success));
        assert_eq!(steps.iter().filter(|step| !step.success).count(), 1);
        assert_eq!(steps[failed_index].exit_code, Some(7));
    }
}

#[test]
fn active_version_verification_rejects_a_shadowing_path_binary() {
    let command = vec!["aethyme".into(), "--version".into()];
    assert!(!active_version_matches(
        &command,
        "aethyme 0.2.2 (v0.2.2-2-gf8a2e3a)",
        "ec334dfadcc1b692a02507306b3d9cb9052472a3",
    ));
    assert!(active_version_matches(
        &command,
        "aethyme 0.2.2 (v0.2.2-24-gec334df)",
        "ec334dfadcc1b692a02507306b3d9cb9052472a3",
    ));
}

#[test]
fn a_retired_promoting_setting_is_one_warning_saying_to_delete_it() {
    let advice = super::promotion_removed_advice("mode = \"auto\"");

    assert_eq!(advice.id, "promote.mode-removed");
    assert_eq!(advice.severity, super::StatusAdviceSeverity::Warning);
    assert!(
        advice.summary.contains("mode = \"auto\" is ignored"),
        "{}",
        advice.summary
    );
    assert!(
        advice.summary.contains("local promotion was removed"),
        "{}",
        advice.summary
    );
    assert!(
        advice.summary.contains("Delete the setting"),
        "{}",
        advice.summary
    );
}

#[test]
fn a_retired_break_glass_setting_is_one_warning_saying_to_delete_it() {
    let advice = super::break_glass_removed_advice("allow_break_glass = true");

    assert_eq!(advice.id, "config.allow-break-glass-removed");
    assert_eq!(advice.severity, super::StatusAdviceSeverity::Warning);
    assert!(
        advice
            .summary
            .contains("[publication] allow_break_glass = true is ignored"),
        "{}",
        advice.summary
    );
    assert!(
        advice.summary.contains("Delete the setting"),
        "{}",
        advice.summary
    );
    assert_eq!(
        advice.evidence,
        vec![".aethyme/config.toml [publication] allow_break_glass = true".to_string()]
    );
}

#[test]
fn promoted_clean_finish_advice_points_to_finish() {
    let agent = super::AgentView {
        session: session(69),
        activity_at: 0,
        derived_status: SessionStatus::Idle,
        pid_alive: None,
    };
    let entry = queue_entry(104, 69, crate::MergeStatus::Promoted);

    let advice = super::promoted_clean_finish_advice(&agent, &entry);

    assert_eq!(advice.id, "session.promoted-clean-finish");
    assert_eq!(advice.severity, super::StatusAdviceSeverity::Notice);
    assert_eq!(advice.queue_entry_id, Some(104));
    assert_eq!(
        advice.commands,
        vec!["aethyme broker finish --session 69".to_string()]
    );
    assert!(advice.summary.contains("session 69 is promoted and clean"));
}

fn current_summary_integration() -> super::SummaryIntegration {
    super::SummaryIntegration {
        branch: "aethyme/integration".into(),
        head: "a".repeat(40),
        baseline_ref: "refs/heads/main".into(),
        baseline_head: "a".repeat(40),
        relation: super::StatusIntegrationRelation::CurrentWithMain,
        ahead_baseline_commits: 0,
        main_head: "a".repeat(40),
        main_is_ancestor: true,
        ahead_main_commits: 0,
    }
}

/// The #374 field report: local main was fast-forwarded to integration
/// and not pushed. The baseline count is right -- publishing would still
/// add those commits -- but the summary must name what it counts against
/// and say the local checkout already matches, or it reads as a stale
/// contradiction of the integration head it reports.
#[test]
fn summary_names_its_baseline_after_an_unpushed_local_fast_forward() {
    let integration = super::SummaryIntegration {
        baseline_ref: "refs/remotes/origin/main".into(),
        baseline_head: "b".repeat(40),
        relation: super::StatusIntegrationRelation::AheadOfMain,
        ahead_baseline_commits: 12,
        ..current_summary_integration()
    };
    let summary = super::status_summary(
        &[],
        0,
        super::OverlapPairCounts::default(),
        0,
        0,
        &integration,
    );
    assert!(
            summary.message.contains(
                "aethyme/integration ahead of origin/main by 12 commits (local checkout matches integration)"
            ),
            "{}",
            summary.message
        );
    assert_eq!(summary.integration_ahead_main_commits, 12);
    assert_eq!(summary.integration_ahead_local_main_commits, 0);
    assert_eq!(summary.main_head, summary.integration_head);
    assert_eq!(summary.baseline_ref, "refs/remotes/origin/main");
}

#[test]
fn summary_reports_a_local_checkout_behind_integration() {
    let integration = super::SummaryIntegration {
        baseline_ref: "refs/remotes/origin/main".into(),
        baseline_head: "b".repeat(40),
        relation: super::StatusIntegrationRelation::AheadOfMain,
        ahead_baseline_commits: 5,
        main_head: "c".repeat(40),
        ahead_main_commits: 3,
        ..current_summary_integration()
    };
    let summary = super::status_summary(
        &[],
        0,
        super::OverlapPairCounts::default(),
        0,
        0,
        &integration,
    );
    assert!(
        summary.message.contains(
            "ahead of origin/main by 5 commits (local checkout 3 commits behind integration)"
        ),
        "{}",
        summary.message
    );
}

#[test]
fn affected_gate_timings_name_each_phase_over_budget() {
    let timings = super::AffectedGatePhaseTimings {
        graph_read: super::GATES_AFFECTED_PHASE_BUDGET_MS + 1,
        manifest: super::GATES_AFFECTED_PHASE_BUDGET_MS,
        selection: super::GATES_AFFECTED_PHASE_BUDGET_MS + 5,
        lock_wait: super::GATES_AFFECTED_PHASE_BUDGET_MS + 1,
    };

    assert_eq!(
        timings.over_budget_phases(),
        vec!["graph_read", "selection", "lock_wait"]
    );
}

/// Without a default branch the baseline is the checkout itself, which
/// must not be called "main".
#[test]
fn a_head_fallback_baseline_is_named_checkout() {
    let integration = super::SummaryIntegration {
        baseline_ref: "HEAD".into(),
        ..current_summary_integration()
    };
    let summary = super::status_summary(
        &[],
        0,
        super::OverlapPairCounts::default(),
        0,
        0,
        &integration,
    );
    assert!(
        summary
            .message
            .contains("aethyme/integration current with checkout;"),
        "{}",
        summary.message
    );
}

/// Verify-only: live sessions submit, but nothing they do moves
/// integration, so neither the flag nor the commands may say it can.
#[test]
fn verify_only_summary_does_not_say_sessions_move_integration() {
    let agent = super::AgentView {
        session: session(71),
        activity_at: 0,
        derived_status: SessionStatus::Active,
        pid_alive: None,
    };
    let integration = super::SummaryIntegration {
        relation: super::StatusIntegrationRelation::AheadOfMain,
        ahead_baseline_commits: 3,
        ..current_summary_integration()
    };

    let summary = super::status_summary(
        &[agent],
        0,
        super::OverlapPairCounts::default(),
        0,
        0,
        &integration,
    );

    assert!(!summary.may_move_integration);
    assert!(
        summary
            .message
            .ends_with("; verify-only: submit does not move integration"),
        "{}",
        summary.message
    );
    assert!(summary.commands.is_empty(), "{:?}", summary.commands);
}

#[test]
fn status_summary_explains_no_active_submitters() {
    let summary = super::status_summary(
        &[],
        0,
        super::OverlapPairCounts::default(),
        0,
        0,
        &current_summary_integration(),
    );

    assert_eq!(summary.live_sessions, 0);
    assert_eq!(summary.active_sessions, 0);
    assert!(!summary.may_move_integration);
    assert_eq!(
        summary.message,
        "no live sessions; no overlaps; aethyme/integration current with main; verify-only: submit does not move integration"
    );
    assert!(summary.commands.is_empty());
}

#[test]
fn cleanup_retention_severity_scales_by_count_bytes_and_policy_age() {
    assert_eq!(
        super::cleanup_retention_severity(1, 1024, 1, 7, 1_073_741_824),
        super::StatusAdviceSeverity::Notice
    );
    assert_eq!(
        super::cleanup_retention_severity(5, 1024, 1, 7, 1_073_741_824),
        super::StatusAdviceSeverity::Warning
    );
    assert_eq!(
        super::cleanup_retention_severity(1, 1024, 1, 7, 1024),
        super::StatusAdviceSeverity::Warning
    );
    assert_eq!(
        super::cleanup_retention_severity(1, 1024, 7, 7, 0),
        super::StatusAdviceSeverity::Warning
    );
    assert_eq!(
        super::cleanup_retention_severity(1, u64::MAX, 1, 7, 0),
        super::StatusAdviceSeverity::Notice
    );

    let mut retention = super::CleanupRetention {
        eligibility_checked: true,
        inventory_complete: true,
        inventory_deferred_sessions: 0,
        gate_headroom_deferred: false,
        closed_worktrees: Default::default(),
        reconciliation: crate::WorktreeReconciliation {
            schema_version: crate::WORKTREE_RECONCILIATION_SCHEMA_VERSION,
            complete: true,
            scanned_root_count: 0,
            directory_count: 0,
            claimed_count: 0,
            unclaimed_count: 0,
            unclaimed_bytes: 0,
            sized: false,
            unclaimed: Vec::new(),
        },
        broker_owned_worktree_count: 1,
        retained_session_branch_count: 1,
        eligible_worktree_count: 0,
        estimated_retained_bytes: 2048,
        estimated_reclaimable_bytes: 0,
        estimated_blocked_bytes: 2048,
        retained_bytes_budget: 1024,
        over_retained_bytes_budget: true,
        retained_bytes_deficit: 1024,
        clears_retained_bytes_budget: false,
        budget_verdict: crate::BudgetVerdict::Over,
        unmeasured_worktree_count: 0,
        sizes_measured_at_ms: None,
        oldest_closed_age_days: 1,
        closed_worktrees_policy_days: 7,
        // The cases below are about the per-repository budget; the volume
        // is reported by its own advisory, pinned by
        // `gate_headroom_advice_fires_exactly_below_the_gate_threshold`.
        host_available_bytes: None,
        host_volume_probe: None,
        host_inode_volume_probe: None,
        inodes_free: None,
        worktree_inodes: 0,
        worktree_inode_unmeasured: 0,
        severity: super::StatusAdviceSeverity::Warning,
        retention_config: Default::default(),
        last_artifact_sweep: None,
        last_artifact_sweep_error: None,
    };
    let unmeetable = super::cleanup_retention_warning(&retention).unwrap();
    assert!(unmeetable.contains("aethyme broker gc plan"));
    // The deficit, not the total, is what an operator has to act on.
    assert!(unmeetable.contains("1024 bytes over"));
    assert!(unmeetable.contains("cannot be met by cleanup alone"));

    // Same overage, but reclaimable work covers it: a backlog, not a wall.
    retention.estimated_reclaimable_bytes = 2048;
    retention.clears_retained_bytes_budget = true;
    let backlog = super::cleanup_retention_warning(&retention).unwrap();
    assert!(backlog.contains("would clear it"));
    assert!(!backlog.contains("cannot be met"));

    // A floor may report the breach and must not promise the cure: the
    // bytes nobody walked all count against the deficit and none of them
    // are known to be reclaimable.
    retention.unmeasured_worktree_count = 2;
    let floor = super::cleanup_retention_warning(&retention).unwrap();
    assert!(floor.contains("at least 1024 bytes over"));
    assert!(floor.contains("2 retained worktrees have never been sized"));
    assert!(!floor.contains("would clear it"));
    retention.unmeasured_worktree_count = 0;

    // Within budget there is nothing to warn about at all.
    retention.over_retained_bytes_budget = false;
    assert!(super::cleanup_retention_warning(&retention).is_none());
}

/// Gates refuse below the headroom and start at it, so the advisory must
/// fire on exactly the same side of the same number -- one byte either way
/// would have status and gates describing two different disks.
#[test]
fn gate_headroom_probes_capture_bytes_and_inodes_in_one_stat_read_each() {
    let probes = vec![PathBuf::from("/bytes"), PathBuf::from("/inodes")];
    let reads = std::cell::Cell::new(0);
    let read = |path: &Path| {
        reads.set(reads.get() + 1);
        if path == Path::new("/bytes") {
            Some(crate::disk_headroom::DiskHeadroom {
                bytes: 1,
                inodes: Some(10),
            })
        } else {
            Some(crate::disk_headroom::DiskHeadroom {
                bytes: 10,
                inodes: Some(1),
            })
        }
    };
    let headroom = super::lowest_headroom_with(&probes, read);
    assert_eq!(
        headroom.bytes,
        Some(super::HeadroomReading {
            path: PathBuf::from("/bytes"),
            available: 1,
        })
    );
    assert_eq!(
        headroom.inodes,
        Some(super::HeadroomReading {
            path: PathBuf::from("/inodes"),
            available: 1,
        })
    );
    assert_eq!(reads.get(), probes.len());
}

#[test]
fn gate_headroom_advice_fires_exactly_below_the_gate_threshold() {
    let required = crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES;
    let probe = std::path::Path::new("/host/state/worktrees/repo");

    let inode_threshold = crate::disk_headroom::MIN_GATE_HEADROOM_INODES;
    let ample_inodes = Some(inode_threshold * 2);
    let starved = super::gate_headroom_advice(
        Some(required - 1),
        Some(probe),
        ample_inodes,
        Some(probe),
        required,
        inode_threshold,
    )
    .expect("one byte under the gate threshold blocks every gate");
    assert_eq!(starved.id, "host.gate-headroom");
    assert_eq!(starved.severity, super::StatusAdviceSeverity::Blocked);
    assert!(
        starved.summary.contains("/host/state/worktrees/repo"),
        "the advisory must name the volume it measured: {}",
        starved.summary
    );
    assert_eq!(
        starved.commands,
        vec![
            "aethyme broker gc reclaim plan --session <id>",
            "aethyme broker gc plan",
            "aethyme broker gc storage plan"
        ]
    );
    // The first command is the one agents run, so it must not be the
    // whole-root walk; the evidence says what the whole-root form costs.
    assert!(
        starved
            .evidence
            .iter()
            .any(|line| line.contains("without --session") && line.contains("budget")),
        "{:?}",
        starved.evidence
    );

    let at_threshold = super::gate_headroom_advice(
        Some(required),
        Some(probe),
        ample_inodes,
        Some(probe),
        required,
        inode_threshold,
    )
    .expect("exactly the requirement still warns: one build from refusing");
    assert_eq!(
        at_threshold.id, "host.disk-low",
        "exactly the requirement lets a gate start, so it must not report a blocked gate"
    );
    assert_eq!(at_threshold.severity, super::StatusAdviceSeverity::Warning);
    assert_eq!(at_threshold.commands, starved.commands);
    let warn_below = required * super::DISK_LOW_WARNING_MULTIPLE;
    assert_eq!(
        super::gate_headroom_advice(
            Some(warn_below - 1),
            None,
            ample_inodes,
            None,
            required,
            inode_threshold
        )
        .map(|advice| advice.id),
        Some("host.disk-low")
    );
    assert!(
        super::gate_headroom_advice(
            Some(warn_below),
            None,
            ample_inodes,
            None,
            required,
            inode_threshold
        )
        .is_none()
    );
    // Unknown fails open, for the same reason `refusal` does.
    let inode_starved = super::gate_headroom_advice(
        Some(required * 2),
        None,
        Some(inode_threshold - 1),
        Some(probe),
        required,
        inode_threshold,
    )
    .expect("low free inodes blocks every gate");
    assert_eq!(inode_starved.id, "host.gate-headroom");
    assert!(
        inode_starved
            .summary
            .contains("inodes on /host/state/worktrees/repo")
    );
    assert!(
        super::gate_headroom_advice(
            None,
            Some(probe),
            None,
            Some(probe),
            required,
            inode_threshold
        )
        .is_none()
    );
}

/// A session gate runs under the worktree root and a verification slot in
/// host state; either refusing stops work, so the lower reading decides --
/// and a probe that cannot be read must not mask one that can.
#[test]
fn gate_headroom_takes_the_lowest_readable_volume() {
    let roomy = std::path::PathBuf::from("/roomy");
    let starved = std::path::PathBuf::from("/starved");
    let unreadable = std::path::PathBuf::from("/unreadable");
    let read = |path: &std::path::Path| match path.to_str() {
        Some("/roomy") => Some(crate::disk_headroom::DiskHeadroom {
            bytes: 500,
            inodes: Some(500),
        }),
        Some("/starved") => Some(crate::disk_headroom::DiskHeadroom {
            bytes: 3,
            inodes: Some(3),
        }),
        _ => None,
    };
    assert_eq!(
        super::lowest_headroom_with(&[roomy.clone(), starved.clone()], read).bytes,
        Some(super::HeadroomReading {
            path: starved.clone(),
            available: 3,
        })
    );
    assert_eq!(
        super::lowest_headroom_with(&[unreadable.clone(), roomy.clone()], read).bytes,
        Some(super::HeadroomReading {
            path: roomy,
            available: 500,
        })
    );
    assert_eq!(super::lowest_headroom_with(&[unreadable], read).bytes, None);
    assert_eq!(super::lowest_headroom_with(&[], read).bytes, None);
}

/// A worktree root does not exist before a repository's first session;
/// reading the missing path would be unknown and never escalate.
#[test]
fn headroom_is_read_at_the_nearest_existing_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("worktrees/not-yet-created");
    assert!(!missing.exists());
    assert!(crate::disk_headroom::available_bytes(&missing).is_none());
    assert!(
        crate::disk_headroom::available_headroom_at_or_above(&missing).is_some(),
        "a path that does not exist yet is read on the volume it will be created on"
    );
}

fn doctor_report(
    status: VersionDriftStatus,
    version_repair: Option<VersionRepairReport>,
) -> DoctorReport {
    DoctorReport {
        integrity: "ok".into(),
        version: VersionDriftReport {
            binary: BinaryBuild {
                version: "0.1.1".into(),
                revision: Some("aaaaaaaaaaaa".into()),
                describe: Some("v0.1.1".into()),
                commit: Some("aaaaaaaaaaaa".into()),
                path: Some("/tmp/aethyme".into()),
            },
            repo_is_aethyme_source: true,
            integration_branch: "aethyme/integration".into(),
            integration_head: Some("bbbbbbbbbbbb".into()),
            integration_describe: Some("v0.1.1-1-gbbbbbbbbbbbb".into()),
            release_tag: Some("v0.1.1".into()),
            status,
            message: "test report".into(),
        },
        version_repair,
        missing_worktrees: Vec::new(),
        orphaned_pidfiles: Vec::new(),
        purged_stale_leases: 0,
        retention: crate::GcHealth {
            deferred_checks: Vec::new(),
            closed_worktrees: Default::default(),
            unclaimed_worktree_count: 0,
            unclaimed_worktree_bytes: 0,
            policy: crate::RetentionPolicy::default(),
            retention_config_warnings: Vec::new(),
            pending_recovery_digest: None,
            candidate_rows: 0,
            candidate_files: 0,
            candidate_worktrees: 0,
            candidate_artifacts: 0,
            candidate_orphans: 0,
            estimated_reclaimable_bytes: 0,
            estimated_reclaimable_inodes: None,
            estimated_retained_bytes: 0,
            estimated_retained_inodes: None,
            estimated_blocked_bytes: 0,
            estimated_blocked_inodes: None,
            over_retained_bytes_budget: false,
            retained_bytes_deficit: 0,
            clears_retained_bytes_budget: true,
            reclaim_order: crate::ReclaimOrder::OldestFirst,
            budget_verdict: crate::BudgetVerdict::Within,
            unmeasured_directory_count: 0,
            artifact_worktrees_not_scanned: 0,
            sizes_measured_at_ms: None,
            blockers: 0,
        },
        integration_movement: None,
        unpushed_work: Default::default(),
        recent_command_failures: Vec::new(),
        hooks_path: None,
        leftover_integration_work: None,
        environment_budgets_over: Vec::new(),
        automation_issue_refusals: Vec::new(),
        preparation_rotation_recovery: Vec::new(),
        phase_timings_ms: Default::default(),
        deferred_checks: Vec::new(),
        budget_cut: Vec::new(),
    }
}

fn repair_report(status: DoctorRepairStatus) -> VersionRepairReport {
    VersionRepairReport {
        status,
        attempted: true,
        command: vec![
            "cargo".into(),
            "install".into(),
            "--path".into(),
            "/tmp/source".into(),
            "--force".into(),
            "--locked".into(),
        ],
        install_source: Some("/tmp/source".into()),
        integration_head: Some("bbbbbbbbbbbb".into()),
        exit_code: Some(if status == DoctorRepairStatus::Pass {
            0
        } else {
            1
        }),
        duration_ms: 1,
        message: "test repair".into(),
        stdout_tail: Vec::new(),
        stderr_tail: Vec::new(),
        commands: Vec::new(),
        steps: Vec::new(),
    }
}

fn session(id: i64) -> Session {
    Session {
        id,
        worktree_path: format!("/tmp/session-{id}"),
        branch: format!("agent/session-{id}"),
        origin: SessionOrigin::Adopted,
        status: SessionStatus::Active,
        cleanup_state: crate::SessionCleanupState::Open,
        closed_at: None,
        cleanup_completed_at: None,
        task: Some("test".into()),
        diff_base: Some("HEAD".into()),
        adoption_base: Some("HEAD".into()),
        adopted_head: Some("HEAD".into()),
        accepted_session_head: None,
        accepted_integration_commit: None,
        accepted_integration_tree: None,
        accepted_queue_entry_id: None,
        accepted_at: None,
        repository_contract: None,
        pid: None,
        command: None,
        log_path: None,
        exit_code: None,
        agent_identity: None,
        repository_name: None,
        tab_name: None,
        ai_provider: None,
        short_name: None,
        created_at: 0,
        updated_at: 0,
        last_activity_at: 0,
    }
}

fn queue_entry(id: i64, session_id: i64, status: crate::MergeStatus) -> MergeQueueEntry {
    MergeQueueEntry {
        id,
        session_id,
        head_commit: "abcdef1234567890".into(),
        base_commit: "0123456789abcdef".into(),
        status,
        merged_tree: Some("tree".into()),
        details_json: None,
        created_at: 0,
        updated_at: 0,
    }
}

/// Liveness visits every live session, and has side effects, so a claim nothing
/// overlaps must not work it out. A session whose process is gone would be
/// recorded as exited if it did.
#[test]
fn a_claim_nothing_overlaps_does_not_assess_other_sessions() {
    let (repo, _git) = landing_fixture();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let me = broker.start_worktree("claimer", None).unwrap();
    let other = broker.start_worktree("other", None).unwrap();
    let gone_pid = i64::from(i32::MAX);
    rusqlite::Connection::open(broker.store().db_path())
        .unwrap()
        .execute(
            "UPDATE sessions SET pid = ?1 WHERE id = ?2",
            rusqlite::params![gone_pid, other.id],
        )
        .unwrap();

    broker.claim_lease(me.id, "src/mine.rs", None).unwrap();
    assert_ne!(
        broker.store().session(other.id).unwrap().status,
        SessionStatus::Exited,
        "a non-overlapping claim assessed an unrelated session"
    );

    broker.claim_lease(other.id, "src/theirs.rs", None).unwrap();
    let report = broker.claim_lease(me.id, "src/theirs.rs", None).unwrap();
    assert!(report.accepted);
    assert_eq!(
        broker.store().session(other.id).unwrap().status,
        SessionStatus::Exited,
        "an overlapping claim still assesses its holder"
    );
}

#[test]
fn the_landing_proof_skips_the_unsubmitted_commit_count_the_proof_never_reads() {
    let (repo, _git) = landing_fixture();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let session = broker.start_worktree("proof-no-count", None).unwrap();
    let worktree = Path::new(&session.worktree_path);
    let work_git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(worktree)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    };
    std::fs::write(worktree.join("unlanded.txt"), "never landed\n").unwrap();
    work_git(&["add", "unlanded.txt"]);
    work_git(&["commit", "-qm", "unlanded"]);
    let checkout = crate::GitRepo::discover(worktree).unwrap();
    let head = checkout.head_commit().unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());
    let counted = |name: &str| recorder.totals().1.get(name).copied().unwrap_or(0);

    let full = broker
        .head_delivery(&session, &checkout, &head, &[])
        .unwrap();
    assert!(!full.head_is_delivered);
    assert!(full.unsubmitted_commits > 0, "the finish path still counts");
    assert_eq!(counted("head_delivery_unsubmitted_count_skipped"), 0);

    let proof = broker
        .head_delivery_for_landing(&session, &checkout, &head, &[])
        .unwrap();
    assert!(!proof.head_is_delivered);
    assert!(!proof.on_remote_default && proof.default_landing.is_none());
    assert_eq!(proof.unsubmitted_commits, 0);
    assert_eq!(counted("head_delivery_unsubmitted_count_skipped"), 1);
}

/// The landing proof is decided on the fetched default branch alone, so the
/// frozen integration branch and the primary checkout are not searched.
#[test]
fn the_landing_proof_searches_only_the_default_branch() {
    let (repo, git) = landing_fixture();
    git(&["remote", "add", "origin", "."]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let session = broker.start_worktree("default-only", None).unwrap();
    let worktree = Path::new(&session.worktree_path);
    let work_git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(worktree)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    };
    std::fs::write(worktree.join("feature.txt"), "work\n").unwrap();
    work_git(&["add", "feature.txt"]);
    work_git(&["commit", "-qm", "feature"]);
    let checkout = crate::GitRepo::discover(worktree).unwrap();
    let head = checkout.head_commit().unwrap();
    // Three different tips: integration, the default branch holding a squash
    // of the work, and a primary checkout on neither.
    git(&["checkout", "-q", "-b", "frozen"]);
    git(&["commit", "--allow-empty", "-qm", "frozen integration"]);
    git(&["update-ref", "refs/heads/aethyme/integration", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    std::fs::write(repo.path().join("feature.txt"), "work\n").unwrap();
    git(&["add", "feature.txt"]);
    git(&["commit", "-qm", "squash"]);
    let squash = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &squash]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    git(&["checkout", "-q", "--detach", "HEAD~1"]);
    git(&["commit", "--allow-empty", "-qm", "elsewhere"]);

    let searches = crate::representation::test_landing_search_calls;
    let before = searches();
    let proof = broker
        .head_delivery_for_landing(&session, &checkout, &head, &[])
        .unwrap();
    let landing = proof.default_landing.expect("the squash landed the work");
    assert_eq!(landing.landed_by.as_deref(), Some(squash.as_str()));
    assert!(!proof.on_remote_default, "a squash is not ancestry");
    assert_eq!(searches(), before + 1, "only the default branch");

    // A commit the default branch does not hold is still not landed.
    std::fs::write(worktree.join("later.txt"), "unlanded\n").unwrap();
    work_git(&["add", "later.txt"]);
    work_git(&["commit", "-qm", "later"]);
    let moved = checkout.head_commit().unwrap();
    let before = searches();
    let proof = broker
        .head_delivery_for_landing(&session, &checkout, &moved, &[])
        .unwrap();
    assert!(proof.default_landing.is_none() && !proof.on_remote_default);
    assert_eq!(searches(), before + 1, "only the default branch");
}

/// The integration branch is a frozen ref that falls ever further behind the
/// default branch; the finish count must not walk and patch-hash all of that
/// distance (it ran ten minutes on a 29,000-commit gap).
#[test]
fn the_finish_count_skips_the_submission_plan_when_integration_is_far_behind() {
    use std::io::Write as _;

    let (repo, git) = landing_fixture();
    let first = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/heads/aethyme/integration", &first]);
    let mut stream = String::new();
    let count = super::finish::HEAD_DELIVERY_PLAN_WALK_BOUND + 8;
    for index in 0..count {
        let from = if index == 0 {
            format!("from {first}\n")
        } else {
            String::new()
        };
        stream.push_str(&format!(
            "commit refs/heads/stack\ncommitter t <t@t> {} +0000\ndata 3\nc{}\n{from}\n",
            1_700_000_000 + index,
            index % 10
        ));
    }
    let mut import = std::process::Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(repo.path())
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    import
        .stdin
        .take()
        .unwrap()
        .write_all(stream.as_bytes())
        .unwrap();
    assert!(import.wait().unwrap().success());
    git(&["reset", "-q", "--hard", "stack"]);

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(repo.path()).unwrap();
    let session = broker.start_worktree("far-behind", None).unwrap();
    let worktree = Path::new(&session.worktree_path);
    let work_git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(worktree)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    };
    std::fs::write(worktree.join("work.txt"), "work\n").unwrap();
    work_git(&["add", "work.txt"]);
    work_git(&["commit", "-qm", "work"]);
    let checkout = crate::GitRepo::discover(worktree).unwrap();
    let head = checkout.head_commit().unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());

    let delivery = broker
        .head_delivery(&session, &checkout, &head, &[])
        .unwrap();

    assert_eq!(delivery.unsubmitted_commits, 1);
    assert_eq!(
        recorder
            .totals()
            .1
            .get("head_delivery_plan_skipped_unbounded")
            .copied(),
        Some(1),
        "the plan walk over a far-behind integration branch was not skipped"
    );
}
