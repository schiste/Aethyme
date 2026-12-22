//! Refused and failed commands record a stable `outcome_reason` in their
//! `command-metrics.jsonl` row, so causes can be counted without transcripts.

use std::path::Path;
use std::process::{Command, Output};

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
mod common;

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
}

fn run(repo: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(CLI);
    cmd.args(args)
        .current_dir(repo)
        .env("AETHYME_CHAU7_MCP_BRIDGE", common::disabled_bridge_path());
    common::isolate_host_paths(&mut cmd, repo);
    cmd.output().unwrap()
}

fn rows(repo: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(repo.join(".aethyme/logs/command-metrics.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

#[test]
fn a_refusal_records_its_typed_reason_and_a_success_records_none() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::write(root.join("a.txt"), "a\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "init"]);
    assert!(run(root, &["advanced", "scaffold"]).status.success());

    let refused = run(root, &["start", "--adopt", "--task", "t"]);
    assert_eq!(refused.status.code(), Some(3), "{refused:?}");
    let row = rows(root)
        .into_iter()
        .rfind(|row| row["command"] == "start")
        .expect("the refused start wrote a metrics row");
    assert_eq!(row["outcome"], "refused");
    assert_eq!(row["outcome_reason"], "adopt_main_checkout_refused");
    assert!(
        !row.to_string().contains(&root.display().to_string()),
        "a reason must not carry the path"
    );

    assert!(run(root, &["status"]).status.success());
    let status = rows(root)
        .into_iter()
        .rfind(|row| row["command"] == "status")
        .expect("status wrote a metrics row");
    assert_eq!(status["outcome"], "succeeded");
    assert!(status.get("outcome_reason").is_none());
}

/// `resources run` passes a wrapped command's exit on. The row says whose
/// failure it was, and a code that equals an Aethyme class (3 is "refused")
/// stays the command's own.
#[test]
fn a_supervised_run_says_whether_the_command_or_the_broker_failed() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/request.json\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "init"]);
    assert!(run(root, &["advanced", "scaffold"]).status.success());
    let request = root.join("request.json");
    for (index, (command, cleanup, exit, reason)) in [
        ("exit 3", None, 3, "wrapped_command_failed"),
        ("kill -TERM $$", None, 143, "wrapped_command_signalled"),
        ("exit 1", Some("exit 9"), 1, "cleanup_command_failed"),
    ]
    .into_iter()
    .enumerate()
    {
        std::fs::write(
            &request,
            serde_json::json!({
                "schema_version": 1,
                "request_id": format!("request-{index}"),
                "repository": "owner/repo",
                "worktree_fingerprint": "opaque",
                "run_id": format!("run-{index}"),
                "ttl_seconds": 15,
                "resources": [{
                    "key": "runner",
                    "kind": "exclusive_key",
                    "name": format!("runner-{index}")
                }]
            })
            .to_string(),
        )
        .unwrap();
        let mut args = vec!["advanced", "resources", "run", request.to_str().unwrap()];
        if let Some(cleanup) = cleanup {
            args.extend(["--cleanup-command", cleanup]);
        }
        args.extend(["--", "sh", "-c", command]);
        let output = run(root, &args);
        assert_eq!(output.status.code(), Some(exit), "{output:?}");
        let row = rows(root)
            .into_iter()
            .rfind(|row| row["command"] == "resources.run")
            .expect("the run wrote a metrics row");
        assert_eq!(row["outcome"], "failed", "{row}");
        assert_eq!(row["outcome_reason"], reason, "{row}");
    }
}
