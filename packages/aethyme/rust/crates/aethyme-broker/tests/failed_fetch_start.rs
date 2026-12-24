//! `broker start` when the default-branch fetch meets leftover Git state or
//! cannot run at all.

use std::path::Path;
use std::process::Output;

mod common;
#[path = "failed_fetch/fixture.rs"]
mod fixture;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");

fn start(repo: &Path) -> Output {
    common::broker_cli_for_fixture(CLI, &["start", "--task", "failed fetch", "--json"], repo)
        .current_dir(repo)
        .output()
        .unwrap()
}

#[test]
fn start_succeeds_beside_a_leftover_commit_graph_lock() {
    let root = common::canonical_tempdir();
    let repo = fixture::behind_repository(root.path());
    fixture::leave_commit_graph_lock(&repo);

    let output = start(&repo);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let session: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(session["start_base"]["fetched"], true, "{session}");
}

#[test]
fn a_failed_start_keeps_gits_error_and_counts_only_its_class() {
    let root = common::canonical_tempdir();
    let repo = fixture::behind_repository(root.path());
    let missing = root.path().join("missing.git");
    fixture::git(
        &repo,
        &["remote", "set-url", "origin", missing.to_str().unwrap()],
    );

    let output = start(&repo);
    assert!(!output.status.success());
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        said.contains("Could not read from remote repository"),
        "{said}"
    );

    let metrics =
        std::fs::read_to_string(repo.join(".aethyme/logs/command-metrics.jsonl")).unwrap();
    let row: serde_json::Value = serde_json::from_str(metrics.lines().last().unwrap()).unwrap();
    let name = "start_base_fetch_failed_network";
    assert!(
        row["phase_counts"][name] == 1 || row["phase_timings_ms"][name].is_u64(),
        "{row}"
    );
    assert!(!metrics.contains("missing.git"), "{metrics}");
}
