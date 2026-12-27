//! Sessions start from, and can catch up with, the current default branch.
//!
//! `start` cut sessions from the default branch *as last fetched*: in a
//! repository nobody had fetched for a while, a new worktree started behind
//! while reporting `origin/main`. And a session that drifted had only a
//! printed command to catch up with. `start` now refreshes the default branch
//! first, and `broker sync` catches a session up when that is safe.
//!
//! Every case runs against a local bare repository reached through a fake
//! `ssh` behind a GitHub-shaped `origin`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");

const FAKE_SSH: &str = r#"#!/bin/sh
case "$*" in
  *git-upload-pack*) exec git-upload-pack "$AETHYME_TEST_GIT_REMOTE" ;;
  *git-receive-pack*) exec git-receive-pack "$AETHYME_TEST_GIT_REMOTE" ;;
esac
exit 64
"#;

const FAKE_GH: &str = r#"#!/bin/sh
if [ "$1" = "pr" ] && [ "$2" = "list" ]; then printf '[]\n'; exit 0; fi
exit 64
"#;

fn git_output(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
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
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string()
}

fn git(cwd: &Path, args: &[&str]) {
    git_output(cwd, args);
}

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
    remote: PathBuf,
    bin: PathBuf,
}

impl Fixture {
    /// A verify-only repository with the push lane enabled, pushed to a bare
    /// remote, with `origin/HEAD` set so the default branch is tracked.
    fn new() -> Self {
        Self::with_vcs("auto")
    }

    fn with_vcs(backend: &str) -> Self {
        let tmp = tempfile::Builder::new()
            .prefix("sync path's ")
            .tempdir()
            .unwrap();
        let repo = tmp.path().join("repo");
        let remote = tmp.path().join("remote.git");
        let bin = tmp.path().join("bin");
        for dir in [&repo, &remote, &bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for (name, body) in [("ssh", FAKE_SSH), ("gh", FAKE_GH)] {
            let path = bin.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        git(&remote, &["init", "--bare", "-q", "-b", "main"]);
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(
            repo.join(".gitignore"),
            ".aethyme/*\n!.aethyme/config.toml\nignored/\n",
        )
        .unwrap();
        std::fs::write(repo.join("tracked.txt"), "base\n").unwrap();
        std::fs::write(repo.join("other.txt"), "other\n").unwrap();
        std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
        std::fs::write(
            repo.join(".aethyme/config.toml"),
            format!(
                "[promote]\nmode = \"verify-only\"\n\n[delivery]\npush_session_branches = true\n\n\
                 [vcs]\nbackend = \"{backend}\"\n"
            ),
        )
        .unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "init"]);
        git(
            &repo,
            &["remote", "add", "origin", "git@github.com:acme/project.git"],
        );
        let ssh = bin.join("ssh");
        let quoted_ssh = ssh.to_str().unwrap().replace('\'', "'\\''");
        let ssh_command = format!("sh '{quoted_ssh}'");
        git(&repo, &["config", "core.sshCommand", &ssh_command]);
        let fixture = Self {
            tmp,
            repo,
            remote,
            bin,
        };
        fixture.git_env(&["push", "-qu", "origin", "main"]);
        git(
            &fixture.repo,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        fixture
    }

    fn git_env(&self, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.repo)
            .env("AETHYME_TEST_GIT_REMOTE", &self.remote)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Another clone lands a commit on the remote's default branch. This
    /// repository's `origin/main` stays at the last fetch: the stale-cache
    /// case `start` must not inherit.
    fn land_on_remote_only(&self, file: &str, body: &str) -> String {
        let other = self.tmp.path().join(format!("other-{file}-{}", body.len()));
        git(
            self.tmp.path(),
            &[
                "clone",
                "-q",
                self.remote.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        std::fs::write(other.join(file), body).unwrap();
        git(&other, &["add", file]);
        git(&other, &["commit", "-qm", "merged elsewhere"]);
        git(&other, &["push", "-q", "origin", "main"]);
        git_output(&other, &["rev-parse", "HEAD"])
    }

    fn run_in(&self, cwd: &Path, args: &[&str], remote: &Path) -> Output {
        Command::new(CLI)
            .args(args)
            .current_dir(cwd)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("AETHYME_HOST_STATE_DIR", self.tmp.path().join("host-state"))
            .env("AETHYME_TEST_GIT_REMOTE", remote)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in(&self.repo, args, &self.remote)
    }

    fn unreachable(&self) -> PathBuf {
        self.tmp.path().join("no-such-remote.git")
    }

    fn start(&self, task: &str) -> serde_json::Value {
        json(&self.run(&["start", "--task", task, "--short-name", task, "--json"]))
    }

    /// A session with one committed change to `file`.
    fn session_changing(&self, file: &str, body: &str) -> (i64, PathBuf) {
        let started = self.start("work");
        let id = started["id"].as_i64().unwrap();
        let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
        std::fs::write(worktree.join(file), body).unwrap();
        git(&worktree, &["add", file]);
        git(&worktree, &["commit", "-qm", "feat: session change"]);
        (id, worktree)
    }

    fn sync(&self, session: i64) -> Output {
        let id = session.to_string();
        self.run(&["sync", "--session", &id, "--json"])
    }
}

fn json(output: &Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json")
}

fn head(worktree: &Path) -> String {
    git_output(worktree, &["rev-parse", "HEAD"])
}

#[test]
fn start_begins_from_a_commit_pushed_after_the_last_fetch() {
    let fixture = Fixture::new();
    let cached = git_output(&fixture.repo, &["rev-parse", "origin/main"]);
    let landed = fixture.land_on_remote_only("other.txt", "moved on\n");

    let started = fixture.start("fresh");

    let base = &started["start_base"];
    assert_eq!(base["fetched"], true, "{started}");
    assert_ne!(base["commit"], cached, "{started}");
    assert_eq!(base["commit"], landed, "{started}");
    assert_eq!(base["behind_default_commits"], 0, "{started}");
    assert_eq!(
        started["adopted_head"], landed,
        "the session is anchored at the fresh tip"
    );
    let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
    assert_eq!(head(&worktree), landed, "the worktree itself moved");
}

#[test]
fn an_offline_implicit_start_refuses_before_creating_a_worktree() {
    let fixture = Fixture::new();
    let before = git_output(&fixture.repo, &["worktree", "list", "--porcelain"]);
    fixture.land_on_remote_only("other.txt", "moved on\n");
    let output = fixture.run_in(
        &fixture.repo,
        &[
            "start",
            "--task",
            "offline",
            "--short-name",
            "offline",
            "--json",
        ],
        &fixture.unreachable(),
    );
    assert!(!output.status.success());
    let error = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(error.contains("not freshly confirmed"), "{error}");
    assert!(error.contains("--base <commit>"), "{error}");
    assert_eq!(
        git_output(&fixture.repo, &["worktree", "list", "--porcelain"]),
        before,
        "failed refresh must not allocate another checkout"
    );
}

#[test]
fn an_offline_explicit_start_keeps_the_pin_and_reports_the_failed_fetch() {
    let fixture = Fixture::new();
    let pinned = git_output(&fixture.repo, &["rev-parse", "origin/main"]);
    fixture.land_on_remote_only("other.txt", "moved on\n");
    let started = json(&fixture.run_in(
        &fixture.repo,
        &["start", "--task", "pinned", "--base", &pinned, "--json"],
        &fixture.unreachable(),
    ));
    assert_eq!(started["start_base"]["evidence"], "explicit_base");
    assert_eq!(started["start_base"]["fetched"], false);
    assert!(started["start_base"]["fetch_error"].is_string());
    assert_eq!(started["start_base"]["commit"], pinned);
    assert_eq!(
        head(Path::new(started["worktree_path"].as_str().unwrap())),
        pinned
    );
}

#[test]
fn reusing_a_diverged_session_refuses_without_changing_its_checkout_or_task() {
    let fixture = Fixture::new();
    let (session_id, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land_on_remote_only("tracked.txt", "upstream\n");
    let before = head(&worktree);
    let store = aethyme_broker::BrokerStore::open_snapshot_in_repo(&fixture.repo).unwrap();
    let before_task = store.session(session_id).unwrap().task;
    drop(store);

    let output = fixture.run_in(
        &worktree,
        &["start", "--adopt", "--reuse", "--task", "again", "--json"],
        &fixture.remote,
    );

    assert!(!output.status.success());
    let refused: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(refused["schema"], "aethyme.broker-error/v1");
    assert_eq!(refused["error"]["code"], 3, "{refused}");
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(message.contains("have diverged"), "{refused}");
    assert!(message.contains("no checkout change was made"), "{refused}");
    assert_eq!(head(&worktree), before);
    assert_eq!(
        std::fs::read_to_string(worktree.join("tracked.txt")).unwrap(),
        "session\n"
    );
    let store = aethyme_broker::BrokerStore::open_snapshot_in_repo(&fixture.repo).unwrap();
    assert_eq!(store.session(session_id).unwrap().task, before_task);
}

#[test]
fn explicitly_pinned_reuse_reports_upstream_drift_without_moving_the_pin() {
    let fixture = Fixture::new();
    let pin = head(&fixture.repo);
    let started = json(&fixture.run(&["start", "--task", "pinned", "--base", &pin, "--json"]));
    let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
    std::fs::write(worktree.join("tracked.txt"), "session\n").unwrap();
    git(&worktree, &["add", "tracked.txt"]);
    git(&worktree, &["commit", "-qm", "feat: pinned session change"]);
    let before = head(&worktree);
    fixture.land_on_remote_only("tracked.txt", "upstream\n");

    let reused = json(&fixture.run_in(
        &worktree,
        &["start", "--adopt", "--reuse", "--task", "again", "--json"],
        &fixture.remote,
    ));

    let drift = &reused["default_branch"];
    assert_eq!(drift["behind"], 1, "{reused}");
    assert_eq!(drift["would_conflict"], true, "{reused}");
    assert_eq!(
        drift["conflicting_paths"],
        serde_json::json!(["tracked.txt"]),
        "{reused}"
    );
    assert_eq!(reused["base_freshness"]["target_commit"], pin);
    assert_eq!(head(&worktree), before);
}

#[test]
fn sync_rebases_an_unpublished_clean_branch_onto_the_default_branch() {
    let fixture = Fixture::new();
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    let landed = fixture.land_on_remote_only("other.txt", "moved on\n");

    let report = json(&fixture.sync(session));

    assert_eq!(report["outcome"], "synced", "{report}");
    assert_eq!(report["strategy"], "rebase", "{report}");
    assert_eq!(report["behind_before"], 1, "{report}");
    assert_eq!(
        report["next_action"],
        format!("aethyme broker push --session {session}"),
        "{report}"
    );
    assert_eq!(
        git_output(&worktree, &["rev-parse", "HEAD~1"]),
        landed,
        "the session commit now sits on the fetched tip"
    );
    assert_eq!(
        git_output(&worktree, &["rev-list", "--merges", "--count", "HEAD"]),
        "0",
        "a rebase leaves no merge commit"
    );
}

#[test]
fn sync_merges_into_a_published_branch_without_rewriting_it() {
    let fixture = Fixture::new();
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    let published = head(&worktree);
    json(&fixture.run(&["push", "--session", &session.to_string(), "--json"]));
    let landed = fixture.land_on_remote_only("other.txt", "moved on\n");

    let report = json(&fixture.sync(session));

    assert_eq!(report["outcome"], "synced", "{report}");
    assert_eq!(report["strategy"], "merge", "{report}");
    let after = head(&worktree);
    assert_eq!(
        git_output(&worktree, &["rev-parse", "HEAD^1"]),
        published,
        "the published commit is kept as the first parent"
    );
    assert_eq!(git_output(&worktree, &["rev-parse", "HEAD^2"]), landed);
    assert_eq!(report["after"], after, "{report}");
    assert_eq!(
        report["next_action"],
        format!("aethyme broker push --session {session}"),
        "a sync never pushes, so the merge still needs publishing: {report}"
    );
}

/// The branch's tip on the bare remote, empty when it is not there.
fn remote_branch(fixture: &Fixture, branch: &str) -> String {
    git_output(
        &fixture.remote,
        &[
            "for-each-ref",
            "--format=%(objectname)",
            &format!("refs/heads/{branch}"),
        ],
    )
}

/// The 2026-10-03 report: "merged into published branch" read as "my branch
/// was published", while the merge only happened in the local worktree.
#[test]
fn sync_says_what_it_merged_into_what_and_that_nothing_was_pushed() {
    let fixture = Fixture::new();
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    json(&fixture.run(&["push", "--session", &session.to_string(), "--json"]));
    let branch = git_output(&worktree, &["branch", "--show-current"]);
    let published = remote_branch(&fixture, &branch);
    fixture.land_on_remote_only("other.txt", "moved on\n");

    let output = fixture.run(&["sync", "--session", &session.to_string()]);
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(output.status.success(), "{stdout}");
    assert!(
        stdout.contains(&format!("locally: merged origin/main into {branch}")),
        "{stdout}"
    );
    assert!(
        stdout.contains("Nothing was pushed: the remote branch is unchanged."),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("`aethyme broker push --session {session}`")),
        "{stdout}"
    );
    assert!(!stdout.contains("published branch"), "{stdout}");
    assert_eq!(
        remote_branch(&fixture, &branch),
        published,
        "sync must not move the remote branch"
    );
    assert_ne!(head(&worktree), published, "the local branch did move");
}

#[test]
fn sync_of_an_unpublished_branch_says_it_is_not_on_the_remote_yet() {
    let fixture = Fixture::new();
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    let branch = git_output(&worktree, &["branch", "--show-current"]);
    fixture.land_on_remote_only("other.txt", "moved on\n");

    let output = fixture.run(&["sync", "--session", &session.to_string()]);
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(output.status.success(), "{stdout}");
    assert!(
        stdout.contains(&format!("locally: rebased {branch} onto origin/main")),
        "{stdout}"
    );
    assert!(
        stdout.contains("Nothing was pushed: the branch is not on the remote yet."),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("`aethyme broker push --session {session}`")),
        "{stdout}"
    );
    assert_eq!(remote_branch(&fixture, &branch), "", "still unpublished");
}

#[test]
fn sync_refuses_a_dirty_tree_and_changes_nothing() {
    let fixture = Fixture::with_vcs("git");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land_on_remote_only("other.txt", "moved on\n");
    let before = head(&worktree);
    std::fs::write(worktree.join("tracked.txt"), "uncommitted\n").unwrap();

    let output = fixture.sync(session);

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(
        json_error::message(&output).contains("modified"),
        "{output:?}"
    );
    assert_eq!(head(&worktree), before);
}

#[test]
fn sync_refuses_an_untracked_file_and_leaves_it_in_place() {
    let fixture = Fixture::with_vcs("git");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land_on_remote_only("other.txt", "moved on\n");
    let before = head(&worktree);
    std::fs::write(worktree.join("scratch.txt"), "not yet added\n").unwrap();

    let output = fixture.sync(session);

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(
        json_error::message(&output).contains("0 modified and 1 untracked"),
        "{output:?}"
    );
    assert_eq!(head(&worktree), before);
    assert_eq!(
        std::fs::read_to_string(worktree.join("scratch.txt")).unwrap(),
        "not yet added\n"
    );
}

#[test]
fn sync_ignores_ignored_files_when_judging_the_tree_clean() {
    let fixture = Fixture::new();
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land_on_remote_only("other.txt", "moved on\n");
    std::fs::create_dir_all(worktree.join("ignored")).unwrap();
    std::fs::write(worktree.join("ignored/build.out"), "x\n").unwrap();

    let report = json(&fixture.sync(session));

    assert_eq!(report["outcome"], "synced", "{report}");
}

#[test]
fn sync_on_a_conflict_changes_nothing_and_lists_the_paths() {
    let fixture = Fixture::with_vcs("git");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land_on_remote_only("tracked.txt", "upstream\n");
    let before = head(&worktree);

    let output = fixture.sync(session);

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["outcome"], "conflict", "{report}");
    assert_eq!(report["strategy"], "none", "{report}");
    assert_eq!(report["conflicts"], serde_json::json!(["tracked.txt"]));
    assert_eq!(head(&worktree), before, "nothing was changed");
    assert!(
        git_output(&worktree, &["status", "--porcelain"]).is_empty(),
        "no merge or rebase was left behind"
    );
}

/// A fixture on the real JJ backend, when `AETHYME_TEST_REAL_JJ` names the
/// executable (as CI does).
fn real_jj_fixture() -> Option<Fixture> {
    let jj = std::env::var_os("AETHYME_TEST_REAL_JJ")?;
    let fixture = Fixture::with_vcs("jj");
    std::os::unix::fs::symlink(std::fs::canonicalize(jj).unwrap(), fixture.bin.join("jj")).unwrap();
    git(&fixture.repo, &["config", "user.name", "Fixture"]);
    git(
        &fixture.repo,
        &["config", "user.email", "fixture@example.invalid"],
    );
    Some(fixture)
}

#[test]
fn a_jj_start_records_each_part_of_the_file_write() {
    let Some(fixture) = real_jj_fixture() else {
        return;
    };
    fixture.start("record the file write");
    let log =
        std::fs::read_to_string(fixture.repo.join(".aethyme/logs/command-metrics.jsonl")).unwrap();
    let row: serde_json::Value = log
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|row| row["phase_timings_ms"]["jj_workspace_materialize"].is_u64())
        .unwrap_or_else(|| panic!("no start row times the file write: {log}"));
    // A span under a millisecond keeps only its count.
    for name in ["jj_materialize_sparse_reset", "jj_materialize_parent_check"] {
        assert!(
            row["phase_timings_ms"][name].is_u64() || row["phase_counts"][name].is_u64(),
            "{name}: {row}"
        );
    }
}

#[test]
fn a_jj_sync_rebases_under_pending_edits_and_keeps_them() {
    let Some(fixture) = real_jj_fixture() else {
        return;
    };
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    let landed = fixture.land_on_remote_only("other.txt", "moved on\n");
    std::fs::write(worktree.join("tracked.txt"), "uncommitted\n").unwrap();
    std::fs::write(worktree.join("new.txt"), "untracked\n").unwrap();

    let report = json(&fixture.sync(session));

    assert_eq!(report["outcome"], "synced", "{report}");
    assert_eq!(report["strategy"], "rebase", "{report}");
    assert_eq!(git_output(&worktree, &["rev-parse", "HEAD^"]), landed);
    let read = |name: &str| std::fs::read_to_string(worktree.join(name)).unwrap();
    assert_eq!(read("tracked.txt"), "uncommitted\n");
    assert_eq!(read("new.txt"), "untracked\n");
    assert_eq!(read("other.txt"), "moved on\n");
    assert_eq!(
        git_output(&worktree, &["show", "HEAD:tracked.txt"]),
        "session",
        "the pending edit stays out of the session's commit"
    );
}

#[test]
fn a_conflicted_jj_sync_is_reported_with_its_paths_and_resolution() {
    let Some(fixture) = real_jj_fixture() else {
        return;
    };
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land_on_remote_only("tracked.txt", "upstream\n");

    let output = fixture.sync(session);

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["outcome"], "conflict", "{report}");
    assert_eq!(report["conflicts"], serde_json::json!(["tracked.txt"]));
    assert!(
        report["manual_commands"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("jj resolve")),
        "{report}"
    );
    assert!(
        worktree
            .join(".aethyme/broker-action-required.md")
            .is_file()
    );
}

#[test]
fn sync_refuses_while_a_rebase_is_in_progress() {
    let fixture = Fixture::new();
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    // Pause a rebase on a conflict inside the session worktree.
    let landed = fixture.land_on_remote_only("tracked.txt", "upstream\n");
    git(
        &fixture.repo,
        &["fetch", "-q", fixture.remote.to_str().unwrap(), "main"],
    );
    let paused = Command::new("git")
        .args(["rebase", &landed])
        .current_dir(&worktree)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        !paused.status.success(),
        "the rebase must stop on a conflict"
    );

    let output = fixture.sync(session);

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(
        json_error::message(&output).contains("rebase is already in progress"),
        "{output:?}"
    );
}

#[path = "common/json_error.rs"]
mod json_error;

#[test]
fn sync_reports_the_git_error_when_merge_simulation_cannot_write_objects() {
    let fixture = Fixture::new();
    let (id, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land_on_remote_only("other.txt", "upstream\n");
    let before = head(&worktree);
    let real_git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|directory| directory.join("git"))
        .find(|path| path.is_file())
        .expect("Git is on the fixture PATH")
        .canonicalize()
        .unwrap();
    std::os::unix::fs::symlink(real_git, fixture.bin.join("passthrough-git")).unwrap();
    let wrapper = fixture.bin.join("git");
    std::fs::write(
        &wrapper,
        r#"#!/bin/sh
if [ "$1" = "merge-tree" ]; then
  printf '%s\n' 'fixture-object-write-denied' >&2
  exit 128
fi
exec "$(dirname "$0")/passthrough-git" "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

    let output = fixture.sync(id);
    assert!(
        !output.status.success(),
        "sync must refuse an unknown merge result"
    );
    let diagnostic = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        diagnostic.contains("could not compare the session"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains("merge-tree --write-tree"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains("fixture-object-write-denied"),
        "{diagnostic}"
    );
    assert_eq!(
        head(&worktree),
        before,
        "a failed comparison must not move HEAD"
    );
}
