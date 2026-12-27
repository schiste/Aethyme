//! `broker push` and `broker submit` catch a stale session branch up with the
//! default branch first (`session_freshen`): over 10 first-parent commits or
//! over 2 hours behind. Only a conflict refuses; nothing then is published.
//!
//! Every case runs against a local bare repository reached through a fake
//! `ssh` behind a GitHub-shaped `origin`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");

/// The first `upload-pack` (the freshening fetch) fails when `FAIL_FIRST_FETCH`
/// names a marker file that does not exist yet.
const FAKE_SSH: &str = r#"#!/bin/sh
case "$*" in
  *git-upload-pack*)
    if [ -n "$AETHYME_TEST_FAIL_FIRST_FETCH" ] && [ ! -e "$AETHYME_TEST_FAIL_FIRST_FETCH" ]; then
      : > "$AETHYME_TEST_FAIL_FIRST_FETCH"; exit 1
    fi
    exec git-upload-pack "$AETHYME_TEST_GIT_REMOTE" ;;
  *git-receive-pack*) exec git-receive-pack "$AETHYME_TEST_GIT_REMOTE" ;;
esac
exit 64
"#;

const FAKE_GH: &str = r#"#!/bin/sh
if [ "$1" = "pr" ] && [ "$2" = "list" ]; then printf '[]\n'; exit 0; fi
exit 64
"#;

fn git_output_env(cwd: &Path, args: &[&str], date: Option<&str>) -> String {
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t");
    if let Some(date) = date {
        command
            .env("GIT_COMMITTER_DATE", date)
            .env("GIT_AUTHOR_DATE", date);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string()
}

fn git_output(cwd: &Path, args: &[&str]) -> String {
    git_output_env(cwd, args, None)
}

fn git(cwd: &Path, args: &[&str]) {
    git_output(cwd, args);
}

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
    remote: PathBuf,
    bin: PathBuf,
    lands: std::cell::Cell<u32>,
    jj_config: PathBuf,
}

impl Fixture {
    /// A verify-only repository with the push lane enabled and `extra` config
    /// committed on the default branch, pushed to a bare remote.
    fn new(extra: &str) -> Self {
        Self::build(extra, true)
    }

    /// `push_enabled: false` leaves `push_session_branches` off.
    fn build(extra: &str, push_enabled: bool) -> Self {
        let tmp = tempfile::Builder::new()
            .prefix("freshen path's ")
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
        // `auto` picks the jj backend whenever a jj executable is on PATH, so
        // the git-path cases pin git and only the jj case opts into jj.
        let vcs = if extra.contains("[vcs]") {
            ""
        } else {
            "[vcs]\nbackend = \"git\"\n\n"
        };
        std::fs::write(
            repo.join(".aethyme/config.toml"),
            format!(
                "{vcs}[promote]\nmode = \"verify-only\"\n\n[delivery]\npush_session_branches = {push_enabled}\n\n{extra}"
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
        git(
            &repo,
            &["config", "core.sshCommand", &format!("sh '{quoted_ssh}'")],
        );
        let tmp_path = tmp.path().to_path_buf();
        let fixture = Self {
            tmp,
            repo,
            remote,
            bin,
            lands: std::cell::Cell::new(0),
            jj_config: tmp_path.join("jj-config"),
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

    /// Another clone lands `count` commits on the remote's default branch, the
    /// first touching `first_file` (`other.txt` unless a conflict is wanted),
    /// committed at `date` when given. This repository's `origin/main` stays
    /// at the last fetch.
    fn land(&self, count: u32, first_file: &str, date: Option<&str>) {
        let n = self.lands.get();
        self.lands.set(n + 1);
        let other = self.tmp.path().join(format!("other-{n}"));
        git(
            self.tmp.path(),
            &[
                "clone",
                "-q",
                self.remote.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        for index in 0..count {
            let file = if index == 0 {
                first_file.to_string()
            } else {
                format!("landed-{n}-{index}.txt")
            };
            std::fs::write(other.join(&file), format!("landed {n} {index}\n")).unwrap();
            git_output_env(&other, &["add", &file], date);
            git_output_env(&other, &["commit", "-qm", "merged elsewhere"], date);
        }
        git(&other, &["push", "-q", "origin", "main"]);
    }

    fn run_with(&self, cwd: &Path, args: &[&str], env: &[(&str, &Path)]) -> Output {
        let mut command = Command::new(CLI);
        command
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
            .env("AETHYME_TEST_GIT_REMOTE", &self.remote)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t");
        for (key, value) in env {
            command.env(key, value);
        }
        command.output().unwrap()
    }

    /// The jj user config location for jj-backed runs (a no-op for git).
    fn jj_env(&self) -> Vec<(&'static str, &Path)> {
        vec![("XDG_CONFIG_HOME", self.jj_config_dir())]
    }

    fn jj_config_dir(&self) -> &Path {
        self.jj_config.as_path()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(&self.repo, args, &[])
    }

    fn session_changing(&self, file: &str, body: &str) -> (i64, PathBuf) {
        let started =
            json(&self.run(&["start", "--task", "work", "--short-name", "work", "--json"]));
        let id = started["id"].as_i64().unwrap();
        let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
        std::fs::write(worktree.join(file), body).unwrap();
        git(&worktree, &["add", file]);
        git(&worktree, &["commit", "-qm", "feat: session change"]);
        (id, worktree)
    }

    fn push(&self, session: i64) -> Output {
        self.run(&["push", "--session", &session.to_string(), "--json"])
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

fn is_ancestor(repo: &Path, ancestor: &str, descendant: &str) -> bool {
    Command::new("git")
        .args(["merge-base", "--is-ancestor", ancestor, descendant])
        .current_dir(repo)
        .status()
        .unwrap()
        .success()
}

#[test]
fn a_branch_under_both_thresholds_is_pushed_as_it_is() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(10, "other.txt", None);
    let before = head(&worktree);

    let pushed = json(&fixture.push(session));

    assert_eq!(pushed["pushed_oid"], before, "{pushed}");
    assert_eq!(pushed["freshened"]["status"], "current", "{pushed}");
    assert_eq!(pushed["freshened"]["before_behind"], 10, "{pushed}");
    assert_eq!(head(&worktree), before);
}

#[test]
fn a_branch_over_ten_commits_behind_is_rebased_and_then_pushed() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);

    let pushed = json(&fixture.push(session));

    let freshened = &pushed["freshened"];
    assert_eq!(freshened["status"], "applied", "{pushed}");
    assert_eq!(freshened["reason"], "commits", "{pushed}");
    assert_eq!(freshened["strategy"], "rebase", "{pushed}");
    assert_eq!(freshened["before_behind"], 11, "{pushed}");
    assert_eq!(freshened["after_behind"], 0, "{pushed}");
    let after = head(&worktree);
    assert_ne!(after, before);
    assert_eq!(pushed["pushed_oid"], after, "{pushed}");
    let branch = git_output(&worktree, &["branch", "--show-current"]);
    assert_eq!(remote_branch(&fixture, &branch), after);
    assert!(is_ancestor(&worktree, "origin/main", &after));
}

#[test]
fn a_branch_over_two_hours_behind_is_rebased_even_with_one_commit_missing() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    let old = (std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 3600))
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    fixture.land(1, "other.txt", Some(&format!("{old} +0000")));
    let before = head(&worktree);

    let pushed = json(&fixture.push(session));

    assert_eq!(pushed["freshened"]["status"], "applied", "{pushed}");
    assert_eq!(pushed["freshened"]["reason"], "age", "{pushed}");
    assert_eq!(pushed["freshened"]["before_behind"], 1, "{pushed}");
    assert_ne!(head(&worktree), before);
}

#[test]
fn a_recent_single_commit_does_not_trigger_the_age_rule() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(1, "other.txt", None);
    let before = head(&worktree);

    let pushed = json(&fixture.push(session));

    assert_eq!(pushed["freshened"]["status"], "current", "{pushed}");
    assert_eq!(head(&worktree), before);
}

#[test]
fn a_conflict_refuses_names_the_paths_and_publishes_nothing() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "tracked.txt", None);
    let before = head(&worktree);
    let branch = git_output(&worktree, &["branch", "--show-current"]);

    let output = fixture.push(session);

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("tracked.txt"), "{text}");
    assert!(
        text.contains(&format!("aethyme broker sync --session {session}")),
        "{text}"
    );
    assert!(text.contains("nothing was published"), "{text}");
    // `--json` prints one object carrying `freshened`, like submit does.
    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["pushed"], false, "{text}");
    assert_eq!(printed["freshened"]["status"], "refused_conflict", "{text}");
    assert_eq!(
        printed["freshened"]["conflicts"],
        serde_json::json!(["tracked.txt"]),
        "{text}"
    );
    assert_eq!(remote_branch(&fixture, &branch), "", "nothing pushed");
    assert_eq!(head(&worktree), before, "nothing changed locally");
    assert!(git_output(&worktree, &["status", "--porcelain"]).is_empty());
}

#[test]
fn a_dirty_worktree_skips_freshening_with_a_notice_and_still_pushes() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);
    std::fs::write(worktree.join("other.txt"), "uncommitted\n").unwrap();

    let pushed = json(&fixture.push(session));

    let freshened = &pushed["freshened"];
    assert_eq!(freshened["status"], "skipped", "{pushed}");
    assert_eq!(freshened["skipped_reason"], "dirty_worktree", "{pushed}");
    assert!(
        freshened["notice"]
            .as_str()
            .unwrap()
            .contains("uncommitted changes"),
        "{pushed}"
    );
    assert_eq!(pushed["pushed_oid"], before, "{pushed}");
    assert_eq!(head(&worktree), before);
}

#[test]
fn mode_off_never_freshens() {
    let fixture = Fixture::new("[session_freshen]\nmode = \"off\"\n");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);

    let pushed = json(&fixture.push(session));

    assert_eq!(
        pushed["freshened"]["skipped_reason"], "disabled",
        "{pushed}"
    );
    assert_eq!(pushed["pushed_oid"], before, "{pushed}");
    assert_eq!(head(&worktree), before);
}

#[test]
fn configured_thresholds_replace_the_defaults() {
    let fixture = Fixture::new("[session_freshen]\nbehind_threshold_commits = 2\n");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(3, "other.txt", None);
    let before = head(&worktree);

    let pushed = json(&fixture.push(session));

    assert_eq!(pushed["freshened"]["status"], "applied", "{pushed}");
    assert_ne!(head(&worktree), before);
}

#[test]
fn a_failed_fetch_warns_and_the_push_proceeds_unfreshened() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);
    let marker = fixture.tmp.path().join("fail-first-fetch");

    let output = fixture.run_with(
        &fixture.repo,
        &["push", "--session", &session.to_string(), "--json"],
        &[("AETHYME_TEST_FAIL_FIRST_FETCH", &marker)],
    );
    let pushed = json(&output);

    let freshened = &pushed["freshened"];
    assert_eq!(freshened["status"], "failed", "{pushed}");
    assert_eq!(freshened["skipped_reason"], "fetch_failed", "{pushed}");
    assert!(
        freshened["notice"].as_str().unwrap().contains("warning"),
        "{pushed}"
    );
    assert_eq!(pushed["pushed_oid"], before, "{pushed}");
    assert_eq!(head(&worktree), before);
}

#[test]
fn an_already_published_branch_gets_the_default_branch_merged_and_is_fast_forwarded() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    let first = json(&fixture.push(session));
    let published = first["pushed_oid"].as_str().unwrap().to_string();
    let branch = git_output(&worktree, &["branch", "--show-current"]);
    fixture.land(11, "other.txt", None);
    std::fs::write(worktree.join("extra.txt"), "more\n").unwrap();
    git(&worktree, &["add", "extra.txt"]);
    git(&worktree, &["commit", "-qm", "feat: more"]);

    // The first push's fetch is inside the 60 s reuse window, so the tracking
    // ref would stand for a fresh one; turn the reuse off to see the landed
    // commits (the window itself is covered by the push fetch-reuse tests).
    let pushed = json(&fixture.run_with(
        &fixture.repo,
        &["push", "--session", &session.to_string(), "--json"],
        &[("AETHYME_PUSH_FETCH_REUSE", Path::new("off"))],
    ));

    let freshened = &pushed["freshened"];
    assert_eq!(freshened["status"], "applied", "{pushed}");
    assert_eq!(freshened["strategy"], "merge", "{pushed}");
    let after = head(&worktree);
    assert_eq!(pushed["pushed_oid"], after, "{pushed}");
    assert_eq!(remote_branch(&fixture, &branch), after);
    assert!(
        is_ancestor(&worktree, &published, &after),
        "published history is kept, so the remote branch only moved forward"
    );
    assert!(is_ancestor(&worktree, "origin/main", &after));
    // A fast-forward needs no lease: the push was a plain one.
    assert_eq!(pushed["previous_remote_oid"], published, "{pushed}");
}

#[test]
fn a_default_branch_fetch_inside_the_reuse_window_is_not_repeated() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    json(&fixture.push(session));
    fixture.land(11, "other.txt", None);
    std::fs::write(worktree.join("extra.txt"), "more\n").unwrap();
    git(&worktree, &["add", "extra.txt"]);
    git(&worktree, &["commit", "-qm", "feat: more"]);
    let before = head(&worktree);

    let pushed = json(&fixture.push(session));

    assert_eq!(pushed["freshened"]["status"], "current", "{pushed}");
    // The 11 landed commits were not fetched before the staleness decision.
    assert_eq!(pushed["freshened"]["before_behind"], 0, "{pushed}");
    assert_eq!(pushed["pushed_oid"], before, "{pushed}");
}

#[test]
fn an_unauthorized_push_leaves_a_stale_branch_untouched() {
    let fixture = Fixture::build("", false);
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);

    let output = fixture.push(session);

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert_eq!(
        head(&worktree),
        before,
        "a refused push never rewrites the branch"
    );
}

#[test]
fn a_detached_head_is_not_freshened_in_the_branchs_place() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);
    let branch = git_output(&worktree, &["branch", "--show-current"]);
    git(&worktree, &["checkout", "-q", "--detach"]);

    let pushed = json(&fixture.push(session));

    assert_eq!(
        pushed["freshened"]["skipped_reason"], "branch_mismatch",
        "{pushed}"
    );
    assert_eq!(
        git_output(&worktree, &["rev-parse", &format!("refs/heads/{branch}")]),
        before,
        "the session branch was not rewritten"
    );
    assert_eq!(head(&worktree), before);
}

#[test]
fn a_published_branch_with_a_pruned_tracking_ref_is_merged_not_rebased() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    let first = json(&fixture.push(session));
    let published = first["pushed_oid"].as_str().unwrap().to_string();
    let branch = git_output(&worktree, &["branch", "--show-current"]);
    git(
        &fixture.repo,
        &["update-ref", "-d", &format!("refs/remotes/origin/{branch}")],
    );
    fixture.land(11, "other.txt", None);

    let pushed = json(&fixture.run_with(
        &fixture.repo,
        &["push", "--session", &session.to_string(), "--json"],
        &[("AETHYME_PUSH_FETCH_REUSE", Path::new("off"))],
    ));

    assert_eq!(pushed["freshened"]["strategy"], "merge", "{pushed}");
    let after = head(&worktree);
    assert!(
        is_ancestor(&worktree, &published, &after),
        "published history is kept"
    );
    assert_eq!(remote_branch(&fixture, &branch), after);
}

/// An earlier commit conflicts with the default branch while the tips merge
/// cleanly (the second commit reverts the first).
fn session_with_a_reverted_conflict(fixture: &Fixture) -> (i64, PathBuf) {
    let started = json(&fixture.run_with(
        &fixture.repo,
        &["start", "--task", "work", "--short-name", "work", "--json"],
        &fixture.jj_env(),
    ));
    let id = started["id"].as_i64().unwrap();
    let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
    for (body, message) in [("session\n", "feat: change"), ("base\n", "revert: change")] {
        std::fs::write(worktree.join("tracked.txt"), body).unwrap();
        git(&worktree, &["add", "tracked.txt"]);
        git(&worktree, &["commit", "-qm", message]);
    }
    (id, worktree)
}

#[test]
fn a_git_rebase_that_fails_midway_is_restored_and_the_push_goes_on_unfreshened() {
    let fixture = Fixture::new("");
    let (session, worktree) = session_with_a_reverted_conflict(&fixture);
    fixture.land(11, "tracked.txt", None);
    let before = head(&worktree);
    let branch = git_output(&worktree, &["branch", "--show-current"]);

    let pushed = json(&fixture.push(session));

    assert_eq!(pushed["freshened"]["status"], "failed", "{pushed}");
    assert_eq!(
        pushed["freshened"]["skipped_reason"], "sync_failed",
        "{pushed}"
    );
    assert_eq!(head(&worktree), before, "the worktree was restored");
    assert!(git_output(&worktree, &["status", "--porcelain"]).is_empty());
    assert_eq!(git_output(&worktree, &["branch", "--show-current"]), branch);
    assert_eq!(pushed["pushed_oid"], before, "{pushed}");
}

#[test]
fn a_jj_rebase_that_conflicts_midway_is_undone_and_refused() {
    let Some(jj) = std::env::var_os("AETHYME_TEST_REAL_JJ") else {
        return;
    };
    let fixture = Fixture::new("[vcs]\nbackend = 'jj'\n");
    std::os::unix::fs::symlink(std::fs::canonicalize(jj).unwrap(), fixture.bin.join("jj")).unwrap();
    git(&fixture.repo, &["config", "user.name", "Fixture"]);
    git(
        &fixture.repo,
        &["config", "user.email", "fixture@example.invalid"],
    );
    let (session, worktree) = session_with_a_reverted_conflict(&fixture);
    fixture.land(11, "tracked.txt", None);
    let before = head(&worktree);
    let branch = git_output(&worktree, &["branch", "--show-current"]);
    let branch_ref = format!("refs/heads/{branch}");
    let branch_before = git_output(&worktree, &["rev-parse", &branch_ref]);

    let output = fixture.run_with(
        &fixture.repo,
        &["push", "--session", &session.to_string(), "--json"],
        &fixture.jj_env(),
    );

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        printed["freshened"]["status"], "refused_conflict",
        "{printed}"
    );
    assert_eq!(head(&worktree), before, "{printed}");
    assert_eq!(
        git_output(&worktree, &["rev-parse", &branch_ref]),
        branch_before
    );
    assert_eq!(remote_branch(&fixture, &branch), "", "nothing pushed");
    assert!(git_output(&worktree, &["status", "--porcelain"]).is_empty());
}

#[test]
fn a_stacked_session_is_skipped_with_a_notice() {
    let fixture = Fixture::new("");
    let (parent, _parent_worktree) = fixture.session_changing("tracked.txt", "parent\n");
    json(&fixture.push(parent));
    let started = json(&fixture.run(&[
        "start",
        "--task",
        "child",
        "--short-name",
        "child",
        "--stack-on",
        &parent.to_string(),
        "--json",
    ]));
    let child = started["id"].as_i64().unwrap();
    let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
    std::fs::write(worktree.join("child.txt"), "child\n").unwrap();
    git(&worktree, &["add", "child.txt"]);
    git(&worktree, &["commit", "-qm", "feat: child"]);
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);

    let pushed = json(&fixture.push(child));

    assert_eq!(
        pushed["freshened"]["skipped_reason"], "stacked_session",
        "{pushed}"
    );
    assert_eq!(pushed["pushed_oid"], before, "{pushed}");
    assert_eq!(head(&worktree), before);
}

#[test]
fn submit_freshens_a_stale_branch_before_verifying() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);

    let output = fixture.run(&["submit", "--session", &session.to_string(), "--json"]);
    let text = String::from_utf8_lossy(&output.stdout).to_string();

    assert_ne!(head(&worktree), before, "{text}{:?}", output.stderr);
    assert!(is_ancestor(&worktree, "origin/main", &head(&worktree)));
    assert!(text.contains("\"freshened\""), "{text}");
    assert!(text.contains("\"applied\""), "{text}");
    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["file_rules"]["head"], head(&worktree));
    assert_eq!(
        printed["file_rules"]["base"],
        git_output(&worktree, &["rev-parse", "origin/main"])
    );
}

#[test]
fn submit_refuses_function_growth_only_visible_after_catch_up() {
    let fixture = Fixture::new("[session_freshen]\nbehind_threshold_commits = 1\n");
    let base = "def a(): pass\ndef b(): pass\ndef c(): pass\n";
    let main_file = fixture.repo.join("lib.py");
    std::fs::write(&main_file, base).unwrap();
    git(&fixture.repo, &["add", "lib.py"]);
    git(&fixture.repo, &["commit", "-qm", "three functions"]);
    fixture.git_env(&["push", "-q", "origin", "main"]);
    let (session, worktree) =
        fixture.session_changing("lib.py", &format!("{base}def session(): pass\n"));

    // Both branches have four functions independently. Their clean replay has five.
    std::fs::write(&main_file, format!("def upstream(): pass\n{base}")).unwrap();
    git(&fixture.repo, &["commit", "-qam", "one upstream function"]);
    fixture.git_env(&["push", "-q", "origin", "main"]);
    fixture.land(1, "other.txt", None);

    let output = fixture.run(&["submit", "--session", &session.to_string(), "--json"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["submitted"], false, "{printed}");
    assert_eq!(printed["file_rules"]["head"], head(&worktree));
    assert_eq!(printed["file_rules"]["blocked"], true, "{printed}");
}

#[test]
fn submit_refuses_on_a_conflict_before_verifying_anything() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "tracked.txt", None);
    let before = head(&worktree);

    let output = fixture.run(&["submit", "--session", &session.to_string(), "--json"]);

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("tracked.txt"), "{text}");
    assert!(text.contains("refused_conflict"), "{text}");
    // Only the freshening refusal prints `submitted: false`; a rejection by the
    // submission itself does not.
    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["submitted"], false, "{text}");
    assert_eq!(head(&worktree), before);
    assert!(git_output(&worktree, &["status", "--porcelain"]).is_empty());
}

// Set AETHYME_TEST_REAL_JJ to an absolute executable path to exercise the
// colocated backend.
#[test]
fn a_colocated_jj_session_is_freshened_too() {
    let Some(jj) = std::env::var_os("AETHYME_TEST_REAL_JJ") else {
        return;
    };
    let fixture = Fixture::new("[vcs]\nbackend = 'jj'\n");
    std::os::unix::fs::symlink(std::fs::canonicalize(jj).unwrap(), fixture.bin.join("jj")).unwrap();
    git(&fixture.repo, &["config", "user.name", "Fixture"]);
    git(
        &fixture.repo,
        &["config", "user.email", "fixture@example.invalid"],
    );
    let jj_config = fixture.tmp.path().join("jj-config");
    let env = [("XDG_CONFIG_HOME", jj_config.as_path())];
    let run = |args: &[&str]| json(&fixture.run_with(&fixture.repo, args, &env));
    let started = run(&["start", "--task", "jj work", "--json"]);
    let session = started["id"].as_i64().unwrap();
    let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
    assert!(worktree.join(".jj").exists(), "{started}");
    std::fs::write(worktree.join("tracked.txt"), "session\n").unwrap();
    git(&worktree, &["add", "tracked.txt"]);
    git(&worktree, &["commit", "-qm", "feat: session change"]);
    fixture.land(11, "other.txt", None);

    let pushed = run(&["push", "--session", &session.to_string(), "--json"]);

    assert_eq!(pushed["freshened"]["status"], "applied", "{pushed}");
    assert!(is_ancestor(
        &worktree,
        "origin/main",
        pushed["pushed_oid"].as_str().unwrap()
    ));
}

/// Another invocation holding the session's catch-up lock, until dropped.
struct HeldLock(std::process::Child);

impl Drop for HeldLock {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn hold_session_lock(fixture: &Fixture, session: i64) -> HeldLock {
    use std::io::BufRead;
    let path = fixture
        .repo
        .join(".aethyme/run")
        .join(format!("session-freshen-{session}.lock"));
    let mut child = Command::new("python3")
        .args([
            "-c",
            "import fcntl, sys, time\n\
             f = open(sys.argv[1], 'a')\n\
             fcntl.flock(f, fcntl.LOCK_EX)\n\
             print('held', flush=True)\n\
             time.sleep(60)",
            path.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "held");
    HeldLock(child)
}

fn short_wait() -> Vec<(&'static str, &'static Path)> {
    vec![("AETHYME_FRESHEN_LOCK_WAIT_MS", Path::new("300"))]
}

#[test]
fn a_push_skips_freshening_while_another_catch_up_holds_the_session() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);
    let _held = hold_session_lock(&fixture, session);

    let output = fixture.run_with(
        &fixture.repo,
        &["push", "--session", &session.to_string(), "--json"],
        &short_wait(),
    );

    let pushed = json(&output);
    assert_eq!(pushed["freshened"]["skipped_reason"], "locked", "{pushed}");
    assert_eq!(head(&worktree), before, "the branch was not touched");
}

#[test]
fn a_submit_skips_freshening_while_another_catch_up_holds_the_session() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);
    let _held = hold_session_lock(&fixture, session);

    let output = fixture.run_with(
        &fixture.repo,
        &["submit", "--session", &session.to_string(), "--json"],
        &short_wait(),
    );

    let text = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(text.contains("\"locked\""), "{text}{:?}", output.stderr);
    assert_eq!(head(&worktree), before, "the branch was not touched");
}

#[test]
fn a_sync_refuses_while_another_catch_up_holds_the_session() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);
    let _held = hold_session_lock(&fixture, session);

    let output = fixture.run_with(
        &fixture.repo,
        &["sync", "--session", &session.to_string()],
        &short_wait(),
    );

    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let text = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(text.contains("being caught up"), "{text}");
    assert_eq!(head(&worktree), before);
}

#[test]
fn sync_all_skips_a_session_another_catch_up_holds() {
    let fixture = Fixture::new("");
    let (session, worktree) = fixture.session_changing("tracked.txt", "session\n");
    fixture.land(11, "other.txt", None);
    let before = head(&worktree);
    let _held = hold_session_lock(&fixture, session);

    let output = fixture.run_with(&fixture.repo, &["sync", "--all", "--json"], &short_wait());

    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let failures = printed["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{printed}");
    assert!(
        failures[0]["error"].as_str().unwrap().contains("skipped"),
        "{printed}"
    );
    assert_eq!(head(&worktree), before);
}

#[test]
fn a_conflict_already_in_the_history_does_not_refuse_the_catch_up() {
    let Some(jj) = std::env::var_os("AETHYME_TEST_REAL_JJ") else {
        return;
    };
    let fixture = Fixture::new("[vcs]\nbackend = 'jj'\n");
    std::os::unix::fs::symlink(std::fs::canonicalize(&jj).unwrap(), fixture.bin.join("jj"))
        .unwrap();
    git(&fixture.repo, &["config", "user.name", "Fixture"]);
    git(
        &fixture.repo,
        &["config", "user.email", "fixture@example.invalid"],
    );
    let started = json(&fixture.run_with(
        &fixture.repo,
        &["start", "--task", "work", "--short-name", "work", "--json"],
        &fixture.jj_env(),
    ));
    let session = started["id"].as_i64().unwrap();
    let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
    let branch = git_output(&worktree, &["branch", "--show-current"]);
    let jjc = |args: &[&str]| -> String {
        let output = Command::new(&jj)
            .args(args)
            .current_dir(&worktree)
            .env("XDG_CONFIG_HOME", fixture.jj_config_dir())
            .env("JJ_USER", "Fixture")
            .env("JJ_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "jj {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    let change =
        |jjc: &dyn Fn(&[&str]) -> String| jjc(&["log", "-r", "@", "--no-graph", "-T", "change_id"]);
    let base = jjc(&["log", "-r", "@-", "--no-graph", "-T", "change_id"]);
    jjc(&["new", &base, "-m", "left"]);
    std::fs::write(worktree.join("tracked.txt"), "left\n").unwrap();
    let left = change(&jjc);
    jjc(&["new", &base, "-m", "right"]);
    std::fs::write(worktree.join("tracked.txt"), "right\n").unwrap();
    let right = change(&jjc);
    jjc(&["new", &left, &right, "-m", "merge"]);
    jjc(&["new", "-m", "fix"]);
    std::fs::write(worktree.join("tracked.txt"), "resolved\n").unwrap();
    let fix = change(&jjc);
    jjc(&["new", "-m", "wc"]);
    jjc(&["bookmark", "set", &branch, "-r", &fix, "--allow-backwards"]);
    // jj detaches HEAD; a spawned session is checked out on its branch.
    git(
        &worktree,
        &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
    );
    assert!(
        !jjc(&["log", "-r", "conflicts()", "--no-graph", "-T", "change_id"]).is_empty(),
        "the history holds a conflicted commit"
    );
    fixture.land(11, "other.txt", None);

    let output = fixture.run_with(
        &fixture.repo,
        &["push", "--session", &session.to_string(), "--json"],
        &fixture.jj_env(),
    );

    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["freshened"]["status"], "applied", "{printed}");
}
