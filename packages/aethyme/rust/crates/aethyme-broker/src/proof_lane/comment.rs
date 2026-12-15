//! The proof lane's pull request comment: a pure rendering of the ledger.
//!
//! One markdown summary per session head, identified by [`COMMENT_MARKER`]
//! so it is edited in place rather than repeated. Rendering reads nothing;
//! the caller supplies the rows, today's usage and the kill verdict.

use std::collections::BTreeMap;
use std::path::Path;

use super::admission::BudgetUsage;
use super::config::ProofConfig;
use super::ledger::{self, LedgerRow};
use super::stats::{ProofStats, stats};

/// Hidden marker identifying the comment Aethyme owns for the proof lane.
pub const COMMENT_MARKER: &str = "<!-- aethyme:proof-lane -->";
/// Most target rows shown; the rest are counted.
const MAX_ROWS: usize = 40;

fn cell(text: &str) -> String {
    text.replace(['|', '\n', '\r'], " ")
}

/// The markdown comment for `head` from `rows` (newest row per symbol and
/// digest wins), the day's usage and the kill-criteria state.
pub fn render(
    head: Option<&str>,
    rows: &[LedgerRow],
    usage: &BudgetUsage,
    config: &ProofConfig,
    stats: &ProofStats,
) -> String {
    let mut latest: BTreeMap<(&str, &str), &LedgerRow> = BTreeMap::new();
    for row in rows {
        latest.insert((row.node_ref.as_str(), row.content_digest.as_str()), row);
    }
    let mut text = format!("{COMMENT_MARKER}\n### Aethyme proof lane\n\n");
    if let Some(head) = head {
        text.push_str(&format!(
            "Head `{}`\n\n",
            head.chars().take(12).collect::<String>()
        ));
    }
    if latest.is_empty() {
        text.push_str("No proof attempts recorded for this session.\n\n");
    } else {
        text.push_str("| Lane | Symbol | Outcome | Assumptions | Tokens | Replayed |\n|---|---|---|---|---|---|\n");
        for row in latest.values().take(MAX_ROWS) {
            text.push_str(&format!(
                "| {} | `{}` | {} | {} | {} | {} |\n",
                cell(&row.lane),
                cell(row.symbol_identity.as_deref().unwrap_or(&row.node_ref)),
                row.outcome.as_str(),
                row.assumptions.len(),
                row.tokens.total(),
                if row.replayed { "yes" } else { "no" }
            ));
        }
        if latest.len() > MAX_ROWS {
            text.push_str(&format!("\n{} more not shown.\n", latest.len() - MAX_ROWS));
        }
        text.push('\n');
    }
    text.push_str(&format!(
        "Budget today: {} of {} runs, {} of {} tokens.\n",
        usage.runs_today,
        config.budget.max_runs_per_day,
        usage.tokens_today,
        config.budget.max_tokens_per_day
    ));
    text.push_str(&format!(
        "Kill criteria ({} day window): {:?}",
        stats.window_days, stats.verdict
    ));
    if !stats.reasons.is_empty() {
        text.push_str(&format!(" ({})", cell(&stats.reasons.join("; "))));
    }
    text.push('\n');
    text
}

/// The comment body for `session_id` and `pr`, read from the ledger under
/// `main_root`. Opens span `proof_comment_render`.
pub fn body(
    config: &ProofConfig,
    main_root: &Path,
    session_id: i64,
    pr: Option<u64>,
    head: Option<&str>,
) -> String {
    let _span = crate::phase_telemetry::span("proof_comment_render");
    let now = crate::clock::epoch_ms();
    let (all, _) = ledger::load(main_root);
    let usage = super::admission::usage(&all, now, Some(session_id), pr);
    let verdict = stats(&all, &config.kill, config.kill.window_days, now);
    let mine: Vec<LedgerRow> = all
        .into_iter()
        .filter(|row| row.session_id == Some(session_id))
        .collect();
    render(head, &mine, &usage, config, &verdict)
}
