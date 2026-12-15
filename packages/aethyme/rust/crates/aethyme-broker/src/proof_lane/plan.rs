//! Target selection: which changed symbols a proof run should attempt.
//! Pure over its inputs; the Git and graph reads live in `inputs`.
//!
//! Order per candidate: callable kind, risk scope, freshness (a decisive
//! ledger row for the same `node_ref` AND the same head digest), then budget
//! admission. A row is fresh only for its own `node_ref`: a caller's proof
//! that assumed a callee's contract never makes the callee fresh.

use std::collections::BTreeMap;

use serde::Serialize;

use super::admission::{self, BudgetUsage};
use super::config::ProofConfig;
use super::ledger::{LedgerRow, ProofOutcome};

pub const PLAN_SCHEMA: &str = "aethyme.proof-plan/v1";

/// A changed symbol located at the head revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub node_ref: String,
    pub path: String,
    pub symbol_identity: Option<String>,
    pub kind: String,
    /// Head-side lines.
    pub start_line: u32,
    pub end_line: u32,
    /// Head digest, `GraphUnit.content_digest` framing.
    pub content_digest: String,
}

/// Why a symbol is not a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    NotInRiskScope,
    NotCallable,
    FreshProved,
    FreshRefuted,
    BudgetPr,
    BudgetDayRuns,
    BudgetDayTokens,
    UnavailableUnits,
    RemovedAtHead,
}

impl SkipReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInRiskScope => "not_in_risk_scope",
            Self::NotCallable => "not_callable",
            Self::FreshProved => "fresh_proved",
            Self::FreshRefuted => "fresh_refuted",
            Self::BudgetPr => "budget_pr",
            Self::BudgetDayRuns => "budget_day_runs",
            Self::BudgetDayTokens => "budget_day_tokens",
            Self::UnavailableUnits => "unavailable_units",
            Self::RemovedAtHead => "removed_at_head",
        }
    }

    /// The `[proof.budget]` key behind a budget refusal.
    pub fn budget_key(self) -> Option<&'static str> {
        match self {
            Self::BudgetPr => Some("max_targets_per_pr"),
            Self::BudgetDayRuns => Some("max_runs_per_day"),
            Self::BudgetDayTokens => Some("max_tokens_per_day"),
            _ => None,
        }
    }
}

/// A symbol that is not a target, and why. `candidate` is absent when the
/// whole change was unavailable before any symbol could be named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub reason: SkipReason,
    pub candidate: Option<Candidate>,
    pub detail: Option<String>,
}

/// `proof plan --json`.
#[derive(Debug, Clone, Serialize)]
pub struct ProofPlan {
    pub schema: &'static str,
    pub enabled: bool,
    pub session_id: Option<i64>,
    pub pr: Option<u64>,
    pub base: Option<String>,
    pub head: Option<String>,
    /// The revision the graph units (and so `base`) are bound to.
    pub units_revision: Option<String>,
    pub changed_symbols_status: String,
    pub explanation: String,
    pub targets: Vec<Candidate>,
    pub skipped: Vec<Skipped>,
    pub usage: BudgetUsage,
}

impl ProofPlan {
    /// Count of skipped symbols per reason.
    pub fn skipped_by_reason(&self) -> BTreeMap<&'static str, u64> {
        let mut counts = BTreeMap::new();
        for skipped in &self.skipped {
            *counts.entry(skipped.reason.as_str()).or_default() += 1;
        }
        counts
    }
}

fn is_callable(kind: &str) -> bool {
    aethyme_graph_schema::NodeKind::from_name(kind)
        .is_ok_and(|kind| kind.category() == aethyme_graph_schema::NodeKindCategory::Callable)
}

/// Split `candidates` into admitted targets and skipped symbols. `usage` is
/// what the budgets had spent before this plan; the returned usage includes
/// the reservations of the admitted targets.
pub fn select(
    candidates: Vec<Candidate>,
    config: &ProofConfig,
    rows: &[LedgerRow],
    mut usage: BudgetUsage,
) -> (Vec<Candidate>, Vec<Skipped>, BudgetUsage) {
    let mut scope = globset::GlobSetBuilder::new();
    for glob in &config.risk_paths {
        if let Ok(glob) = globset::Glob::new(glob) {
            scope.add(glob);
        }
    }
    let scope = scope.build().unwrap_or_else(|_| globset::GlobSet::empty());
    let mut targets = Vec::new();
    let mut skipped = Vec::new();
    for candidate in candidates {
        let latest_decisive = rows
            .iter()
            .rev()
            .find(|row| {
                row.outcome.is_decisive()
                    && row.node_ref == candidate.node_ref
                    && row.content_digest == candidate.content_digest
            })
            .map(|row| row.outcome);
        let verdict = if !is_callable(&candidate.kind) {
            Err(SkipReason::NotCallable)
        } else if config.risk_paths.is_empty() || !scope.is_match(&candidate.path) {
            Err(SkipReason::NotInRiskScope)
        } else if latest_decisive == Some(ProofOutcome::Proved) {
            Err(SkipReason::FreshProved)
        } else if latest_decisive == Some(ProofOutcome::Refuted) {
            Err(SkipReason::FreshRefuted)
        } else {
            admission::admit(&mut usage, &config.budget)
        };
        match verdict {
            Ok(()) => targets.push(candidate),
            Err(reason) => skipped.push(Skipped {
                reason,
                candidate: Some(candidate),
                detail: reason
                    .budget_key()
                    .map(|key| format!("[proof.budget] {key}")),
            }),
        }
    }
    (targets, skipped, usage)
}
