//! `aethyme broker advanced main-graph build|status`: argument handling and
//! rendering for [`crate::main_graph`].

use super::*;
use crate::main_graph::{self, BuildRequest, Outcome};

pub(super) fn run_main_graph(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message("main-graph requires an action: build or status".into())
        })?;
    if parsed.positional.len() > 1 {
        return Err(UsageError::Message(format!(
            "main-graph {action} takes no positional arguments"
        )));
    }
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    match action {
        "build" => {
            let report = main_graph::build(
                &cwd,
                BuildRequest {
                    force: parsed.force,
                    full: parsed.full,
                },
            )
            .map_err(UsageError::Message)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!("{}", render_build(&report));
            }
            match report.outcome {
                Outcome::Failed => Err(UsageError::SilentExit(crate::exit_status::FAILED)),
                _ => Ok(()),
            }
        }
        "status" => {
            let report = main_graph::status(&cwd).map_err(UsageError::Message)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else if let (Some(label), Some(meta)) = (&report.label, &report.meta) {
                out!("Main import map: {label}");
                out!(
                    "  {} files ({} parsed), {} edges, {} unresolved local references; {}",
                    meta.files,
                    meta.parsed_files,
                    meta.edges,
                    meta.unresolved_local,
                    if meta.incremental {
                        "built incrementally"
                    } else {
                        "built in full"
                    }
                );
                out!("  Next build: {:?}", report.decision);
                if let Some(error) = &report.state.last_error {
                    out!(
                        "  Last build failed ({} in a row): {error}",
                        report.state.failures
                    );
                }
            } else {
                out!(
                    "Main import map: not built yet (next build: {:?}). Root: {}",
                    report.decision,
                    report.graph_root.display()
                );
            }
            Ok(())
        }
        other => Err(UsageError::Message(format!(
            "unknown main-graph action {other:?} — expected build or status"
        ))),
    }
}

fn render_build(report: &main_graph::BuildReport) -> String {
    match report.outcome {
        Outcome::Built => format!(
            "Built main import map at {} ({}): {} files, {} parsed ({} re-read), {} edges, {} unresolved local; {} ms.",
            report.commit.as_deref().map_or("?", |commit| &commit[..12.min(commit.len())]),
            if report.incremental {
                "incremental".to_string()
            } else {
                match &report.full_reason {
                    Some(reason) => format!("full: {reason}"),
                    None => "full".to_string(),
                }
            },
            report.files,
            report.parsed_files,
            report.files_reparsed,
            report.edges,
            report.unresolved_local,
            report.elapsed_ms,
        ),
        Outcome::UpToDate => "Main import map is up to date.".into(),
        Outcome::Throttled => {
            "Main import map is behind but was built recently; the next build is due in under ten minutes (--force builds now).".into()
        }
        Outcome::Backoff => "Main import map build is backing off after a failure (--force retries now).".into(),
        Outcome::Busy => "Another builder holds the main import map lane.".into(),
        Outcome::NoTrackingRef => "The repository has no fetched default branch to build from.".into(),
        Outcome::SkippedCapacity => format!(
            "Skipped: {}. The next PR-watch tick plans again.",
            report.reason.as_deref().unwrap_or("no host build capacity")
        ),
        Outcome::Failed => format!(
            "Main import map build failed: {}. The last good build keeps serving.",
            report.reason.as_deref().unwrap_or("unknown error")
        ),
    }
}
