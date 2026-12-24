//! The contract checker as a gate runs it: exit codes and what it prints.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const DOC: &str = "packages/aethyme/docs/architecture/cross-process-consumers.md";

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(repo)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn write(repo: &Path, name: &str, text: &str) {
    let path = repo.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A repository tagged `base`, whose consumers registry tracks `tracked_symbol`
/// and whose `code.txt` names it.
fn repository() -> TempDir {
    let repo = TempDir::new().unwrap();
    git(repo.path(), &["init", "-q"]);
    write(repo.path(), DOC, "Consumers read `tracked_symbol`.\n");
    write(repo.path(), "code.txt", "call tracked_symbol\nother\n");
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-q", "-m", "base"]);
    git(repo.path(), &["tag", "base"]);
    repo
}

/// The same, with the tracked symbol removed in the working tree.
fn removal() -> TempDir {
    let repo = repository();
    write(repo.path(), "code.txt", "other\n");
    repo
}

fn command(cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aethyme-contract-check"));
    command.args(args).current_dir(cwd);
    command
}

fn check(cwd: &Path, args: &[&str]) -> Output {
    command(cwd, args).output().unwrap()
}

fn outcome(output: &Output) -> (i32, String, String) {
    (
        output.status.code().unwrap(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn help_prints_the_usage_and_succeeds() {
    let dir = TempDir::new().unwrap();
    for flag in ["-h", "--help"] {
        let (code, stdout, _) = outcome(&check(dir.path(), &[flag]));
        assert_eq!(code, 0);
        assert!(stdout.starts_with("usage: aethyme broker check-contract"));
    }
}

#[test]
fn bad_arguments_are_refused_with_the_usage() {
    let dir = TempDir::new().unwrap();
    for (args, message) in [
        (&["--nope"][..], "unknown argument: --nope"),
        (&["--base"][..], "--base requires a value"),
        (&["--pr-body"][..], "--pr-body requires a value"),
        (&["--consumers-doc"][..], "--consumers-doc requires a value"),
    ] {
        let (code, _, stderr) = outcome(&check(dir.path(), args));
        assert_eq!(code, 2, "{args:?}");
        assert!(stderr.contains(&format!("ERROR: {message}")), "{stderr}");
        assert!(stderr.contains("usage:"));
    }
}

#[test]
fn a_directory_outside_git_is_an_error() {
    let dir = TempDir::new().unwrap();
    let (code, _, stderr) = outcome(&check(dir.path(), &[]));
    assert_eq!(code, 2);
    assert!(stderr.contains("not inside a git repository"), "{stderr}");
}

#[test]
fn no_git_on_the_path_is_an_error_not_a_pass() {
    let repo = removal();
    let empty = TempDir::new().unwrap();
    let output = command(repo.path(), &["--base", "base"])
        .env("PATH", empty.path())
        .output()
        .unwrap();
    let (code, _, stderr) = outcome(&output);
    assert_eq!(code, 2);
    assert!(stderr.contains("no trustworthy git executable"), "{stderr}");
}

#[test]
fn a_missing_or_empty_registry_is_an_error() {
    let repo = repository();
    let (code, _, stderr) = outcome(&check(repo.path(), &["--consumers-doc", "absent.md"]));
    assert_eq!(code, 2);
    assert!(stderr.contains("absent.md not found"), "{stderr}");

    write(repo.path(), "empty.md", "no code spans here\n");
    let (code, _, stderr) = outcome(&check(repo.path(), &["--consumers-doc", "empty.md"]));
    assert_eq!(code, 2);
    assert!(stderr.contains("no tracked symbols extracted"), "{stderr}");
}

#[test]
fn a_stale_command_in_a_text_consumer_fails_unless_it_documents_removal() {
    let repo = repository();
    let skill = "packages/aethyme/skills/aethyme/SKILL.md";
    write(repo.path(), skill, "`$AETHYME_PY` was removed\n");
    let (code, _, _) = outcome(&check(repo.path(), &["--base", "base"]));
    assert_eq!(code, 0);

    write(repo.path(), skill, "run $AETHYME_PY now\n");
    let (code, _, stderr) = outcome(&check(repo.path(), &["--base", "base"]));
    assert_eq!(code, 1);
    assert!(stderr.contains("SKILL.md"), "{stderr}");
    assert!(stderr.contains("contains: $AETHYME_PY"), "{stderr}");
}

#[test]
fn an_empty_diff_and_an_unrelated_diff_are_clean() {
    let repo = repository();
    let (code, stdout, _) = outcome(&check(repo.path(), &["--base", "base"]));
    assert_eq!(code, 0);
    assert!(stdout.contains("empty diff against base"), "{stdout}");

    write(repo.path(), "code.txt", "call tracked_symbol\nchanged\n");
    let (code, stdout, _) = outcome(&check(repo.path(), &["--base", "base"]));
    assert_eq!(code, 0);
    assert!(stdout.contains("(checked 1 symbols)"), "{stdout}");
}

#[test]
fn committed_ignores_the_working_tree() {
    let repo = removal();
    let (code, stdout, _) = outcome(&check(repo.path(), &["--base", "base", "--committed"]));
    assert_eq!(code, 0);
    assert!(stdout.contains("empty diff"), "{stdout}");
}

#[test]
fn an_unknown_base_is_an_error() {
    let repo = removal();
    let (code, _, stderr) = outcome(&check(repo.path(), &["--base", "no-such-ref"]));
    assert_eq!(code, 2);
    assert!(stderr.contains("no-such-ref"), "{stderr}");
}

#[test]
fn an_undeclared_removal_fails_and_says_where_it_looked() {
    let repo = removal();
    let (code, stdout, stderr) = outcome(&check(repo.path(), &["--base", "base"]));
    assert_eq!(code, 1);
    assert!(
        stdout.contains("`tracked_symbol` (1 removed line(s))"),
        "{stdout}"
    );
    assert!(stderr.contains("nothing: no --pr-body"), "{stderr}");

    let (code, _, stderr) = outcome(&check(
        repo.path(),
        &[
            "--base",
            "base",
            "--pr-body",
            "absent.txt",
            "--commit-messages",
        ],
    ));
    assert_eq!(code, 1);
    assert!(
        stderr.contains("unavailable — could not read the file"),
        "{stderr}"
    );
    assert!(
        stderr.contains("commit messages base..HEAD: no contract decision"),
        "{stderr}"
    );
}

#[test]
fn a_pr_body_decision_decides_the_result() {
    let repo = removal();
    let body = repo.path().join("body.md");
    let run = |text: &str| {
        std::fs::write(&body, text).unwrap();
        outcome(&check(
            repo.path(),
            &["--base", "base", "--pr-body", body.to_str().unwrap()],
        ))
    };

    let (code, stdout, _) = run("- [x] **hard-delete**\n");
    assert_eq!(code, 0);
    assert!(
        stdout.contains("**hard-delete** — treating as deliberate"),
        "{stdout}"
    );

    let (code, _, stderr) = run("Contract decision: none\n");
    assert_eq!(code, 1);
    assert!(
        stderr.contains("the contract decision is **none**"),
        "{stderr}"
    );
    assert!(stderr.contains("declares **none**"), "{stderr}");

    let (code, stdout, _) =
        run("Contract decision: none\nContract justification: only a comment moved here\n");
    assert_eq!(code, 0);
    assert!(
        stdout.contains("justification: only a comment moved here"),
        "{stdout}"
    );
}

#[test]
fn a_commit_message_decision_passes() {
    let repo = removal();
    git(
        repo.path(),
        &["commit", "-qam", "drop\n\nContract decision: soft-retire"],
    );
    let (code, stdout, _) = outcome(&check(
        repo.path(),
        &["--base", "base", "--committed", "--commit-messages"],
    ));
    assert_eq!(code, 0);
    assert!(
        stdout.contains("commit messages base..HEAD: **soft-retire**"),
        "{stdout}"
    );
}

/// A `PATH` holding the real `git` and, when given, a `gh` script.
fn tools(gh: Option<&str>) -> TempDir {
    let dir = TempDir::new().unwrap();
    let real: PathBuf = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|entry| entry.join("git"))
        .find(|path| path.is_file())
        .unwrap();
    std::os::unix::fs::symlink(real, dir.path().join("git")).unwrap();
    if let Some(script) = gh {
        let path = dir.path().join("gh");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

fn merged_pr(gh: Option<&str>) -> (i32, String, String) {
    let repo = removal();
    let tools = tools(gh);
    let output = command(repo.path(), &["--base", "base", "--merged-pr"])
        .env("PATH", tools.path())
        .env("GIT_TRACE_UNUSED_BY_GIT", "1")
        .output()
        .unwrap();
    outcome(&output)
}

#[test]
fn a_merged_pull_request_body_can_declare_the_decision() {
    let (code, stdout, stderr) = merged_pr(Some(
        r#"echo '[{"number": 7, "body": "Contract decision: introduce"}]'"#,
    ));
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains("PR #7 body (associated with HEAD "),
        "{stdout}"
    );
}

#[test]
fn a_pull_request_lookup_that_cannot_answer_never_passes() {
    for (gh, reason) in [
        (Some("echo '[]'"), "associates no pull request"),
        (Some("echo denied >&2; exit 1"), "failed: denied"),
        (Some("echo nonsense"), "unreadable GitHub response"),
        (Some("echo '{}'"), "not a list of pull requests"),
        (None, "could not run `gh`"),
    ] {
        let (code, _, stderr) = merged_pr(gh);
        assert_eq!(code, 1, "{gh:?}");
        assert!(stderr.contains(reason), "{gh:?}: {stderr}");
    }
}
