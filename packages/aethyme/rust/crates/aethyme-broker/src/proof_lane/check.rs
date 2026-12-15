//! `proof check`, the gate: fail only when a symbol at head is byte-for-byte
//! one that a ledger row refuted AND whose counterexample was replayed
//! natively. Unknown, error, stale and unavailable inputs never block.
//! Deterministic, reads only the ledger and head file contents.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use super::ledger::{LedgerRow, ProofOutcome};
use super::locate::find_lines;

pub const CHECK_SCHEMA: &str = "aethyme.proof-check/v1";

/// A replayed refutation whose symbol is unchanged at head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlockingRefutation {
    pub node_ref: String,
    pub path: String,
    pub symbol_identity: Option<String>,
    pub content_digest: String,
    pub head_start_line: u32,
    pub head_end_line: u32,
    pub report_path: Option<String>,
    pub ts: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProofCheckReport {
    pub schema: &'static str,
    pub enabled: bool,
    pub head: Option<String>,
    /// Replayed refutations examined against head.
    pub examined: usize,
    pub blocking: Vec<BlockingRefutation>,
    pub passed: bool,
    pub explanation: String,
}

/// The latest decisive row per (node_ref, digest), when it is a replayed
/// refutation: a later proof of the same bytes supersedes it.
pub fn replayed_refutations(rows: &[LedgerRow]) -> Vec<&LedgerRow> {
    let mut latest: BTreeMap<(&str, &str), &LedgerRow> = BTreeMap::new();
    for row in rows.iter().filter(|row| row.outcome.is_decisive()) {
        latest.insert((&row.node_ref, &row.content_digest), row);
    }
    latest
        .into_values()
        .filter(|row| row.outcome == ProofOutcome::Refuted && row.replayed)
        .collect()
}

/// Evaluate `rows` at `head` (already resolved) in `repo`.
pub fn check_rows(repo: &crate::GitRepo, head: &str, rows: &[LedgerRow]) -> ProofCheckReport {
    let _span = crate::phase_telemetry::span("proof_check");
    let refutations = replayed_refutations(rows);
    let mut blocking = Vec::new();
    for row in &refutations {
        let Some(content) = repo.file_at_commit(head, &row.path).ok().flatten() else {
            continue;
        };
        if let Some((start, end)) =
            find_lines(&content, row.start_line, row.end_line, &row.content_digest)
        {
            blocking.push(BlockingRefutation {
                node_ref: row.node_ref.clone(),
                path: row.path.clone(),
                symbol_identity: row.symbol_identity.clone(),
                content_digest: row.content_digest.clone(),
                head_start_line: start,
                head_end_line: end,
                report_path: row.report_path.clone(),
                ts: row.ts.clone(),
            });
        }
    }
    ProofCheckReport {
        schema: CHECK_SCHEMA,
        enabled: true,
        head: Some(head.to_string()),
        examined: refutations.len(),
        passed: blocking.is_empty(),
        explanation: if blocking.is_empty() {
            "no replayed refutation matches a symbol at head".into()
        } else {
            format!(
                "{} replayed refutation(s) match unchanged symbols at head",
                blocking.len()
            )
        },
        blocking,
    }
}

/// `proof check [--head <rev>]` from `cwd`. A disabled lane passes without
/// reading the ledger; an unresolvable head passes (unavailable never blocks).
pub fn check(
    config: &super::ProofConfig,
    main_root: &Path,
    cwd: &Path,
    head: &str,
) -> ProofCheckReport {
    let pass = |explanation: String| ProofCheckReport {
        schema: CHECK_SCHEMA,
        enabled: config.enabled,
        head: None,
        examined: 0,
        blocking: Vec::new(),
        passed: true,
        explanation,
    };
    if !config.enabled {
        return pass("[proof] enabled is false".into());
    }
    let Ok(repo) = crate::GitRepo::discover(cwd) else {
        return pass("unavailable: not a Git checkout".into());
    };
    let Some(resolved) = repo.resolve_ref(head) else {
        return pass(format!("unavailable: head {head:?} does not resolve"));
    };
    let (rows, _) = super::ledger::load(main_root);
    check_rows(&repo, &resolved, &rows)
}
