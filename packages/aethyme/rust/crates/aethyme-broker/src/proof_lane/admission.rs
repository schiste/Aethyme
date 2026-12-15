//! Budget admission: pure arithmetic over ledger rows. Usage counts only
//! rows whose adapter ran; a day is the UTC calendar day. Each admitted
//! target reserves `max_tokens_per_target` against the day's token budget,
//! so a plan can never be admitted past it even before tokens are known.

use std::collections::BTreeSet;

use serde::Serialize;

use super::config::ProofBudget;
use super::ledger::LedgerRow;
use super::plan::SkipReason;

const DAY_MS: i64 = 86_400_000;

/// What the budgets have already spent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct BudgetUsage {
    /// Start of the current UTC day, epoch milliseconds.
    pub day_start_ms: i64,
    pub runs_today: u32,
    pub tokens_today: u64,
    /// Distinct (symbol, digest) targets already run for this PR or session.
    pub pr_targets: u32,
}

/// Start of the UTC day holding `now_ms`.
pub fn utc_day_start(now_ms: i64) -> i64 {
    now_ms - now_ms.rem_euclid(DAY_MS)
}

/// Usage at `now_ms`; PR usage is counted for `pr` (when known) or `session_id`.
pub fn usage(
    rows: &[LedgerRow],
    now_ms: i64,
    session_id: Option<i64>,
    pr: Option<u64>,
) -> BudgetUsage {
    let day_start_ms = utc_day_start(now_ms);
    let mut usage = BudgetUsage {
        day_start_ms,
        ..BudgetUsage::default()
    };
    let mut pr_targets = BTreeSet::new();
    // Whatever the outcome, a row that spent tokens was a run.
    for row in rows
        .iter()
        .filter(|row| row.outcome.is_run() || row.tokens.total() > 0)
    {
        let ts = row.ts_ms();
        if ts >= day_start_ms && ts < day_start_ms + DAY_MS {
            usage.runs_today += 1;
            usage.tokens_today = usage.tokens_today.saturating_add(row.tokens.total());
        }
        let same_pr = pr.is_some() && row.pr == pr;
        let same_session = session_id.is_some() && row.session_id == session_id;
        if same_pr || same_session {
            pr_targets.insert((row.node_ref.as_str(), row.content_digest.as_str()));
        }
    }
    usage.pr_targets = u32::try_from(pr_targets.len()).unwrap_or(u32::MAX);
    usage
}

/// Admit one more target, reserving its budget in `usage`, or name the
/// budget that refuses it.
pub fn admit(usage: &mut BudgetUsage, budget: &ProofBudget) -> Result<(), SkipReason> {
    if usage.pr_targets >= budget.max_targets_per_pr {
        return Err(SkipReason::BudgetPr);
    }
    if usage.runs_today >= budget.max_runs_per_day {
        return Err(SkipReason::BudgetDayRuns);
    }
    if usage
        .tokens_today
        .saturating_add(budget.max_tokens_per_target)
        > budget.max_tokens_per_day
    {
        return Err(SkipReason::BudgetDayTokens);
    }
    usage.pr_targets += 1;
    usage.runs_today += 1;
    usage.tokens_today = usage
        .tokens_today
        .saturating_add(budget.max_tokens_per_target);
    Ok(())
}
