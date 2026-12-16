//! `proof status`: the latest outcome per symbol (fresh when its bytes are
//! still at head), the refutations that would block, and today's budget use.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use super::admission::{self, BudgetUsage};
use super::check::{BlockingRefutation, check_rows};
use super::config::{ProofBudget, ProofConfig};
use super::ledger::{self, ProofOutcome};
use super::locate::find_lines;

pub const STATUS_SCHEMA: &str = "aethyme.proof-status/v1";

#[derive(Debug, Clone, Serialize)]
pub struct SymbolStatus {
    pub node_ref: String,
    pub path: String,
    pub symbol_identity: Option<String>,
    pub outcome: ProofOutcome,
    pub replayed: bool,
    /// `fresh` (same bytes at head), `stale`, or `unavailable` (no head).
    pub freshness: &'static str,
    pub ts: String,
    pub report_path: Option<String>,
    pub assumptions: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProofStatusReport {
    pub schema: &'static str,
    pub enabled: bool,
    pub head: Option<String>,
    pub symbols: Vec<SymbolStatus>,
    pub blocking: Vec<BlockingRefutation>,
    pub usage: BudgetUsage,
    pub budget: ProofBudget,
    pub invalid_ledger_lines: usize,
    /// The flight and cert projects of every enabled lane (their workdirs
    /// are persistent state, not swept artifacts); empty when none is enabled.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<super::project_status::ProjectSummary>,
}

/// Status at `head` in `cwd`; with `session_id`, only that session's rows.
pub fn status(
    config: &ProofConfig,
    main_root: &Path,
    cwd: &Path,
    head: &str,
    session_id: Option<i64>,
) -> ProofStatusReport {
    let mut report = ProofStatusReport {
        schema: STATUS_SCHEMA,
        enabled: config.enabled,
        head: None,
        symbols: Vec::new(),
        blocking: Vec::new(),
        usage: BudgetUsage::default(),
        budget: config.budget,
        invalid_ledger_lines: 0,
        projects: super::project_status::summaries(config, main_root),
    };
    if !config.enabled {
        return report;
    }
    let (mut rows, invalid) = ledger::load(main_root);
    report.invalid_ledger_lines = invalid;
    report.usage = admission::usage(&rows, crate::clock::epoch_ms(), session_id, None);
    if let Some(id) = session_id {
        rows.retain(|row| row.session_id == Some(id));
    }
    let repo = crate::GitRepo::discover(cwd).ok();
    let resolved = repo.as_ref().and_then(|repo| repo.resolve_ref(head));
    let mut latest = BTreeMap::new();
    for row in rows.iter().filter(|row| row.outcome.is_run()) {
        latest.insert(row.node_ref.as_str(), row);
    }
    for row in latest.into_values() {
        let freshness = match (&repo, &resolved) {
            (Some(repo), Some(head)) => match repo.file_at_commit(head, &row.path).ok().flatten() {
                Some(content)
                    if find_lines(&content, row.start_line, row.end_line, &row.content_digest)
                        .lines()
                        .is_some() =>
                {
                    "fresh"
                }
                _ => "stale",
            },
            _ => "unavailable",
        };
        report.symbols.push(SymbolStatus {
            node_ref: row.node_ref.clone(),
            path: row.path.clone(),
            symbol_identity: row.symbol_identity.clone(),
            outcome: row.outcome,
            replayed: row.replayed,
            freshness,
            ts: row.ts.clone(),
            report_path: row.report_path.clone(),
            assumptions: row.assumptions.clone(),
        });
    }
    if let (Some(repo), Some(head)) = (&repo, &resolved) {
        report.blocking = check_rows(repo, head, &rows).blocking;
    }
    report.head = resolved;
    report
}
