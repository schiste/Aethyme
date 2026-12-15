use super::{NOON_MS, commit, repo_with, row};
use crate::proof_lane::check::check_rows;
use crate::proof_lane::config::ProofConfig;
use crate::proof_lane::ledger::{LedgerRow, ProofOutcome};

const SOURCE: &str = "import os\ndef f(x):\n    return x - 1\n\ndef g():\n    pass\n";

fn digest_of(content: &str, start: u32, end: u32) -> String {
    aethyme_graph_indexer::unit_digest::line_range_digest(content, start, end).unwrap()
}

fn refuted(node_ref: &str, digest: &str, replayed: bool) -> LedgerRow {
    let mut row = row(node_ref, digest, ProofOutcome::Refuted, NOON_MS);
    row.replayed = replayed;
    row.report_path = Some("/reports/f/REPORT.md".into());
    row
}

#[test]
fn only_a_replayed_refutation_of_unchanged_bytes_blocks() {
    let (dir, head) = repo_with(&[("src/a.py", SOURCE)]);
    let repo = crate::GitRepo::discover(dir.path()).unwrap();
    let digest = digest_of(SOURCE, 2, 3);
    let blocking = check_rows(&repo, &head, &[refuted("f", &digest, true)]);
    assert!(!blocking.passed);
    assert_eq!(blocking.blocking.len(), 1);
    assert_eq!(
        blocking.blocking[0].report_path.as_deref(),
        Some("/reports/f/REPORT.md")
    );
    // Not replayed, stale digest, or another outcome: nothing blocks.
    for rows in [
        vec![refuted("f", &digest, false)],
        vec![refuted("f", "0000", true)],
        vec![row("f", &digest, ProofOutcome::Unknown, NOON_MS)],
        vec![row("f", &digest, ProofOutcome::Error, NOON_MS)],
    ] {
        let report = check_rows(&repo, &head, &rows);
        assert!(report.passed, "{rows:?}");
    }
    // A later proof of the same bytes supersedes the refutation.
    let report = check_rows(
        &repo,
        &head,
        &[
            refuted("f", &digest, true),
            row("f", &digest, ProofOutcome::Proved, NOON_MS + 1),
        ],
    );
    assert!(report.passed);
}

#[test]
fn an_unchanged_symbol_that_moved_still_blocks_and_an_edited_one_does_not() {
    let (dir, _) = repo_with(&[("src/a.py", SOURCE)]);
    let root = dir.path().canonicalize().unwrap();
    let repo = crate::GitRepo::discover(&root).unwrap();
    let rows = [refuted("f", &digest_of(SOURCE, 2, 3), true)];
    let moved = commit(
        &root,
        &[("src/a.py", &format!("# header\n# more\n{SOURCE}"))],
    );
    let report = check_rows(&repo, &moved, &rows);
    assert_eq!(report.blocking.len(), 1);
    assert_eq!(
        (
            report.blocking[0].head_start_line,
            report.blocking[0].head_end_line
        ),
        (4, 5)
    );
    let fixed = commit(
        &root,
        &[("src/a.py", &SOURCE.replace("x - 1", "max(x - 1, 0)"))],
    );
    assert!(check_rows(&repo, &fixed, &rows).passed);
    let removed = commit(&root, &[("src/b.py", "x = 1\n")]);
    std::fs::remove_file(root.join("src/a.py")).unwrap();
    let gone = commit(&root, &[]);
    assert_ne!(removed, gone);
    assert!(check_rows(&repo, &gone, &rows).passed);
}

#[test]
fn unavailable_inputs_and_a_disabled_lane_never_block() {
    let (dir, _) = repo_with(&[("src/a.py", SOURCE)]);
    let root = dir.path().canonicalize().unwrap();
    let enabled = ProofConfig {
        enabled: true,
        ..ProofConfig::default()
    };
    let report = crate::proof_lane::check(&enabled, &root, &root, "no-such-ref");
    assert!(report.passed);
    assert!(
        report.explanation.starts_with("unavailable"),
        "{}",
        report.explanation
    );
    let outside = tempfile::tempdir().unwrap();
    assert!(crate::proof_lane::check(&enabled, outside.path(), outside.path(), "HEAD").passed);
    let disabled = crate::proof_lane::check(&ProofConfig::default(), &root, &root, "HEAD");
    assert!(disabled.passed && !disabled.enabled);
}

#[test]
fn a_symbol_whose_text_appears_twice_elsewhere_is_stale_and_does_not_block() {
    let (dir, _) = repo_with(&[("src/a.py", SOURCE)]);
    let root = dir.path().canonicalize().unwrap();
    let repo = crate::GitRepo::discover(&root).unwrap();
    let rows = [refuted("f", &digest_of(SOURCE, 2, 3), true)];
    let body = "def f(x):\n    return x - 1\n";
    let edited = commit(
        &root,
        &[(
            "src/a.py",
            &format!("def f(x):\n    return 0\n\n{body}\n{body}z = 1\n"),
        )],
    );
    // Recorded lines 2-3 no longer match; two identical windows exist.
    let report = check_rows(&repo, &edited, &rows);
    assert!(report.passed, "{}", report.explanation);
    assert_eq!((report.blocking.len(), report.stale), (0, 1));
}
