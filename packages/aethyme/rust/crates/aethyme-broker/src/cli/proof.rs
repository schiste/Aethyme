//! `aethyme broker advanced proof plan|run|check|status|stats`: argument
//! handling, rendering and command-metric details for [`crate::proof_lane`].
//! A disabled lane answers from the config alone: no broker open, no ledger.

use std::path::{Path, PathBuf};

use super::*;
use crate::proof_lane::{self, ProofConfig, ProofRequest};

/// The session facts a plan or run needs, read from a broker snapshot that
/// is closed again before any adapter starts.
struct SessionFacts {
    checkout: PathBuf,
    base: Option<String>,
    pr: Option<u64>,
    scratch: PathBuf,
}

fn session_facts(session_id: i64) -> Result<SessionFacts, UsageError> {
    let broker = open_broker(true)?;
    let session = broker.store_ref().session(session_id)?;
    let pr = broker
        .store_ref()
        .session_pull_request_watch(session_id)
        .ok()
        .flatten()
        .and_then(|watch| u64::try_from(watch.pr_number).ok());
    let checkout = PathBuf::from(&session.worktree_path);
    // Never inside the live worktree: an export there would show as untracked.
    let scratch = broker
        .session_scratch_dir(session_id)
        .unwrap_or_else(|| broker.main_root().join(".aethyme/run/proof-scratch"));
    Ok(SessionFacts {
        base: session.diff_base.clone(),
        checkout,
        pr,
        scratch,
    })
}

fn main_root(cwd: &Path) -> Result<PathBuf, UsageError> {
    crate::GitRepo::discover(cwd)
        .and_then(|repo| repo.main_root())
        .map_err(|error| UsageError::Message(format!("not inside a Git checkout: {error}")))
}

fn print<T: serde::Serialize>(
    json: bool,
    value: &T,
    human: impl FnOnce() -> String,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(value)?);
    } else {
        out!("{}", human());
    }
    Ok(())
}

fn request(parsed: &Parsed, main_root: &Path, cwd: &Path) -> Result<ProofRequest, UsageError> {
    let facts = parsed.session.map(session_facts).transpose()?;
    let checkout = facts
        .as_ref()
        .map_or_else(|| cwd.to_path_buf(), |facts| facts.checkout.clone());
    Ok(ProofRequest {
        main_root: main_root.to_path_buf(),
        session_id: parsed.session,
        pr: facts.as_ref().and_then(|facts| facts.pr),
        session_base: facts.as_ref().and_then(|facts| facts.base.clone()),
        base: parsed.base.clone(),
        head: parsed.head.clone().unwrap_or_else(|| "HEAD".into()),
        scratch: facts.map_or_else(
            || main_root.join(".aethyme/run/proof-scratch"),
            |facts| facts.scratch,
        ),
        checkout,
    })
}

fn metric_details(
    plan: Option<&proof_lane::ProofPlan>,
    rows: &[proof_lane::LedgerRow],
    swept_run_dirs: u64,
) {
    let mut outcomes = std::collections::BTreeMap::<&str, u64>::new();
    for row in rows {
        *outcomes.entry(row.outcome.as_str()).or_default() += 1;
    }
    super::telemetry::set_command_metric_details(serde_json::json!({
        "targets": plan.map_or(0, |plan| plan.targets.len()),
        "skipped_by_reason": plan.map(proof_lane::ProofPlan::skipped_by_reason).unwrap_or_default(),
        "outcomes": outcomes,
        "tokens_in": rows.iter().map(|row| row.tokens.input).sum::<u64>(),
        "tokens_out": rows.iter().map(|row| row.tokens.output).sum::<u64>(),
        "compiles": rows.iter().map(|row| row.compiles).sum::<u64>(),
        "swept_run_dirs": swept_run_dirs,
    }));
}

fn window_days(parsed: &Parsed, default: u32) -> Result<u32, UsageError> {
    match parsed.window.as_deref() {
        None => Ok(default),
        Some(value) => value
            .strip_suffix('d')
            .and_then(|days| days.parse::<u32>().ok())
            .filter(|days| (1..=365).contains(days))
            .ok_or_else(|| {
                UsageError::Message("--window must be a whole number of days such as 14d".into())
            }),
    }
}

pub(super) fn run_proof(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message(
                "proof requires an action: plan, run, check, status or stats".into(),
            )
        })?;
    if parsed.positional.len() > 1 {
        return Err(UsageError::Message(format!(
            "proof {action} takes no positional arguments"
        )));
    }
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let main_root = main_root(&cwd)?;
    let config = ProofConfig::load(&main_root).map_err(UsageError::Message)?;
    match action {
        "plan" => {
            let plan = if config.enabled {
                proof_lane::plan(
                    &config,
                    &request(&parsed, &main_root, &cwd)?,
                    crate::clock::epoch_ms(),
                )
            } else {
                proof_lane::plan(&config, &request_disabled(&main_root), 0)
            };
            metric_details(Some(&plan), &[], 0);
            print(parsed.json, &plan, || render_plan(&plan))
        }
        "run" => {
            let Some(session_id) = parsed.session else {
                return Err(UsageError::Message(
                    "proof run requires --session <id>".into(),
                ));
            };
            if !config.enabled {
                let report =
                    proof_lane::run(&config, &request_disabled(&main_root), parsed.dry_run);
                return print(parsed.json, &report, || {
                    "Proof lane is disabled ([proof] enabled = false).".into()
                });
            }
            if parsed.detach {
                let spawned =
                    proof_lane::spawn_detached(&main_root, session_id, parsed.head.as_deref());
                let value = match &spawned {
                    Ok(()) => serde_json::json!({"status": "spawned"}),
                    Err(reason) => serde_json::json!({"status": "skipped", "reason": reason}),
                };
                return print(parsed.json, &value, || match spawned {
                    Ok(()) => format!(
                        "Proof run started in the background; log: .aethyme/logs/proof-run-s{session_id}.log"
                    ),
                    Err(reason) => format!("Proof run not started: {reason}"),
                });
            }
            let report = proof_lane::run(
                &config,
                &request(&parsed, &main_root, &cwd)?,
                parsed.dry_run,
            );
            metric_details(report.plan.as_ref(), &report.rows, report.swept_run_dirs);
            print(parsed.json, &report, || render_run(&report))
        }
        "check" => {
            let report = proof_lane::check(
                &config,
                &main_root,
                &cwd,
                parsed.head.as_deref().unwrap_or("HEAD"),
            );
            print(parsed.json, &report, || render_check(&report))?;
            if report.passed {
                Ok(())
            } else {
                Err(UsageError::SilentExit(crate::exit_status::FAILED))
            }
        }
        "status" => {
            let checkout = match parsed.session {
                Some(id) if config.enabled => session_facts(id)?.checkout,
                _ => cwd.clone(),
            };
            let head = parsed.head.as_deref().unwrap_or("HEAD");
            let report = proof_lane::status(&config, &main_root, &checkout, head, parsed.session);
            print(parsed.json, &report, || render_status(&report))
        }
        "stats" => {
            let days = window_days(&parsed, config.kill.window_days)?;
            let rows = if config.enabled {
                proof_lane::load_ledger(&main_root)
            } else {
                Vec::new()
            };
            let report = proof_lane::stats(&rows, &config.kill, days, crate::clock::epoch_ms());
            print(parsed.json, &report, || {
                format!(
                    "Proof lane, last {days} day(s): {} run(s), {} confirmed bug(s), {} tokens in / {} out.\nKill verdict: {:?} ({}).",
                    report.targets,
                    report.confirmed_bugs,
                    report.tokens_in,
                    report.tokens_out,
                    report.verdict,
                    report.reasons.join("; ")
                )
            })
        }
        other => Err(UsageError::Message(format!(
            "unknown proof action {other:?} — expected plan, run, check, status or stats"
        ))),
    }
}

fn request_disabled(main_root: &Path) -> ProofRequest {
    ProofRequest {
        main_root: main_root.to_path_buf(),
        checkout: main_root.to_path_buf(),
        session_id: None,
        pr: None,
        session_base: None,
        base: None,
        head: String::new(),
        scratch: main_root.to_path_buf(),
    }
}

fn render_plan(plan: &proof_lane::ProofPlan) -> String {
    if !plan.enabled {
        return "Proof lane is disabled ([proof] enabled = false).".into();
    }
    let mut text = format!(
        "Proof plan: {} target(s), {} skipped (changed symbols: {}).",
        plan.targets.len(),
        plan.skipped.len(),
        plan.changed_symbols_status
    );
    for target in &plan.targets {
        text.push_str(&format!(
            "\n  target {}:{}-{} {}",
            target.path,
            target.start_line,
            target.end_line,
            target
                .symbol_identity
                .as_deref()
                .unwrap_or(&target.node_ref)
        ));
    }
    for (reason, count) in plan.skipped_by_reason() {
        text.push_str(&format!("\n  skipped {reason}: {count}"));
    }
    text
}

fn render_run(report: &proof_lane::ProofRunReport) -> String {
    let mut text = format!("Proof run: {}.", report.status);
    for row in &report.rows {
        text.push_str(&format!(
            "\n  {} {} {}{}",
            row.outcome.as_str(),
            row.path,
            row.symbol_identity.as_deref().unwrap_or(&row.node_ref),
            if row.replayed { " (replayed)" } else { "" }
        ));
    }
    if let Some(error) = &report.error {
        text.push_str(&format!("\n  error: {error}"));
    }
    text
}

fn render_check(report: &proof_lane::ProofCheckReport) -> String {
    let mut text = format!(
        "Proof check {}: {}.",
        if report.passed { "passed" } else { "FAILED" },
        report.explanation
    );
    for row in &report.blocking {
        text.push_str(&format!(
            "\n  {}:{}-{} {} refuted and replayed; report: {}",
            row.path,
            row.head_start_line,
            row.head_end_line,
            row.symbol_identity.as_deref().unwrap_or(&row.node_ref),
            row.report_path.as_deref().unwrap_or("(none)")
        ));
    }
    text
}

fn render_status(report: &proof_lane::ProofStatusReport) -> String {
    if !report.enabled {
        return "Proof lane is disabled ([proof] enabled = false).".into();
    }
    let mut text = format!(
        "Proof status: {} symbol(s), {} blocking refutation(s); today {} run(s) of {}, {} tokens of {}.",
        report.symbols.len(),
        report.blocking.len(),
        report.usage.runs_today,
        report.budget.max_runs_per_day,
        report.usage.tokens_today,
        report.budget.max_tokens_per_day
    );
    for symbol in &report.symbols {
        text.push_str(&format!(
            "\n  {} {} {} ({})",
            symbol.outcome.as_str(),
            symbol.path,
            symbol
                .symbol_identity
                .as_deref()
                .unwrap_or(&symbol.node_ref),
            symbol.freshness
        ));
    }
    text
}
