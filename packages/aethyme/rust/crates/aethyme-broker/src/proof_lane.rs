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
mod config_lane;
mod config_lane_check;
mod config_limits;
mod decisions;
mod detach;
mod execute;
mod export;
mod guard;
mod head_digest;
mod head_range;
mod inputs;
mod lane;
mod ledger;
mod ledger_lane;
mod locate;
mod outcome;
mod owner_digest;
mod owner_files;
mod pending;
mod plan;
mod progress;
mod project_admission;
mod project_detach;
mod project_dir;
mod project_finish;
mod project_lock;
mod project_refresh;
mod project_report;
mod project_row;
mod project_run;
mod project_session;
mod project_state;
mod project_status;
mod project_target;
mod reap;
mod result;
mod result_claims;
mod run;
mod run_pass;
mod semantics_build;
mod semantics_check;
mod semantics_digest;
mod semantics_pin;
mod semantics_repin;
mod skip_reason;
mod stats;
mod status;
mod sweep;
mod symbols_only;
#[cfg(test)]
mod tests;
mod tree_sync;
mod tree_walk;

pub use adapter::{RESULT_SCHEMA, TARGET_SCHEMA};
pub use admission::BudgetUsage;
pub use advice::status_advice;
pub use check::{BlockingRefutation, CHECK_SCHEMA, ProofCheckReport, check};
pub use comment::{COMMENT_MARKER, body as comment_body};
pub use comment_upsert::{Upsert, choose as choose_comment, gh_call as comment_gh_call};
pub use config::{DEFAULT_ADAPTER, ProofBudget, ProofConfig, ProofKillCriteria};
pub use config_lane::{
    CERT_ADAPTER, FLIGHT_ADAPTER, ProjectBudget, ProjectLaneConfig, ProjectSpec,
};
pub use decisions::{OpenDecision, parse_open as parse_open_decisions};
pub use detach::{on_push, spawn_detached};
pub use lane::ProjectLane;
pub use ledger::{LEDGER_SCHEMA, LedgerRow, ProofOutcome, TokenUsage, ledger_path};
pub use plan::{Candidate, PLAN_SCHEMA, ProofPlan, SkipReason, Skipped};
pub use project_detach::spawn as spawn_project_detached;
pub use project_report::{PROJECT_SCHEMA, ProjectAction, ProjectReport};
pub use project_run::{ProjectRequest, run as run_project};
pub use project_state::ProjectState;
pub use project_status::{
    PROJECT_LIST_SCHEMA, ProjectListReport, ProjectSummary, list as list_projects,
};
pub use run::{ProofRequest, ProofRunReport, RUN_SCHEMA, plan, run};
pub use semantics_repin::{REPIN_SCHEMA, RepinReport, repin as repin_semantics};
pub use stats::stats_for_lane;
pub use stats::{KillVerdict, ProofStats, STATS_SCHEMA, stats};
pub use status::{ProofStatusReport, STATUS_SCHEMA, status};

/// The ledger rows, for `proof stats`.
pub fn load_ledger(main_root: &std::path::Path) -> Vec<LedgerRow> {
    ledger::load_all(main_root).0
}
