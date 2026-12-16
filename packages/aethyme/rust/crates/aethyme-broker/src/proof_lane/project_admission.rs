//! Admission of one session against `[proof.<lane>.budget]`: pure arithmetic
//! over ledger rows of the lane. A day is the UTC calendar day and a week is
//! the trailing seven days; only rows that ran or spent tokens count, as in
//! the breeze lane.

use serde::Serialize;

use super::config_lane::ProjectBudget;
use super::ledger::LedgerRow;

const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ProjectUsage {
    pub sessions_today: u32,
    pub tokens_today: u64,
    pub tokens_week: u64,
}

/// What the lane has already spent at `now_ms`.
pub fn usage(rows: &[LedgerRow], lane: &str, now_ms: i64) -> ProjectUsage {
    let day_start = super::admission::utc_day_start(now_ms);
    let mut usage = ProjectUsage::default();
    for row in rows
        .iter()
        .filter(|row| row.lane == lane && (row.outcome.is_run() || row.tokens.total() > 0))
    {
        let ts = row.ts_ms();
        if ts > now_ms {
            continue;
        }
        if ts >= now_ms - 7 * DAY_MS {
            usage.tokens_week = usage.tokens_week.saturating_add(row.tokens.total());
        }
        if ts >= day_start {
            usage.sessions_today += 1;
            usage.tokens_today = usage.tokens_today.saturating_add(row.tokens.total());
        }
    }
    usage
}

/// `Ok` when one more session fits, else the budget key that refuses it.
pub fn admit(usage: &ProjectUsage, budget: &ProjectBudget) -> Result<(), &'static str> {
    if usage.sessions_today >= budget.max_sessions_per_day {
        return Err("max_sessions_per_day");
    }
    if usage
        .tokens_week
        .saturating_add(budget.max_tokens_per_session)
        > budget.max_tokens_per_week
    {
        return Err("max_tokens_per_week");
    }
    Ok(())
}
