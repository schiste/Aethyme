//! The proof lane: budgeted, telemetered formal checks of changed symbols.
//!
//! Off by default (`[proof] enabled = false`): an unused lane costs one
//! config read. When enabled, `proof plan` maps a session's diff onto graph
//! units (`changed_symbols`), keeps callables inside `risk_paths`, drops
//! symbols whose head bytes already have a decisive ledger row, and admits
//! the rest against hard budgets. `proof run` hands each target to an
//! adapter (`aethyme.proof-adapter/v1`) and appends one row per target to
//! the main checkout's `.aethyme/run/proof-ledger.ndjson`. `proof check` is
//! the gate: it blocks only on a natively replayed refutation whose symbol
//! is byte-identical at head. `proof stats` computes the kill verdict.
//!
//! Design: policy (c) "mixed" — never block on unknown, advisory only for
//! unproven high-risk symbols.

mod adapter;
mod admission;
mod advice;
mod check;
mod comment;
mod comment_upsert;
mod config;
mod config_limits;
mod detach;
mod execute;
mod export;
mod guard;
mod head_digest;
mod head_range;
mod inputs;
mod ledger;
mod locate;
mod outcome;
mod pending;
mod plan;
mod progress;
mod reap;
mod result;
mod run;
mod run_pass;
mod skip_reason;
mod stats;
mod status;
mod sweep;
mod symbols_only;
#[cfg(test)]
mod tests;

pub use adapter::{RESULT_SCHEMA, TARGET_SCHEMA};
pub use admission::BudgetUsage;
pub use advice::status_advice;
pub use check::{BlockingRefutation, CHECK_SCHEMA, ProofCheckReport, check};
pub use comment::{COMMENT_MARKER, body as comment_body};
pub use comment_upsert::{Upsert, choose as choose_comment, gh_call as comment_gh_call};
pub use config::{DEFAULT_ADAPTER, ProofBudget, ProofConfig, ProofKillCriteria};
pub use detach::{on_push, spawn_detached};
pub use ledger::{LEDGER_SCHEMA, LedgerRow, ProofOutcome, TokenUsage, ledger_path};
pub use plan::{Candidate, PLAN_SCHEMA, ProofPlan, SkipReason, Skipped};
pub use run::{ProofRequest, ProofRunReport, RUN_SCHEMA, plan, run};
pub use stats::{KillVerdict, ProofStats, STATS_SCHEMA, stats};
pub use status::{ProofStatusReport, STATUS_SCHEMA, status};

/// The ledger rows, for `proof stats`.
pub fn load_ledger(main_root: &std::path::Path) -> Vec<LedgerRow> {
    ledger::load(main_root).0
}
