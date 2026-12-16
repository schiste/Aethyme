//! `broker status` advice for the proof lane, only when `[proof] enabled`:
//! a replayed refutation still on the default checkout's HEAD, an exhausted
//! daily budget, and a computed "disable" kill verdict. Pull-only: nothing
//! here reaches an agent prompt.

use std::path::Path;

use super::config::ProofConfig;
use super::stats::KillVerdict;
use crate::{StatusAdvice, StatusAdviceSeverity};

fn advice(
    id: &'static str,
    severity: StatusAdviceSeverity,
    reason: &'static str,
    summary: String,
    evidence: Vec<String>,
    command: &str,
) -> StatusAdvice {
    StatusAdvice {
        id,
        severity,
        reason,
        summary,
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec![command.into()],
    }
}

/// The proof rows for `broker status`; empty (after one config read) when
/// the lane is disabled or its config cannot be read.
pub fn status_advice(main_root: &Path, now_ms: i64) -> Vec<StatusAdvice> {
    let Ok(config) = ProofConfig::load(main_root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if config.flight.enabled
        && let Some(reason) = super::semantics_pin::load(main_root).and_then(|pin| pin.tainted)
    {
        out.push(advice(
            "proof.semantics-tainted",
            StatusAdviceSeverity::Warning,
            "the flight lane's shared semantics build outputs changed outside the broker's own build; every flight session is blocked until it is rebuilt clean and re-pinned",
            "flight sessions are blocked: semantics_tainted".into(),
            vec![reason],
            "aethyme broker advanced proof project flight repin-semantics",
        ));
    }
    if !config.enabled {
        return out;
    }
    let (rows, _) = super::ledger::load(main_root);
    if let Ok(repo) = crate::GitRepo::discover(main_root)
        && let Some(head) = repo.resolve_ref("HEAD")
    {
        let blocking = super::check::check_rows(&repo, &head, &rows).blocking;
        if !blocking.is_empty() {
            out.push(advice(
                "proof.refuted-unchanged",
                StatusAdviceSeverity::Warning,
                "a natively replayed counterexample refutes a symbol that is unchanged on the main checkout",
                format!("{} replayed refutation(s) still apply", blocking.len()),
                blocking
                    .iter()
                    .map(|row| format!("{}: {}", row.path, row.symbol_identity.as_deref().unwrap_or(&row.node_ref)))
                    .collect(),
                "aethyme broker advanced proof status",
            ));
        }
    }
    let usage = super::admission::usage(&rows, now_ms, None, None);
    if usage.runs_today >= config.budget.max_runs_per_day
        || usage.tokens_today >= config.budget.max_tokens_per_day
    {
        out.push(advice(
            "proof.budget-exhausted",
            StatusAdviceSeverity::Notice,
            "the proof lane's daily budget is spent; new targets are recorded as skipped_budget until the UTC day ends",
            format!("{} run(s), {} token(s) today", usage.runs_today, usage.tokens_today),
            Vec::new(),
            "aethyme broker advanced proof stats",
        ));
    }
    let stats = super::stats::stats(&rows, &config.kill, config.kill.window_days, now_ms);
    if stats.verdict == KillVerdict::Disable {
        out.push(advice(
            "proof.kill-verdict-disable",
            StatusAdviceSeverity::Warning,
            "the proof lane's kill criteria say it does not pay for itself; set [proof] enabled = false",
            "proof lane kill verdict: disable".into(),
            stats.reasons,
            "aethyme broker advanced proof stats",
        ));
    }
    out
}
