//! `aethyme broker advanced proof plan|run|check|status|stats`: argument
//! handling, rendering and command-metric details for [`crate::proof_lane`].
//! A disabled lane answers from the config alone: no broker open, no ledger.

use super::proof_check::run_check;
use super::proof_comment::{post, run_comment};
use super::proof_input::{main_root, request, request_disabled, session_facts};
use super::proof_project::run_project;
use super::proof_render::{render_plan, render_run, render_status};
use super::*;
use crate::proof_lane::{self, ProofConfig};

pub(super) fn print<T: serde::Serialize>(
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

fn metric_details(
    plan: Option<&proof_lane::ProofPlan>,
    rows: &[proof_lane::LedgerRow],
    swept_run_dirs: u64,
    pending: (bool, u32),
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
        "pending_recorded": pending.0,
        "pending_claimed": pending.1,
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
                "proof requires an action: plan, run, check, status, stats, comment or project"
                    .into(),
            )
        })?;
    if parsed.positional.len() > 1 && action != "project" {
        return Err(UsageError::Message(format!(
            "proof {action} takes no positional arguments"
        )));
    }
    if action == "check" {
        return run_check(&parsed);
    }
    if action == "comment" {
        return run_comment(&parsed);
    }
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let main_root = main_root(&cwd)?;
    let config = ProofConfig::load(&main_root).map_err(UsageError::Message)?;
    if action == "project" {
        return run_project(&parsed, &config, &main_root, &cwd);
    }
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
            metric_details(Some(&plan), &[], 0, (false, 0));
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
            metric_details(
                report.plan.as_ref(),
                &report.rows,
                report.swept_run_dirs,
                (report.pending_recorded, report.pending_claimed),
            );
            print(parsed.json, &report, || render_run(&report))?;
            if config.comment_on_pr && !parsed.dry_run && report.status == "completed" {
                crate::warn_unrecorded(
                    "post the proof lane comment",
                    post(&config, &main_root, session_id, None).map_err(|error| match error {
                        UsageError::Message(message) | UsageError::Exit { message, .. } => message,
                        UsageError::Help | UsageError::SilentExit(_) => "refused".to_string(),
                    }),
                );
            }
            Ok(())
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
            let lane = parsed.lane.as_deref().unwrap_or("breeze");
            let (enabled, kill) = match lane {
                "breeze" => (config.enabled, &config.kill),
                "flight" => (config.flight.enabled, &config.flight.kill),
                "cert" => (config.cert.enabled, &config.cert.kill),
                other => {
                    return Err(UsageError::Message(format!(
                        "--lane must be breeze, flight or cert, not {other:?}"
                    )));
                }
            };
            let days = window_days(&parsed, kill.window_days)?;
            let rows = if enabled {
                proof_lane::load_ledger(&main_root)
            } else {
                Vec::new()
            };
            let report =
                proof_lane::stats_for_lane(&rows, lane, kill, days, crate::clock::epoch_ms());
            print(parsed.json, &report, || {
                format!(
                    "Proof {lane} lane, last {days} day(s): {} run(s), {} confirmed bug(s), {} tokens in / {} out.\nKill verdict: {:?} ({}).",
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
            "unknown proof action {other:?} — expected plan, run, check, status, stats, comment or project"
        ))),
    }
}
