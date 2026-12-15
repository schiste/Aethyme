//! `proof plan` and `proof run`: build the plan, then attempt its targets
//! sequentially, one ledger row per target (and per budget refusal).
//!
//! One run per repository at a time (`.aethyme/run/proof-run.lock`); a
//! second invocation returns `already_running`. Adapters run in a disposable
//! export of the head revision under the caller's scratch directory, never
//! in the main checkout or a live session worktree.

use std::path::PathBuf;

use serde::Serialize;

use super::execute::execute;
use super::export::export_head;
use super::config::ProofConfig;
use super::ledger::{self, LedgerRow};
use super::plan::{PLAN_SCHEMA, ProofPlan, select};

pub const RUN_SCHEMA: &str = "aethyme.proof-run/v1";
const RUN_LOCK: &str = "proof-run.lock";

/// What to plan and where to run it.
#[derive(Debug, Clone)]
pub struct ProofRequest {
    pub main_root: PathBuf,
    /// Any checkout of the repository; Git reads run here.
    pub checkout: PathBuf,
    pub session_id: Option<i64>,
    pub pr: Option<u64>,
    pub session_base: Option<String>,
    pub base: Option<String>,
    pub head: String,
    /// Where the disposable head export goes (the session scratch).
    pub scratch: PathBuf,
}

/// `proof run --json`.
#[derive(Debug, Clone, Serialize)]
pub struct ProofRunReport {
    pub schema: &'static str,
    /// `completed`, `dry_run`, `already_running` or `disabled`.
    pub status: &'static str,
    pub plan: Option<ProofPlan>,
    pub rows: Vec<LedgerRow>,
    /// Report directories older than 24 hours removed at the start of this run.
    pub swept_run_dirs: u64,
    pub error: Option<String>,
}

impl ProofRunReport {
    fn bare(status: &'static str) -> Self {
        Self {
            schema: RUN_SCHEMA,
            status,
            plan: None,
            rows: Vec::new(),
            swept_run_dirs: 0,
            error: None,
        }
    }
}

/// Build the plan for `request` at `now_ms`. A disabled lane plans nothing
/// and reads nothing beyond the config its caller already read.
pub fn plan(config: &ProofConfig, request: &ProofRequest, now_ms: i64) -> ProofPlan {
    let mut plan = ProofPlan {
        schema: PLAN_SCHEMA,
        enabled: config.enabled,
        session_id: request.session_id,
        pr: request.pr,
        base: None,
        head: None,
        units_revision: None,
        changed_symbols_status: "disabled".into(),
        explanation: "[proof] enabled is false".into(),
        targets: Vec::new(),
        skipped: Vec::new(),
        usage: Default::default(),
    };
    if !config.enabled {
        return plan;
    }
    let _span = crate::phase_telemetry::span("proof_plan");
    let inputs = super::inputs::collect(
        &request.main_root,
        &request.checkout,
        request.session_base.as_deref(),
        request.base.as_deref(),
        &request.head,
    );
    let (rows, _) = ledger::load(&request.main_root);
    let usage = {
        let _span = crate::phase_telemetry::span("proof_admission");
        super::admission::usage(&rows, now_ms, request.session_id, request.pr)
    };
    let (targets, mut skipped, usage) = select(inputs.candidates, config, &rows, usage);
    skipped.extend(inputs.skipped);
    plan.base = inputs.base;
    plan.head = inputs.head;
    plan.units_revision = inputs.units_revision;
    plan.changed_symbols_status = inputs.status;
    plan.explanation = inputs.explanation;
    plan.targets = targets;
    plan.skipped = skipped;
    plan.usage = usage;
    plan
}

/// `proof run`: lock, plan, and (unless `dry_run`) execute.
pub fn run(config: &ProofConfig, request: &ProofRequest, dry_run: bool) -> ProofRunReport {
    if !config.enabled {
        return ProofRunReport::bare("disabled");
    }
    let lock = crate::file_lock::repository_run_directory(&request.main_root)
        .and_then(|dir| crate::file_lock::open_lock_file(&dir.join(RUN_LOCK)))
        .and_then(crate::file_lock::ExclusiveFileLock::try_acquire);
    let _held = match lock {
        Ok(Some(held)) => held,
        Ok(None) => return ProofRunReport::bare("already_running"),
        Err(error) => {
            let mut report = ProofRunReport::bare("completed");
            report.error = Some(format!("cannot take the proof run lock: {error}"));
            return report;
        }
    };
    let swept = super::sweep::sweep_old_runs(&request.main_root, std::time::SystemTime::now());
    let plan = plan(config, request, crate::clock::epoch_ms());
    let mut report = ProofRunReport::bare(if dry_run { "dry_run" } else { "completed" });
    report.swept_run_dirs = swept;
    if !dry_run {
        let output_root = request.main_root.join(super::sweep::RUNS_DIR);
        let checkout = match (plan.targets.is_empty(), plan.head.as_deref()) {
            (false, Some(head)) => match export_head(&request.checkout, head, &request.scratch) {
                Ok(checkout) => Some(checkout),
                Err(error) => {
                    report.error = Some(error);
                    None
                }
            },
            _ => None,
        };
        let mut runnable = plan.clone();
        if checkout.is_none() {
            runnable.targets.clear();
        }
        let workdir = checkout.clone().unwrap_or_else(|| request.scratch.clone());
        let mut ledger_errors = Vec::new();
        report.rows = execute(
            config,
            &request.main_root,
            &runnable,
            &workdir,
            &output_root,
            &mut ledger_errors,
        );
        if !ledger_errors.is_empty() {
            report.error = Some(ledger_errors.join("; "));
        }
        if let Some(checkout) = checkout {
            let _span = crate::phase_telemetry::span("proof_export_cleanup");
            super::reap::remove_tree(&checkout, "proof checkout");
        }
    }
    report.plan = Some(plan);
    report
}
