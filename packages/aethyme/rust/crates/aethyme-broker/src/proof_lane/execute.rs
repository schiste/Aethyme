//! Attempting a plan's targets with the adapter, one ledger row each.

use std::path::Path;
use std::time::Duration;

use super::adapter::{AdapterRun, TARGET_SCHEMA, TargetBudget, TargetFile, run_adapter};
use super::config::ProofConfig;
use super::ledger::{self, LEDGER_SCHEMA, LedgerRow, ProofOutcome, TokenUsage};
use super::plan::{Candidate, ProofPlan};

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
        tokens_estimated: run.tokens_estimated,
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
        project: None,
        pinned_digest: None,
        pinned_changed: false,
        pinned_changed_paths: Vec::new(),
        semantics_extended: false,
    }
}

/// Record the plan's budget refusals, then run each target in `checkout`
/// with output under `output_root`. Rows are appended as they finish; a row
/// the ledger could not take is described in `ledger_errors`.
pub fn execute(
    config: &ProofConfig,
    main_root: &Path,
    plan: &ProofPlan,
    checkout: &Path,
    output_root: &Path,
    ledger_errors: &mut Vec<String>,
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
                    tokens_estimated: false,
                    compiles: 0,
                    report_path: None,
                    assumptions: Vec::new(),
                    adapter_version: None,
                    reason: Some(format!("refused by [proof.budget] {key}")),
                    wall_ms: 0,
                    claims: None,
                },
                now,
            );
            refused.budget = Some(key.into());
            refused
        })
        .collect();
    let (existing, _) = ledger::load(main_root);
    let refusals: Vec<LedgerRow> = refusals
        .into_iter()
        .filter(|refused| !already_refused(&existing, refused))
        .collect();
    super::reap::record(main_root, &refusals, ledger_errors);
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
        {
            let _span = crate::phase_telemetry::span("proof_export_cleanup");
            remove_build_caches(&out_dir);
        }
        let mut finished = row(config, plan, candidate, run, crate::clock::epoch_ms());
        if finished.outcome == ProofOutcome::BudgetExceeded {
            finished.budget = Some("max_tokens_per_target".into());
        }
        if finished.report_path.is_none() {
            finished.report_path = Some(out_dir.display().to_string());
        }
        super::reap::record(main_root, std::slice::from_ref(&finished), ledger_errors);
        rows.push(finished);
    }
    rows
}

/// A budget refusal repeats on every run until the budget resets; one row per
/// target bytes and budget key is the record, the rest would be noise.
fn already_refused(existing: &[LedgerRow], refused: &LedgerRow) -> bool {
    existing.iter().any(|row| {
        row.outcome == ProofOutcome::SkippedBudget
            && row.node_ref == refused.node_ref
            && row.content_digest == refused.content_digest
            && row.budget == refused.budget
    })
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
                super::reap::remove_tree(&path, "build cache");
            } else {
                remove_build_caches(&path);
            }
        }
    }
}
