//! Proof lane tests. Shared fixtures: a ledger row builder, a Git repository
//! in a temporary directory, and the hermetic fake adapter.

pub(super) mod adapter_tests;
mod check_tests;
mod comment_tests;
mod config_tests;
mod export_tests;
mod ledger_tests;
mod locate_tests;
mod pending_tests;
mod plan_tests;
mod progress_tests;
mod project_adapter_tests;
mod project_config_tests;
mod project_fixtures;
mod project_run_tests;
mod project_state_tests;
mod run_tests;
mod semantics_probe_tests;
mod semantics_tests;
mod stats_tests;
mod sweep_tests;

use std::path::Path;

use super::ledger::{LEDGER_SCHEMA, LedgerRow, ProofOutcome, TokenUsage};

pub(super) const FAKE_ADAPTER: &str = include_str!("../../../tests/fixtures/proof/fake-adapter.sh");

/// 2026-12-15T12:00:00Z.
pub(super) const NOON_MS: i64 = 1_797_336_000_000;

pub(super) fn row(node_ref: &str, digest: &str, outcome: ProofOutcome, ts_ms: i64) -> LedgerRow {
    LedgerRow {
        schema: LEDGER_SCHEMA.into(),
        ts: crate::audit::format_utc_ms(ts_ms),
        session_id: Some(7),
        pr: Some(70),
        lane: "breeze".into(),
        node_ref: node_ref.into(),
        path: "src/a.py".into(),
        symbol_identity: Some(node_ref.into()),
        start_line: 2,
        end_line: 3,
        content_digest: digest.into(),
        outcome,
        replayed: false,
        tokens: TokenUsage {
            input: 1_000,
            output: 500,
        },
        tokens_estimated: false,
        wall_ms: 10,
        compiles: 1,
        report_path: None,
        adapter: "fake-adapter.sh".into(),
        adapter_version: None,
        reason: None,
        assumptions: Vec::new(),
        budget: None,
        project: None,
        pinned_digest: None,
        pinned_changed: false,
        pinned_changed_paths: Vec::new(),
        semantics_extended: false,
    }
}

pub(super) fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A repository with `files` committed; returns the directory and HEAD.
pub(super) fn repo_with(files: &[(&str, &str)]) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    commit(&root, files);
    let head = git(&root, &["rev-parse", "HEAD"]);
    (dir, head)
}

pub(super) fn commit(root: &Path, files: &[(&str, &str)]) -> String {
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "c"]);
    git(root, &["rev-parse", "HEAD"])
}
