//! `proof stats`: totals over a window and the computed kill verdict, so
//! whether the lane pays for itself is read from data, not remembered.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::config::ProofKillCriteria;
use super::ledger::{LedgerRow, ProofOutcome};

pub const STATS_SCHEMA: &str = "aethyme.proof-stats/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KillVerdict {
    Continue,
    Disable,
    InsufficientData,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProofStats {
    pub schema: &'static str,
    /// `breeze` for [`stats`]; [`stats_for_lane`] names the lane it judged.
    pub lane: String,
    pub window_days: u32,
    pub since: String,
    /// Rows whose adapter ran.
    pub targets: u64,
    pub outcomes: BTreeMap<&'static str, u64>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub wall_ms: u64,
    pub compiles: u64,
    /// Distinct (symbol, digest) replayed refutations.
    pub confirmed_bugs: u64,
    pub tokens_per_confirmed_bug: Option<u64>,
    /// Budget refusals per `[proof.budget]` key.
    pub budget_refusals: BTreeMap<String, u64>,
    pub verdict: KillVerdict,
    pub reasons: Vec<String>,
}

/// [`stats`] over the rows of one `lane` only: each lane has its own
/// `[proof.*.kill]` criteria and never sees another lane's sessions.
pub fn stats_for_lane(
    rows: &[LedgerRow],
    lane: &str,
    kill: &ProofKillCriteria,
    window_days: u32,
    now_ms: i64,
) -> ProofStats {
    let own: Vec<LedgerRow> = rows
        .iter()
        .filter(|row| row.lane == lane)
        .cloned()
        .collect();
    ProofStats {
        lane: lane.to_string(),
        ..stats(&own, kill, window_days, now_ms)
    }
}

/// Stats over the `window_days` before `now_ms`, judged by `kill`.
pub fn stats(
    rows: &[LedgerRow],
    kill: &ProofKillCriteria,
    window_days: u32,
    now_ms: i64,
) -> ProofStats {
    let _span = crate::phase_telemetry::span("proof_stats");
    let since_ms = now_ms - i64::from(window_days) * 86_400_000;
    let mut out = ProofStats {
        schema: STATS_SCHEMA,
        lane: "breeze".into(),
        window_days,
        since: crate::audit::format_utc_ms(since_ms),
        targets: 0,
        outcomes: BTreeMap::new(),
        tokens_in: 0,
        tokens_out: 0,
        wall_ms: 0,
        compiles: 0,
        confirmed_bugs: 0,
        tokens_per_confirmed_bug: None,
        budget_refusals: BTreeMap::new(),
        verdict: KillVerdict::InsufficientData,
        reasons: Vec::new(),
    };
    let mut bugs = BTreeSet::new();
    for row in rows.iter().filter(|row| row.ts_ms() >= since_ms) {
        *out.outcomes.entry(row.outcome.as_str()).or_default() += 1;
        if row.outcome == ProofOutcome::SkippedBudget {
            let key = row.budget.clone().unwrap_or_else(|| "unknown".into());
            *out.budget_refusals.entry(key).or_default() += 1;
            continue;
        }
        out.targets += 1;
        out.tokens_in = out.tokens_in.saturating_add(row.tokens.input);
        out.tokens_out = out.tokens_out.saturating_add(row.tokens.output);
        out.wall_ms = out.wall_ms.saturating_add(row.wall_ms);
        out.compiles = out.compiles.saturating_add(row.compiles);
        if row.outcome == ProofOutcome::Refuted && row.replayed {
            bugs.insert((row.node_ref.as_str(), row.content_digest.as_str()));
        }
    }
    out.confirmed_bugs = bugs.len() as u64;
    let tokens = out.tokens_in.saturating_add(out.tokens_out);
    out.tokens_per_confirmed_bug = (out.confirmed_bugs > 0).then(|| tokens / out.confirmed_bugs);
    let judged: u64 = ["proved", "refuted", "unknown"]
        .iter()
        .map(|outcome| out.outcomes.get(outcome).copied().unwrap_or(0))
        .sum();
    (out.verdict, out.reasons) = if judged < u64::from(kill.min_targets) {
        (
            KillVerdict::InsufficientData,
            vec![format!(
                "{judged} judged run(s) in the window; a verdict needs {}",
                kill.min_targets
            )],
        )
    } else if out.confirmed_bugs < u64::from(kill.min_confirmed_bugs) {
        (
            KillVerdict::Disable,
            vec![format!(
                "{} confirmed bug(s) in {judged} judged run(s); [proof.kill] min_confirmed_bugs is {}",
                out.confirmed_bugs, kill.min_confirmed_bugs
            )],
        )
    } else if out
        .tokens_per_confirmed_bug
        .is_some_and(|per_bug| per_bug > kill.max_tokens_per_confirmed_bug)
    {
        (
            KillVerdict::Disable,
            vec![format!(
                "{} tokens per confirmed bug exceeds [proof.kill] max_tokens_per_confirmed_bug {}",
                out.tokens_per_confirmed_bug.unwrap_or(0),
                kill.max_tokens_per_confirmed_bug
            )],
        )
    } else {
        (
            KillVerdict::Continue,
            vec![format!(
                "{} confirmed bug(s) at {} tokens each",
                out.confirmed_bugs,
                out.tokens_per_confirmed_bug.unwrap_or(0)
            )],
        )
    };
    out
}
