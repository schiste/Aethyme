//! `proof plan` and `proof run`: build the plan, then attempt its targets
//! sequentially, one ledger row per target (and per budget refusal).
//!
//! One run per repository at a time (`.aethyme/run/proof-run.lock`); a
//! second invocation returns `already_running` and leaves a coalesced
//! request (`pending`) the running process claims when its targets are done.
//! Adapters run in a disposable
//! export of the head revision under the caller's scratch directory, never
//! in the main checkout or a live session worktree.

use std::path::PathBuf;

use serde::Serialize;

use super::config::ProofConfig;
use super::ledger::{self, LedgerRow};
use super::plan::{PLAN_SCHEMA, ProofPlan, select};

pub const RUN_SCHEMA: &str = "aethyme.proof-run/v1";
const RUN_LOCK: &str = "proof-run.lock";
/// Pending requests one process runs after its own before leaving the rest
/// for the next trigger.
pub const MAX_EXTRA_PASSES: u32 = 3;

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
    /// `completed`, `dry_run`, `already_running` or `disabled`. `plan` is the
    /// last pass's plan and `rows` every pass's rows.
    pub status: &'static str,
    pub plan: Option<ProofPlan>,
    pub rows: Vec<LedgerRow>,
    /// Report directories older than 24 hours removed at the start of this run.
    pub swept_run_dirs: u64,
    /// This invocation found the lock held and left a pending request.
    pub pending_recorded: bool,
    /// Pending requests this process claimed and ran after its own targets.
    pub pending_claimed: u32,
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
            pending_recorded: false,
            pending_claimed: 0,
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

/// `proof run`: lock (or leave a pending request), then plan and (unless
/// `dry_run`) execute; pending requests left meanwhile run afterwards.
pub fn run(config: &ProofConfig, request: &ProofRequest, dry_run: bool) -> ProofRunReport {
    run_claiming(config, request, dry_run, &|ran_head| {
        super::pending::claim(&request.main_root, ran_head, crate::clock::epoch_ms())
    })
}

/// [`run`] with the claim of the next pending request injected: it is asked,
/// under the run lock, for the request left after a pass that proved
/// `ran_head`. Tests drive the pass bound through it without a racing writer.
pub(super) fn run_claiming(
    config: &ProofConfig,
    request: &ProofRequest,
    dry_run: bool,
    claim: &dyn Fn(&str) -> Option<super::pending::PendingRequest>,
) -> ProofRunReport {
    if !config.enabled {
        return ProofRunReport::bare("disabled");
    }
    let try_lock = || {
        crate::file_lock::repository_run_directory(&request.main_root)
            .and_then(|dir| crate::file_lock::open_lock_file(&dir.join(RUN_LOCK)))
            .and_then(crate::file_lock::ExclusiveFileLock::try_acquire)
    };
    let mut recorded = false;
    let held = match try_lock() {
        Ok(Some(held)) => held,
        Ok(None) if dry_run => return ProofRunReport::bare("already_running"),
        Ok(None) => {
            let now = crate::clock::epoch_ms();
            let head = super::run_pass::resolved_head(request);
            let mut report = ProofRunReport::bare("already_running");
            match super::pending::record(&request.main_root, &head, request.session_id, now) {
                Ok(()) => report.pending_recorded = true,
                Err(error) => report.error = Some(error),
            }
            recorded = report.pending_recorded;
            // The holder may have finished claiming just before the record.
            match try_lock() {
                Ok(Some(held)) if recorded => held,
                _ => return report,
            }
        }
        Err(error) => {
            let mut report = ProofRunReport::bare("completed");
            report.error = Some(format!("cannot take the proof run lock: {error}"));
            return report;
        }
    };
    let mut report = ProofRunReport::bare(if dry_run { "dry_run" } else { "completed" });
    report.pending_recorded = recorded;
    report.swept_run_dirs =
        super::sweep::sweep_old_runs(&request.main_root, std::time::SystemTime::now());
    let mut current = request.clone();
    let mut ran_head = super::run_pass::pass(config, &current, dry_run, &mut report);
    while !dry_run && report.pending_claimed < MAX_EXTRA_PASSES {
        let Some(pending) = claim(&ran_head) else {
            break;
        };
        report.pending_claimed += 1;
        current = super::run_pass::follow_up(&current, &pending);
        ran_head = super::run_pass::pass(config, &current, dry_run, &mut report);
    }
    drop(held);
    report
}
