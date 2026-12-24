//! `repo branches audit` where a wrong verdict costs work: an unreachable or
//! unusual remote, a failing `gh`, pull requests whose head is present
//! locally, very long branches and worktrees in odd states.
//!
//! Every remote is a local bare repository, reached through `insteadOf` when
//! the configured URL looks like GitHub, and `gh` is a stub on `PATH`.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use aethyme_testkit::repos::write;
use aethyme_testkit::{Invoke, InvokeResult, tmp_dir};
use serde_json::Value;

const GITHUB_URL: &str = "https://github.com/acme/widgets.git";

fn git_command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com");
    command
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = git_command(dir, args).output().expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn commit_file(dir: &Path, file: &str, content: &str, message: &str) -> String {
    write(dir.join(file), content);
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A `work` clone on `main`, one commit pushed to the bare `remote.git`.
struct Repo {
    tmp: aethyme_testkit::tempfile::TempDir,
    work: PathBuf,
    bare: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let tmp = tmp_dir();
        let bare = tmp.path().join("remote.git");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).expect("mkdir work");
        git(
            tmp.path(),
            &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
        );
        git(&work, &["init", "-q", "-b", "main"]);
        git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        commit_file(&work, "base.txt", "base\n", "base");
        git(&work, &["push", "-q", "origin", "main"]);
        Self { tmp, work, bare }
    }

    /// Configure `url` as origin's URL while every transport goes to the bare
    /// repository, so nothing leaves the machine.
    fn use_url(&self, url: &str) {
        git(&self.work, &["remote", "set-url", "origin", url]);
        git(
            &self.work,
            &[
                "config",
                "--replace-all",
                &format!("url.{}.insteadOf", self.bare.display()),
                url,
            ],
        );
    }

    /// A commit of `tree_of`'s tree on top of `parent`, referenced by nothing.
    fn loose_commit(&self, tree_of: &str, parent: &str, message: &str) -> String {
        git(
            &self.work,
            &[
                "commit-tree",
                &format!("{tree_of}^{{tree}}"),
                "-p",
                parent,
                "-m",
                message,
            ],
        )
    }

    /// A directory holding a `gh` that runs `body`, for the front of `PATH`.
    fn gh_stub(&self, body: &str) -> PathBuf {
        let dir = self.tmp.path().join("stub-bin");
        std::fs::create_dir_all(&dir).expect("mkdir stub");
        write(dir.join("gh"), &format!("#!/bin/sh\n{body}\n"));
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("gh"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub");
        dir
    }

    fn run(&self, stub: &Path, args: &[&str]) -> InvokeResult {
        let path = format!(
            "{}:{}",
            stub.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut all = vec!["repo", "branches", "audit"];
        all.extend_from_slice(args);
        Invoke::new(all).cwd(&self.work).env("PATH", path).run()
    }

    fn json(&self, stub: &Path, args: &[&str]) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let result = self.run(stub, &all);
        result.ok();
        result.json()
    }

    fn empty_gh(&self) -> PathBuf {
        self.gh_stub("echo '[]'")
    }
}

fn branch<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["branches"]
        .as_array()
        .expect("branches array")
        .iter()
        .find(|branch| branch["name"] == name)
        .unwrap_or_else(|| panic!("branch {name} missing from {report}"))
}

#[test]
fn usage_errors_exit_two_and_name_the_problem() {
    let tmp = tmp_dir();
    let cases: [(&[&str], &str); 5] = [
        (&["repo", "branches"], "missing branches action"),
        (
            &["repo", "branches", "prune"],
            "unsupported branches action: prune",
        ),
        (
            &["repo", "branches", "audit", "--remote"],
            "option '--remote' requires a value",
        ),
        (
            &["repo", "branches", "audit", "--delete"],
            "no such option: --delete",
        ),
        (
            &["repo", "branches", "audit", ".", "elsewhere"],
            "unexpected argument: elsewhere",
        ),
    ];
    for (args, message) in cases {
        let result = Invoke::new(args.iter().copied()).cwd(tmp.path()).run();
        result.expect_code(2);
        result.assert_contains(message);
        result.assert_contains("aethyme repo branches audit [<repo_path>]");
    }
}

#[test]
fn a_directory_outside_git_and_an_unknown_remote_fail_without_a_report() {
    let tmp = tmp_dir();
    let outside = tmp.path().join("plain");
    std::fs::create_dir_all(&outside).unwrap();
    let result = Invoke::new(["repo", "branches", "audit", outside.to_str().unwrap()])
        .env("GIT_CEILING_DIRECTORIES", tmp.path().to_str().unwrap())
        .run();
    result.expect_code(1);
    result.assert_contains("is not inside a git repository");
    result.assert_lacks("Summary:");
}

#[test]
fn an_unreachable_remote_falls_back_to_tracking_refs_and_says_so() {
    let repo = Repo::new();
    git(&repo.work, &["push", "-q", "origin", "main:trunk"]);
    git(&repo.work, &["fetch", "-q", "origin"]);
    git(
        &repo.work,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/trunk",
        ],
    );
    let gone = repo.tmp.path().join("gone.git");
    git(
        &repo.work,
        &["remote", "set-url", "origin", gone.to_str().unwrap()],
    );
    let stub = repo.empty_gh();

    let report = repo.json(&stub, &[]);
    assert_eq!(
        report["remote_source"],
        "remote-tracking refs refs/remotes/origin/* (may be stale)"
    );
    assert_eq!(report["default_branch"], "trunk");
    assert_eq!(report["remote_branch_count"], 2);
    assert_eq!(branch(&report, "main")["classification"], "on-remote");
    assert!(
        report["remote_warning"]
            .as_str()
            .unwrap()
            .starts_with("ls-remote failed, so remote tips may be stale:"),
        "{report}"
    );

    let text = repo.run(&stub, &[]);
    text.ok();
    text.assert_contains("Warning: ls-remote failed");
    text.assert_contains("same tip as main, trunk");
}

#[test]
fn a_remote_without_a_resolvable_head_uses_master_as_the_default() {
    let repo = Repo::new();
    git(&repo.work, &["push", "-q", "origin", "main:master"]);
    // Leave the remote's HEAD dangling.
    git(
        &repo.bare,
        &["config", "receive.denyDeleteCurrent", "ignore"],
    );
    git(&repo.work, &["push", "-q", "origin", ":main"]);
    let report = repo.json(&repo.empty_gh(), &[]);
    assert_eq!(report["default_branch"], "master");
}

#[test]
fn only_owner_and_name_github_urls_are_looked_up() {
    let repo = Repo::new();
    let stub = repo.empty_gh();
    for url in [
        "git@github.com:acme/widgets.git",
        "ssh://git@github.com/acme/widgets",
        "http://github.com/acme/widgets/",
    ] {
        repo.use_url(url);
        assert_eq!(
            repo.json(&stub, &[])["gh"],
            "used for acme/widgets",
            "{url}"
        );
    }
    for url in [
        "https://github.com/acme",
        "https://github.com/acme/widgets/extra",
        "https://example.invalid/acme/widgets.git",
    ] {
        repo.use_url(url);
        assert_eq!(
            repo.json(&stub, &[])["gh"],
            "skipped: remote is not a GitHub URL",
            "{url}"
        );
    }
}

#[test]
fn a_failing_gh_is_reported_and_keeps_unproven_work_local_only() {
    let repo = Repo::new();
    repo.use_url(GITHUB_URL);
    git(&repo.work, &["switch", "-q", "-c", "wip"]);
    commit_file(&repo.work, "wip.txt", "wip\n", "unpublished wip");
    git(&repo.work, &["switch", "-q", "-c", "wip-two", "main"]);
    commit_file(&repo.work, "two.txt", "two\n", "second wip");

    for (body, message) in [
        (
            "echo boom >&2; exit 4",
            "unavailable: gh pr list failed: boom",
        ),
        (
            "echo 'not json'",
            "unavailable: gh pr list returned invalid JSON",
        ),
    ] {
        let report = repo.json(&repo.gh_stub(body), &[]);
        assert!(
            report["gh"].as_str().unwrap().starts_with(message),
            "{report}"
        );
        for name in ["wip", "wip-two"] {
            assert_eq!(branch(&report, name)["classification"], "local-only");
        }
    }
}

#[test]
fn pull_request_heads_present_locally_prove_only_what_they_contain() {
    let repo = Repo::new();
    repo.use_url(GITHUB_URL);
    let main = git(&repo.work, &["rev-parse", "main"]);

    // Rewritten before the merge: another commit with the very same tree.
    git(&repo.work, &["switch", "-q", "-c", "rebased"]);
    let rebased = commit_file(&repo.work, "r.txt", "r\n", "rebased work");
    let same_tree = repo.loose_commit(&rebased, &main, "as merged");

    // The pull request head moved on top of the local tip.
    git(&repo.work, &["switch", "-q", "-c", "behind", "main"]);
    let behind = commit_file(&repo.work, "b.txt", "b\n", "behind work");
    git(&repo.work, &["switch", "-q", "-c", "scratch"]);
    let ahead = commit_file(&repo.work, "b2.txt", "b2\n", "added in the PR");

    // The pull request holds the first local commit but not the second.
    git(&repo.work, &["switch", "-q", "-c", "partial", "main"]);
    let first = commit_file(&repo.work, "p1.txt", "1\n", "published part");
    git(&repo.work, &["switch", "-q", "-c", "other"]);
    let head_of_partial = commit_file(&repo.work, "o.txt", "o\n", "in the PR only");
    git(&repo.work, &["switch", "-q", "partial"]);
    commit_file(&repo.work, "p2.txt", "2\n", "never published");
    assert_ne!(first, head_of_partial);

    git(&repo.work, &["switch", "-q", "main"]);
    git(&repo.work, &["branch", "-q", "-D", "scratch", "other"]);

    let pr = |number: u32, head: &str| {
        format!(
            r#"echo '[{{"number":{number},"url":"u{number}","mergedAt":"2026-10-01T00:00:00Z","headRefOid":"{head}","mergeCommit":null}}]'"#
        )
    };
    let stub = repo.gh_stub(&format!(
        "while [ $# -gt 0 ]; do [ \"$1\" = --head ] && head=\"$2\"; shift; done\ncase \"$head\" in\n  rebased) {} ;;\n  behind) {} ;;\n  partial) {} ;;\n  *) echo '[]' ;;\nesac",
        pr(1, &same_tree),
        pr(2, &ahead),
        pr(3, &head_of_partial),
    ));

    let report = repo.json(&stub, &[]);
    let rebased = branch(&report, "rebased");
    assert_eq!(rebased["classification"], "merged-via-pr", "{rebased}");
    assert_eq!(rebased["evidence"]["matched_by"][0]["kind"], "pr-head-tree");

    let behind_entry = branch(&report, "behind");
    assert_eq!(behind_entry["classification"], "merged-via-pr", "{behind}");
    assert_eq!(
        behind_entry["evidence"]["matched_by"][0]["kind"],
        "pr-head-commits"
    );
    assert_eq!(behind_entry["evidence"]["matched_by"][0]["commits"], 1);

    let partial = branch(&report, "partial");
    assert_eq!(partial["classification"], "local-only", "{partial}");
    assert_eq!(partial["unpushed_commit_count"], 2);
    assert_eq!(partial["uncovered_commit_count"], 1);
    assert_eq!(partial["local_commits"][0]["subject"], "never published");

    let text = repo.run(&stub, &[]);
    text.ok();
    text.assert_contains("same tree as PR #1 head");
    text.assert_contains("1 commit(s) in PR #2 head");
    text.assert_contains("partial  1 commit(s) match nothing on the remote");
    text.assert_contains("note: a merged PR exists for this branch name");
}

#[test]
fn a_branch_too_long_to_compare_stays_local_only() {
    let repo = Repo::new();
    let mut stream = String::new();
    for index in 0..501 {
        let message = format!("step {index}");
        stream.push_str(&format!(
            "commit refs/heads/huge\ncommitter Test <test@example.com> {} +0000\ndata {}\n{message}\n",
            1_700_000_000 + index,
            message.len(),
        ));
        if index == 0 {
            stream.push_str("from refs/heads/main^0\n");
        }
        stream.push('\n');
    }
    let mut child = git_command(&repo.work, &["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn fast-import");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stream.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());

    let stub = repo.empty_gh();
    let report = repo.json(&stub, &[]);
    let huge = branch(&report, "huge");
    assert_eq!(huge["classification"], "local-only");
    assert_eq!(huge["unpushed_commit_count"], 501);
    assert_eq!(huge["local_commits"].as_array().unwrap().len(), 50);
    assert_eq!(huge["local_commits"][0]["subject"], "step 500");
    let text = repo.run(&stub, &[]);
    text.ok();
    text.assert_contains("huge  501 commit(s) match nothing on the remote");
    text.assert_contains("more than 500 unpushed commits; not compared patch by patch");
}

#[test]
fn remote_tips_missing_locally_are_counted_and_the_integration_branch_protected() {
    let repo = Repo::new();
    let other = repo.tmp.path().join("other");
    git(
        repo.tmp.path(),
        &[
            "clone",
            "-q",
            repo.bare.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["switch", "-q", "-c", "elsewhere"]);
    commit_file(&other, "e.txt", "e\n", "pushed from another clone");
    git(&other, &["push", "-q", "origin", "elsewhere"]);
    git(&repo.work, &["branch", "aethyme/integration", "main"]);

    let stub = repo.empty_gh();
    let report = repo.json(&stub, &["--remote=origin"]);
    assert_eq!(
        report["remote_tips_missing_locally"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let integration = branch(&report, "aethyme/integration");
    assert_eq!(integration["protected"], true);
    assert_eq!(
        integration["protected_reasons"],
        serde_json::json!(["broker integration branch"])
    );
    let text = repo.run(&stub, &["--remote", "origin"]);
    text.ok();
    text.assert_contains("Warning: 1 remote tip(s) are not in the local repository");
    text.assert_contains("[protected: broker integration branch]");
}

#[test]
fn every_worktree_state_is_listed_with_its_flags() {
    let repo = Repo::new();
    let root = repo.tmp.path().canonicalize().unwrap();
    let managed_root = root.join("managed");
    let add = |name: &str, args: &[&str]| {
        let path = root.join(name);
        let mut all = vec!["worktree", "add", "-q"];
        all.extend_from_slice(args);
        all.push(path.to_str().unwrap());
        git(&repo.work, &all);
        path
    };
    add("managed/slot", &["--detach"]);
    let locked = add("locked", &["-b", "locked-branch"]);
    git(&repo.work, &["worktree", "lock", locked.to_str().unwrap()]);
    let missing = add("missing", &["-b", "missing-branch"]);
    std::fs::remove_dir_all(&missing).unwrap();

    let stub = repo.empty_gh();
    let path = format!(
        "{}:{}",
        stub.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let run = |args: &[&str]| {
        let mut all = vec!["repo", "branches", "audit"];
        all.extend_from_slice(args);
        let result = Invoke::new(all)
            .cwd(&repo.work)
            .env("PATH", path.clone())
            .env("AETHYME_WORKTREE_ROOT", managed_root.to_str().unwrap())
            .run();
        result.ok();
        result
    };
    let report = run(&["--json-output"]).json();
    let entry = |suffix: &str| {
        report["worktrees"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"].as_str().unwrap().ends_with(suffix))
            .unwrap_or_else(|| panic!("{suffix} missing from {report}"))
            .clone()
    };
    let slot = entry("/managed/slot");
    assert_eq!(slot["broker_managed"], true);
    assert_eq!(slot["detached"], true);
    assert_eq!(slot["branch"], Value::Null);
    assert_eq!(entry("/locked")["locked"], true);
    assert_eq!(entry("/locked")["broker_managed"], false);
    let gone = entry("/missing");
    assert_eq!(gone["exists"], false);
    assert_eq!(gone["dirty_paths"], Value::Null);
    assert!(gone["prunable"].is_string(), "{gone}");

    let text = run(&[]);
    text.assert_contains("(detached)  [broker, clean]");
    text.assert_contains("locked-branch  [clean, locked]");
    text.assert_contains("missing-branch  [missing, prunable: ");
}
