use super::*;

use std::collections::BTreeSet;

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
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

fn ref_exists(root: &Path, name: &str) -> bool {
    Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", name])
        .current_dir(root)
        .output()
        .unwrap()
        .status
        .success()
}

struct Fixture {
    _owner: tempfile::TempDir,
    _storage: crate::test_storage::TestStorage,
    root: PathBuf,
    remote: PathBuf,
    broker: crate::Broker,
}

fn fixture() -> Fixture {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    git(&root, &["add", ".gitignore", "base.txt"]);
    git(&root, &["commit", "-qm", "fixture"]);
    let remote = aethyme_testkit::ensure_origin(&root);
    git(&root, &["remote", "set-head", "origin", "main"]);
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root).unwrap();
    Fixture {
        _owner: owner,
        _storage: storage,
        root,
        remote,
        broker,
    }
}

impl Fixture {
    /// A branch on the remote, fetched into `refs/remotes/origin/<name>`.
    fn remote_branch(&self, name: &str) {
        git(&self.root, &["branch", name]);
        git(&self.root, &["push", "-q", "origin", name]);
        git(&self.root, &["branch", "-q", "-D", name]);
    }

    /// Delete the branch on the remote only; the tracking ref stays.
    fn delete_on_remote(&self, name: &str) {
        git(
            &self.remote,
            &["update-ref", "-d", &format!("refs/heads/{name}")],
        );
    }

    fn tracking(&self, name: &str) -> bool {
        ref_exists(&self.root, &format!("refs/remotes/origin/{name}"))
    }

    fn prune(&self, cap: usize) -> (RuleSummary, i64) {
        self.broker
            .prune_remote_tracking_refs(cap, Instant::now() + Duration::from_secs(60))
    }
}

#[test]
fn a_tracking_ref_of_a_branch_deleted_on_the_remote_is_removed() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    fixture.delete_on_remote("gone");
    assert!(fixture.tracking("gone"));

    let (rule, _) = fixture.prune(100);

    assert_eq!(rule.skipped, None, "{rule:?}");
    assert_eq!(rule.removed, 1, "{rule:?}");
    assert!(!fixture.tracking("gone"));
    assert!(fixture.tracking("main"));
}

#[test]
fn a_tracking_ref_of_a_branch_still_on_the_remote_is_kept() {
    let fixture = fixture();
    fixture.remote_branch("alive");
    fixture.remote_branch("gone");
    fixture.delete_on_remote("gone");

    let (rule, _) = fixture.prune(100);

    assert!(fixture.tracking("alive"));
    assert_eq!(
        rule.kept_by_reason.get("present_on_remote"),
        Some(&1),
        "{rule:?}"
    );
}

#[test]
fn the_default_branch_tracking_ref_is_never_pruned() {
    let remote_set: BTreeSet<String> = ["other".to_string()].into();
    let reference = TrackingRef {
        name: "main".into(),
        object_id: "0".repeat(40),
        symbolic: false,
    };
    assert_eq!(
        judge_tracking_ref(&reference, "main", &remote_set),
        Verdict::Keep("default_branch")
    );
}

#[test]
fn a_nonempty_listing_without_the_default_branch_prunes_nothing() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    fixture.remote_branch("other");
    fixture.delete_on_remote("main");
    fixture.delete_on_remote("gone");

    let (rule, _) = fixture.prune(100);

    assert_eq!(
        rule.skipped.as_deref(),
        Some("default_branch_missing_from_listing"),
        "{rule:?}"
    );
    assert!(fixture.tracking("main"), "origin/main must stay: {rule:?}");
    assert!(fixture.tracking("gone"));
    assert_eq!(rule.removed, 0);
}

#[test]
fn a_listing_whose_default_branch_commit_is_unknown_here_prunes_nothing() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    // Another repository answers for the remote: its main is a commit this
    // repository does not have.
    let other = fixture.root.with_file_name("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    git(
        &other,
        &["commit", "-q", "--allow-empty", "-m", "unrelated history"],
    );
    git(
        &fixture.root,
        &["remote", "set-url", "origin", other.to_str().unwrap()],
    );

    let (rule, _) = fixture.prune(100);

    assert_eq!(
        rule.skipped.as_deref(),
        Some("default_branch_missing_from_listing"),
        "{rule:?}"
    );
    assert!(fixture.tracking("gone"));
}

#[test]
fn a_tracking_ref_whose_tip_exists_only_on_that_ref_is_kept() {
    let fixture = fixture();
    // A branch with a commit nothing else holds once its local branch and the
    // remote branch are gone.
    git(&fixture.root, &["switch", "-q", "-c", "unique"]);
    git(
        &fixture.root,
        &["commit", "-q", "--allow-empty", "-m", "only work"],
    );
    git(&fixture.root, &["push", "-q", "origin", "unique"]);
    git(&fixture.root, &["switch", "-q", "main"]);
    git(&fixture.root, &["branch", "-q", "-D", "unique"]);
    fixture.remote_branch("contained");
    fixture.delete_on_remote("unique");
    fixture.delete_on_remote("contained");

    let (rule, _) = fixture.prune(100);

    assert_eq!(rule.skipped, None, "{rule:?}");
    assert!(
        fixture.tracking("unique"),
        "its commit would be lost: {rule:?}"
    );
    assert!(!fixture.tracking("contained"), "{rule:?}");
    assert_eq!(
        rule.kept_by_reason.get("tip_not_contained"),
        Some(&1),
        "{rule:?}"
    );
    assert_eq!(rule.removed, 1);
}

#[test]
fn a_tip_contained_in_a_local_branch_is_pruned() {
    let fixture = fixture();
    git(&fixture.root, &["switch", "-q", "-c", "kept-locally"]);
    git(
        &fixture.root,
        &["commit", "-q", "--allow-empty", "-m", "work"],
    );
    git(&fixture.root, &["push", "-q", "origin", "kept-locally"]);
    git(&fixture.root, &["switch", "-q", "main"]);
    fixture.delete_on_remote("kept-locally");

    let (rule, _) = fixture.prune(100);

    assert!(!fixture.tracking("kept-locally"), "{rule:?}");
    assert_eq!(rule.removed, 1, "{rule:?}");
}

#[test]
fn the_remote_head_symref_is_never_pruned() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    fixture.delete_on_remote("gone");
    assert!(fixture.tracking("HEAD"));

    let (rule, _) = fixture.prune(100);

    assert!(fixture.tracking("HEAD"), "{rule:?}");
    assert_eq!(
        rule.kept_by_reason.get("symbolic_ref"),
        Some(&1),
        "{rule:?}"
    );
    assert!(!fixture.tracking("gone"));
}

#[test]
fn an_empty_remote_listing_prunes_nothing() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    for name in ["gone", "main"] {
        fixture.delete_on_remote(name);
    }

    let (rule, _) = fixture.prune(100);

    assert_eq!(
        rule.skipped.as_deref(),
        Some("remote_listing_empty"),
        "{rule:?}"
    );
    assert!(fixture.tracking("gone"));
    assert_eq!(rule.removed, 0);
}

#[test]
fn an_unreachable_remote_prunes_nothing() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    fixture.delete_on_remote("gone");
    git(
        &fixture.root,
        &["remote", "set-url", "origin", "/nonexistent/remote.git"],
    );

    let (rule, gap) = fixture.prune(100);

    assert_eq!(
        rule.skipped.as_deref(),
        Some("remote_listing_unavailable"),
        "{rule:?}"
    );
    assert!(fixture.tracking("gone"));
    assert_eq!(gap, RETRY_INTERVAL_MS);
}

#[test]
fn a_nonstandard_fetch_refspec_prunes_nothing() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    fixture.delete_on_remote("gone");
    git(
        &fixture.root,
        &[
            "config",
            "--add",
            "remote.origin.fetch",
            "+refs/pull/*/head:refs/remotes/origin/pr/*",
        ],
    );

    let (rule, _) = fixture.prune(100);

    assert_eq!(
        rule.skipped.as_deref(),
        Some("nonstandard_fetch_refspec"),
        "{rule:?}"
    );
    assert!(fixture.tracking("gone"));
}

#[test]
fn refs_of_other_remotes_are_never_touched() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    fixture.delete_on_remote("gone");
    let other = fixture.root.with_file_name("other.git");
    git(
        &fixture.root,
        &["init", "--bare", "-q", other.to_str().unwrap()],
    );
    git(
        &fixture.root,
        &["remote", "add", "upstream", other.to_str().unwrap()],
    );
    let tip = git(&fixture.root, &["rev-parse", "HEAD"]);
    git(
        &fixture.root,
        &["update-ref", "refs/remotes/upstream/vanished", &tip],
    );

    let (rule, _) = fixture.prune(100);

    assert_eq!(rule.removed, 1, "{rule:?}");
    assert!(ref_exists(&fixture.root, "refs/remotes/upstream/vanished"));
}

#[test]
fn a_ref_that_moved_since_it_was_read_is_kept() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    let stale = git(&fixture.root, &["rev-parse", "refs/remotes/origin/gone"]);
    // The ref moves after the listing read it.
    git(
        &fixture.root,
        &["commit", "-q", "--allow-empty", "-m", "moved"],
    );
    let moved = git(&fixture.root, &["rev-parse", "HEAD"]);
    git(
        &fixture.root,
        &["update-ref", "refs/remotes/origin/gone", &moved],
    );
    let reference = TrackingRef {
        name: "gone".into(),
        object_id: stale,
        symbolic: false,
    };

    let (removed, failed) = delete_tracking_refs(
        &fixture.root,
        "origin",
        &[&reference],
        Instant::now() + Duration::from_secs(30),
    );

    assert!(removed.is_empty());
    assert_eq!(failed, 1);
    assert!(fixture.tracking("gone"));
}

#[test]
fn one_moved_ref_does_not_keep_the_rest_of_the_batch() {
    let fixture = fixture();
    fixture.remote_branch("a");
    fixture.remote_branch("b");
    let a = git(&fixture.root, &["rev-parse", "refs/remotes/origin/a"]);
    let b = git(&fixture.root, &["rev-parse", "refs/remotes/origin/b"]);
    git(
        &fixture.root,
        &["commit", "-q", "--allow-empty", "-m", "moved"],
    );
    let moved = git(&fixture.root, &["rev-parse", "HEAD"]);
    git(
        &fixture.root,
        &["update-ref", "refs/remotes/origin/b", &moved],
    );
    let refs = [
        TrackingRef {
            name: "a".into(),
            object_id: a,
            symbolic: false,
        },
        TrackingRef {
            name: "b".into(),
            object_id: b,
            symbolic: false,
        },
    ];

    let (removed, failed) = delete_tracking_refs(
        &fixture.root,
        "origin",
        &[&refs[0], &refs[1]],
        Instant::now() + Duration::from_secs(30),
    );

    assert_eq!(removed, vec!["a".to_string()]);
    assert_eq!(failed, 1);
    assert!(!fixture.tracking("a"));
    assert!(fixture.tracking("b"));
}

#[test]
fn a_pass_removes_at_most_its_cap_and_the_rest_waits_for_the_next() {
    let fixture = fixture();
    for name in ["g1", "g2", "g3"] {
        fixture.remote_branch(name);
    }
    for name in ["g1", "g2", "g3"] {
        fixture.delete_on_remote(name);
    }

    let (rule, gap) = fixture.prune(2);

    assert_eq!(rule.removed, 2, "{rule:?}");
    assert_eq!(rule.kept_by_reason.get("pass_cap"), Some(&1), "{rule:?}");
    assert_eq!(gap, BUSY_INTERVAL_MS);
    let (rule, _) = fixture.prune(2);
    assert_eq!(rule.removed, 1, "{rule:?}");
    assert!(!fixture.tracking("g3"));
}

#[test]
fn the_lane_is_gated_per_hour_and_cheap_when_nothing_qualifies() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    fixture.delete_on_remote("gone");

    let first = fixture
        .broker
        .run_ref_backlog_lane()
        .expect("first pass runs");
    assert_eq!(first.remote_tracking.removed, 1, "{first:?}");
    assert!(
        fixture
            .broker
            .store_ref()
            .meta_get(SUMMARY_KEY)
            .unwrap()
            .is_some(),
        "the summary is recorded"
    );

    // Due again only after the gap: a new stale ref waits.
    fixture.remote_branch("gone2");
    fixture.delete_on_remote("gone2");
    assert!(fixture.broker.run_ref_backlog_lane().is_none());
    assert!(fixture.tracking("gone2"));
}

#[test]
fn the_opt_out_turns_the_lane_off() {
    let fixture = fixture();
    fixture.remote_branch("gone");
    fixture.delete_on_remote("gone");
    std::fs::create_dir_all(fixture.root.join(".aethyme")).unwrap();
    std::fs::write(
        fixture.root.join(".aethyme/config.toml"),
        "[cleanup]\nprune_stale_git_litter = false\n",
    )
    .unwrap();

    assert!(!enabled(&fixture.root));
    assert!(fixture.broker.run_ref_backlog_lane().is_none());
    assert!(fixture.tracking("gone"));
}

#[test]
fn the_lane_removes_stale_pack_temp_files_of_the_repository_and_keeps_young_ones() {
    let fixture = fixture();
    let pack_dir = fixture.root.join(".git/objects/pack");
    std::fs::create_dir_all(&pack_dir).unwrap();
    let old = pack_dir.join("tmp_idx_old");
    let young = pack_dir.join("tmp_idx_young");
    for path in [&old, &young] {
        std::fs::write(path, b"x").unwrap();
    }
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(2 * 24 * 3600))
        .unwrap();

    let summary = fixture.broker.run_ref_backlog_lane().expect("a pass runs");

    assert_eq!(summary.pack_tmp.removed, 1, "{summary:?}");
    assert!(!old.exists());
    assert!(
        young.exists(),
        "a young temp file may belong to a live pack operation"
    );
    // Gated: a new stale file waits for the next hour.
    std::fs::write(&old, b"x").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(2 * 24 * 3600))
        .unwrap();
    assert!(fixture.broker.run_ref_backlog_lane().is_none());
    assert!(old.exists());
}
