//! The router: invocations that name nothing, and `aethyme graph impact`.

use std::fs;
use std::path::Path;
use std::process::Command;

use aethyme_testkit::{aethyme_bin, tmp_dir};

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Run `aethyme`: exit code, stdout, stderr.
fn run(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(aethyme_bin())
        .args(args)
        .current_dir(cwd)
        .env_remove("AETHYME_ROOT")
        .env_remove("AETHYME_BROKER_DB")
        .env("AETHYME_HOST_STATE_DIR", cwd.join(".aethyme/host-state"))
        .env("XDG_CONFIG_HOME", cwd.join("empty-config"))
        .output()
        .unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

const PATCH: &str = "diff --git a/app.py b/app.py\n--- a/app.py\n+++ b/app.py\n@@ -1,2 +1,2 @@\n def answer():\n-    return 1\n+    return 2\n";

fn repository() -> tempfile::TempDir {
    let temporary = tmp_dir();
    let repo = temporary.path();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.email", "test@example.invalid"]);
    git(repo, &["config", "user.name", "Test"]);
    fs::write(repo.join("app.py"), "def answer():\n    return 1\n").unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", "initial"]);
    temporary
}

#[test]
fn invocations_that_name_no_command_say_how_to_find_one() {
    let temporary = tmp_dir();
    let (code, _, stderr) = run(temporary.path(), &[]);
    assert_eq!(code, 2);
    assert!(stderr.contains("explore"), "{stderr}");
    let (code, _, stderr) = run(temporary.path(), &["frobnicate"]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("aethyme: unknown subcommand 'frobnicate'"),
        "{stderr}"
    );
    let (code, _, stderr) = run(temporary.path(), &["verify-targets"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(!stderr.is_empty());
}

#[test]
fn graph_impact_refuses_incomplete_or_malformed_requests() {
    let temporary = repository();
    let repo = temporary.path();
    let base = ["graph", "impact", "--repo", ".", "--revision", "HEAD"];
    let with = |extra: &[&'static str]| {
        let mut args = base.to_vec();
        args.extend_from_slice(extra);
        args
    };
    let cases: [(Vec<&str>, &str); 9] = [
        (
            vec!["graph", "impact"],
            "graph impact requires --repo <value>",
        ),
        (
            vec!["graph", "impact", "--repo", "--json"],
            "graph impact requires --repo <value>",
        ),
        (
            vec!["graph", "impact", "--repo", "app.py"],
            "graph impact repository is not a directory: app.py",
        ),
        (
            vec!["graph", "impact", "--repo", "."],
            "graph impact requires --revision <value>",
        ),
        (with(&[]), "graph impact requires --diff <value>"),
        (
            with(&["--diff", PATCH, "--mode"]),
            "--mode requires calls, imports or documents",
        ),
        (
            with(&["--diff", PATCH, "--mode", "nope"]),
            "--mode must be calls, imports or documents",
        ),
        (
            with(&["--diff", PATCH, "--budget"]),
            "--budget requires a positive integer",
        ),
        (
            with(&["--diff", PATCH, "--budget", "many"]),
            "--budget must be a positive integer",
        ),
    ];
    for (args, message) in cases {
        let (code, _, stderr) = run(repo, &args);
        assert_eq!(code, 1, "{args:?}: {stderr}");
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
    let outside = tmp_dir();
    let (code, _, stderr) = run(
        outside.path(),
        &[
            "graph",
            "impact",
            "--repo",
            ".",
            "--revision",
            "HEAD",
            "--diff",
            "app.py",
        ],
    );
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("cannot open repository ."), "{stderr}");
    assert!(!repo.join(".aethyme/broker.db").exists());
}

#[test]
fn graph_impact_text_report_creates_no_broker_where_none_exists() {
    let temporary = repository();
    let repo = temporary.path();
    let patch = repo.join("change.patch");
    fs::write(&patch, PATCH).unwrap();
    for mode in ["calls", "imports", "documents"] {
        let (code, stdout, stderr) = run(
            repo,
            &[
                "graph",
                "impact",
                "--repo",
                ".",
                "--revision",
                "HEAD",
                "--diff",
                "change.patch",
                "--mode",
                mode,
                "--budget",
                "50",
            ],
        );
        assert_eq!(code, 0, "{mode}: {stderr}");
        assert!(stdout.starts_with("Graph impact: "), "{stdout}");
        assert!(
            stdout.contains(&format!("({mode}, confidence ")),
            "{stdout}"
        );
        assert!(stdout.contains("Coverage: "), "{stdout}");
        assert!(stdout.contains("Impact: "), "{stdout}");
        assert!(stdout.contains("Limits: budget=50,"), "{stdout}");
        assert!(stdout.contains("Changed symbols: "), "{stdout}");
        assert!(stdout.contains("Provenance: request="), "{stdout}");
    }
    assert!(!repo.join(".aethyme/broker.db").exists());

    drop(aethyme_broker::Broker::open(repo).unwrap());
    let (code, stdout, stderr) = run(
        repo,
        &[
            "graph",
            "impact",
            "--repo",
            ".",
            "--revision",
            "HEAD",
            "--diff",
            "app.py",
            "--json",
        ],
    );
    assert_eq!(code, 0, "{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["request"]["mode"], "calls", "{report}");
}

#[test]
fn help_is_answered_without_running_the_command() {
    let temporary = tmp_dir();
    let (code, stdout, stderr) = run(temporary.path(), &["--help"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.starts_with("aethyme — repository navigation"),
        "{stdout}"
    );
    for command in [
        "intents",
        "update",
        "self-update",
        "plugin",
        "ai-ready",
        "quality",
        "autofix",
        "deploy",
        "upgrade",
        "collab",
        "env",
        "mcp",
        "storage",
        "transcripts",
    ] {
        let (code, stdout, stderr) = run(temporary.path(), &[command, "--help"]);
        assert_eq!(code, 0, "{command}: {stderr}");
        assert!(!stdout.is_empty() || !stderr.is_empty(), "{command}");
    }
    assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 0);
}

#[test]
fn navigation_commands_report_bad_usage_and_failures_apart() {
    let temporary = tmp_dir();
    for command in ["explore", "explore-summary", "verify-targets"] {
        let (code, _, stderr) = run(temporary.path(), &[command, "--no-such-flag"]);
        assert_eq!(code, 2, "{command}: {stderr}");
        assert!(!stderr.is_empty(), "{command}");
    }
    let (code, _, stderr) = run(
        temporary.path(),
        &["explore-summary", "--from", "absent.json"],
    );
    assert_eq!(code, 1, "{stderr}");
    let (code, _, stderr) = run(
        temporary.path(),
        &["verify-targets", "--repo", ".", "--from", "absent.json"],
    );
    assert_eq!(code, 1, "{stderr}");
}

#[test]
fn engine_analyses_are_dispatched_with_their_usage_errors() {
    let temporary = tmp_dir();
    for command in ["analyze", "facts"] {
        let (code, _, stderr) = run(temporary.path(), &[command, "--no-such-flag"]);
        assert_ne!(code, 0, "{command}: {stderr}");
        assert!(!stderr.is_empty(), "{command}");
    }
}
