//! The `usage_boundary_query` intent.

use std::path::PathBuf;

use super::flags::{has_flag, read_option, read_options};
use super::output::{emit, print_graph_unavailable};
use super::{ExploreCliOutcome, Format};
use crate::explore;
use crate::source_staleness::Probe;

/// Run the `usage_boundary_query` intent path. This remains hybrid: redb
/// chooses candidates and source text supplies evidence.
pub(super) fn run_usage_boundary(
    args: &[String],
    repo_str: &str,
    request: &str,
    format: Format,
) -> ExploreCliOutcome {
    let scope = match read_option(args, "--scope") {
        Ok(v) => v,
        Err(_) => {
            return ExploreCliOutcome::BadUsage(
                "usage_boundary_query requires --scope <repo-relative-path>".to_string(),
            );
        }
    };
    let search_roots: Vec<String> = read_options(args, "--search-root");
    let include_methods = !has_flag(args, "--no-methods");
    let budget_ms: u64 = read_option(args, "--budget-ms")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(10_000);
    let max_evidence: usize = read_option(args, "--max-evidence-per-symbol")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);
    let max_answer_items: usize = read_option(args, "--max-answer-items")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(25);

    let params = explore::UsageBoundaryParams {
        scope,
        search_roots,
        include_methods,
        budget_ms,
        max_evidence_per_symbol: max_evidence,
        max_answer_items,
    };

    let repo = PathBuf::from(repo_str);
    if !repo.is_dir() {
        return ExploreCliOutcome::BadUsage(format!("--repo path is not a directory: {repo_str}"));
    }

    let probe = Probe::start(&repo);
    match explore::explore_usage_boundary(&repo, request, &params) {
        Ok(response) => emit(probe, format, request, &response),
        Err(explore::ExploreError::BadParams(msg)) => {
            ExploreCliOutcome::BadUsage(format!("explore (usage_boundary_query): {msg}"))
        }
        Err(explore::ExploreError::GraphUnavailable { status, reason }) => {
            let detail = match read_option(args, "--detail").as_deref() {
                Ok("full") => explore::Detail::Full,
                Ok("standard") => explore::Detail::Standard,
                _ => explore::Detail::Compact,
            };
            print_graph_unavailable(
                probe,
                (request, ""),
                ("usage_boundary_query", "explicit"),
                (status, reason),
                detail,
                has_flag(args, "--show-observability") || format == Format::Brief,
                format,
            )
        }
        Err(err) => ExploreCliOutcome::Failed(format!("explore (usage_boundary_query): {err}")),
    }
}
