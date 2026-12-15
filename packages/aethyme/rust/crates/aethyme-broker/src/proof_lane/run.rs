//! `proof plan` and `proof run`: build the plan, then attempt its targets
//! sequentially, one ledger row per target (and per budget refusal).
//!
//! One run per repository at a time (`.aethyme/run/proof-run.lock`); a
//! second invocation returns `already_running`. Adapters run in a disposable
//! export of the head revision under the caller's scratch directory, never
//! in the main checkout or a live session worktree.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use super::adapter::{AdapterRun, TARGET_SCHEMA, TargetBudget, TargetFile, run_adapter};
use super::config::ProofConfig;
use super::ledger::{self, LEDGER_SCHEMA, LedgerRow, ProofOutcome, TokenUsage};
use super::plan::{Candidate, PLAN_SCHEMA, ProofPlan, select};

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

fn row(
    config: &ProofConfig,
    plan: &ProofPlan,
    candidate: &Candidate,
    run: AdapterRun,
    now_ms: i64,
) -> LedgerRow {
    LedgerRow {
        schema: LEDGER_SCHEMA.into(),
        ts: crate::audit::format_utc_ms(now_ms),
        session_id: plan.session_id,
        pr: plan.pr,
        lane: "breeze".into(),
        node_ref: candidate.node_ref.clone(),
        path: candidate.path.clone(),
        symbol_identity: candidate.symbol_identity.clone(),
        start_line: candidate.start_line,
        end_line: candidate.end_line,
        content_digest: candidate.content_digest.clone(),
        outcome: run.outcome,
        replayed: run.replayed,
        tokens: run.tokens,
        wall_ms: run.wall_ms,
        compiles: run.compiles,
        report_path: run.report_path,
        adapter: Path::new(&config.adapter).file_name().map_or_else(
            || config.adapter.clone(),
            |name| name.to_string_lossy().into_owned(),
        ),
        adapter_version: run.adapter_version,
        reason: run.reason,
        assumptions: run.assumptions,
        budget: None,
    }
}

/// Record the plan's budget refusals, then run each target in `checkout`
/// with output under `output_root`. Rows are appended as they finish.
pub fn execute(
    config: &ProofConfig,
    main_root: &Path,
    plan: &ProofPlan,
    checkout: &Path,
    output_root: &Path,
) -> Vec<LedgerRow> {
    let mut rows = Vec::new();
    let now = crate::clock::epoch_ms();
    let refusals: Vec<LedgerRow> = plan
        .skipped
        .iter()
        .filter_map(|skipped| Some((skipped.reason.budget_key()?, skipped.candidate.as_ref()?)))
        .map(|(key, candidate)| {
            let mut refused = row(
                config,
                plan,
                candidate,
                AdapterRun {
                    outcome: ProofOutcome::SkippedBudget,
                    replayed: false,
                    tokens: TokenUsage::default(),
                    compiles: 0,
                    report_path: None,
                    assumptions: Vec::new(),
                    adapter_version: None,
                    reason: Some(format!("refused by [proof.budget] {key}")),
                    wall_ms: 0,
                },
                now,
            );
            refused.budget = Some(key.into());
            refused
        })
        .collect();
    let _ = ledger::append(main_root, &refusals);
    rows.extend(refusals);
    let adapter = main_root.join(&config.adapter);
    let revision = plan.head.clone().unwrap_or_default();
    for (index, candidate) in plan.targets.iter().enumerate() {
        let target = TargetFile {
            schema: TARGET_SCHEMA,
            repo_root: checkout.display().to_string(),
            revision: revision.clone(),
            node_ref: candidate.node_ref.clone(),
            path: candidate.path.clone(),
            symbol_identity: candidate.symbol_identity.clone(),
            start_line: candidate.start_line,
            end_line: candidate.end_line,
            content_digest: candidate.content_digest.clone(),
            budget: TargetBudget {
                max_tokens: config.budget.max_tokens_per_target,
                max_wall_seconds: config.budget.max_wall_seconds_per_target,
            },
        };
        let out_dir = output_root.join(format!("{}-{index}", crate::clock::epoch_ms()));
        let run = {
            let _span = crate::phase_telemetry::span("proof_target_run");
            run_adapter(
                &adapter,
                &target,
                &out_dir,
                checkout,
                Duration::from_secs(config.budget.max_wall_seconds_per_target),
            )
        };
        crate::phase_telemetry::add_keyed(
            "proof_target_outcome",
            run.outcome.as_str(),
            Duration::from_millis(run.wall_ms),
        );
        remove_build_caches(&out_dir);
        let mut finished = row(config, plan, candidate, run, crate::clock::epoch_ms());
        if finished.report_path.is_none() {
            finished.report_path = Some(out_dir.display().to_string());
        }
        let _ = ledger::append(main_root, std::slice::from_ref(&finished));
        rows.push(finished);
    }
    rows
}

/// Drop Lean build caches (`.lake`, tens of MB each) an adapter left in its
/// output directory; the report, result and logs are kept.
fn remove_build_caches(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if entry.file_name() == ".lake" {
                let _ = std::fs::remove_dir_all(&path);
            } else {
                remove_build_caches(&path);
            }
        }
    }
}

/// Export `head` into a fresh directory under `scratch` (`git archive`).
fn export_head(checkout: &Path, head: &str, scratch: &Path) -> Result<PathBuf, String> {
    let target = scratch.join(format!("proof-checkout-{}", crate::clock::epoch_ms()));
    std::fs::create_dir_all(&target)
        .map_err(|error| format!("cannot create {}: {error}", target.display()))?;
    let mut archive = crate::git::git_command();
    archive
        .current_dir(checkout)
        .args(["archive", "--format=tar", head])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let _span = crate::phase_telemetry::subprocess_span(&archive);
    let mut archive = archive
        .spawn()
        .map_err(|error| format!("cannot run git archive: {error}"))?;
    let stdout = archive.stdout.take().ok_or("git archive has no stdout")?;
    let extracted = std::process::Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(&target)
        .stdin(stdout)
        .status();
    let archived = archive.wait();
    match (archived, extracted) {
        (Ok(a), Ok(t)) if a.success() && t.success() => Ok(target),
        _ => {
            let _ = std::fs::remove_dir_all(&target);
            Err(format!("cannot export {head} for the adapter"))
        }
    }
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
        report.rows = execute(
            config,
            &request.main_root,
            &runnable,
            &workdir,
            &output_root,
        );
        if let Some(checkout) = checkout {
            let _ = std::fs::remove_dir_all(checkout);
        }
    }
    report.plan = Some(plan);
    report
}
