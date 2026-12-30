//! Shared command-line front end for `explore`.
//!
//! Both binaries expose `explore` — `aethyme-engine-cli` (the engine's
//! operational binary) and the top-level `aethyme` router — and both must
//! parse the same flags and produce the same answer-json. This module owns
//! that parsing and dispatch so the two front ends cannot drift; the
//! binaries translate [`ExploreCliOutcome`] into their own exit-code
//! contracts. Explore is a ranked text search over the working tree: it does
//! not read the symbol graph store unless `--use-graph` asks for that
//! experimental path (measured worse on 4 of 4 requests and about 10x
//! slower, `docs/architecture/main-graph.md`). It never needs the engine
//! daemon.

mod flags;
mod output;
mod usage_boundary;

use std::path::PathBuf;

use flags::{has_flag, has_flag_value, read_option, read_options};
use output::{emit, print_graph_unavailable};
use usage_boundary::run_usage_boundary;

use crate::explore;
use crate::source_staleness::Probe;

/// Status and reason the default text-search answer reports in place of a
/// graph store state (`observability.graph_store`).
const TEXT_SEARCH_STATUS: &str = "not_used";
const TEXT_SEARCH_REASON: &str = "explore ranks source text and does not read the symbol graph; pass --use-graph for the experimental graph path";

/// Result of one explore CLI invocation. No process exits happen inside
/// this module — the caller owns exit codes and fallback policy.
pub enum ExploreCliOutcome {
    /// Answer printed to stdout.
    Done,
    /// Caller error (bad flags / bad params) — exit-2 semantics.
    BadUsage(String),
    /// Execution failure — exit-1 semantics.
    Failed(String),
}

/// Output formats `explore` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// The `aethyme-explore-v1` document. The default and the machine
    /// surface: cross-process consumers and the eval runner parse it.
    AnswerJson,
    /// A text summary plus the top verified source spans, for an agent to
    /// read in one call (see [`crate::explore_brief`]).
    Brief,
}

fn parse_format(args: &[String]) -> Result<Format, String> {
    match read_option(args, "--format").as_deref() {
        Err(_) | Ok("answer-json") => Ok(Format::AnswerJson),
        Ok("brief") => Ok(Format::Brief),
        Ok(other) => Err(format!(
            "explore: unknown --format {other:?}; expected answer-json or brief"
        )),
    }
}

/// `--repo`, defaulting to the current directory. The default is what lets
/// the guidance prescribe one short command from inside a checkout.
fn read_repo(args: &[String]) -> String {
    read_option(args, "--repo").unwrap_or_else(|_| ".".to_string())
}

pub fn run(args: &[String]) -> ExploreCliOutcome {
    let repo_str = read_repo(args);
    let request = match read_option(args, "--request") {
        Ok(v) => v,
        Err(e) => return ExploreCliOutcome::BadUsage(e),
    };
    let format = match parse_format(args) {
        Ok(format) => format,
        Err(message) => return ExploreCliOutcome::BadUsage(message),
    };
    let detail = read_option(args, "--detail").unwrap_or_else(|_| "compact".to_string());
    let detail_enum = match detail.as_str() {
        "compact" => explore::Detail::Compact,
        "standard" => explore::Detail::Standard,
        "full" => explore::Detail::Full,
        other => {
            return ExploreCliOutcome::BadUsage(format!("explore: unknown --detail {other:?}"));
        }
    };

    if has_flag(args, "--knowledge") {
        let Ok(op) = read_option(args, "--knowledge") else {
            return ExploreCliOutcome::BadUsage("missing knowledge operation".into());
        };
        let native = std::env::var("AETHYME_KNOWLEDGE_K4_NATIVE").as_deref() == Ok("1");
        let limit = read_option(args, "--max-answer-items")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(5);
        if op == "search-batch" {
            return match explore::knowledge::search_batch(
                std::path::Path::new(&repo_str),
                &request,
                limit,
                native,
            ) {
                Ok(reply) => {
                    if format == Format::Brief && matches!(op.as_str(), "search" | "search-batch") {
                        println!("{}", explore::knowledge::brief_search(&reply));
                    } else {
                        println!("{reply}");
                    }
                    ExploreCliOutcome::Done
                }
                Err(error) => ExploreCliOutcome::Failed(error),
            };
        }
        return match explore::knowledge::run(
            std::path::Path::new(&repo_str),
            &request,
            &op,
            limit,
            native,
        ) {
            Ok(reply) => {
                if format == Format::Brief && matches!(op.as_str(), "search" | "search-batch") {
                    println!("{}", explore::knowledge::brief_search(&reply));
                } else {
                    println!("{reply}");
                }
                ExploreCliOutcome::Done
            }
            Err(error) => ExploreCliOutcome::Failed(error),
        };
    }
    let max_answer_items: usize = read_option(args, "--max-answer-items")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);
    // --depth N (0..=3) selects a rung on the progressive-disclosure
    // ladder defined in `DISCLOSURE_LEVELS`. Overrides --detail and
    // --max-answer-items when set: the depth table is the budget,
    // not the per-knob defaults. When --depth is omitted, behavior is
    // pre-2026-05-09 (legacy detail-based path).
    let depth: Option<u8> = match read_option(args, "--depth") {
        Ok(s) => match s.parse::<u8>() {
            Ok(n) if (n as usize) < explore::DISCLOSURE_LEVELS.len() => Some(n),
            Ok(n) => {
                return ExploreCliOutcome::BadUsage(format!(
                    "explore: --depth {n} out of range (0..={})",
                    explore::DISCLOSURE_LEVELS.len() - 1,
                ));
            }
            Err(e) => {
                return ExploreCliOutcome::BadUsage(format!("explore: --depth must be 0..=3: {e}"));
            }
        },
        // The brief is the one-call discovery surface, so it starts on the
        // discovery rung unless the caller chose a budget.
        Err(_) if format == Format::Brief && !has_flag_value(args, "--detail") => Some(0),
        Err(_) => None,
    };
    // The brief reports readiness, which lives in the observability block.
    let show_observability = has_flag(args, "--show-observability") || format == Format::Brief;

    // --intent picks the orchestration shape. The default when no
    // --intent is passed is `auto`: scan the first ~10 tokens of the
    // request for change-verbs and pick behavior_localization when
    // we see one, else task_localization.
    let intent_str = read_option(args, "--intent").unwrap_or_else(|_| "auto".to_string());
    let (intent, intent_source) = match intent_str.as_str() {
        "task_localization_query" | "default" => (
            explore::Intent::TaskLocalization,
            explore::IntentSource::Explicit,
        ),
        "behavior_localization_query" | "behavior" => (
            explore::Intent::BehaviorLocalization,
            explore::IntentSource::Explicit,
        ),
        "auto" | "" => (
            explore::Intent::auto_select(&request),
            explore::IntentSource::Auto,
        ),
        "usage_boundary_query" => {
            // Different orchestrator: hybrid redb seed discovery plus
            // source-text evidence scanning.
            return run_usage_boundary(args, &repo_str, &request, format);
        }
        other => {
            return ExploreCliOutcome::BadUsage(format!("explore: unknown --intent {other:?}"));
        }
    };

    let mut params = explore::ExploreParams {
        max_answer_items,
        detail: detail_enum,
        depth,
        show_observability,
        ..explore::ExploreParams::default()
    };
    // When --depth is set, the disclosure-level table overrides the
    // per-knob defaults. Apply AFTER struct construction so the
    // table values land on the right fields without callers having
    // to remember the order.
    params.apply_disclosure_level();

    let repo = PathBuf::from(&repo_str);
    if !repo.is_dir() {
        return ExploreCliOutcome::BadUsage(format!("--repo path is not a directory: {repo_str}"));
    }

    let words = read_options(args, "--words").join(" ");
    let probe = Probe::start(&repo);
    if !has_flag(args, "--use-graph") {
        return print_graph_unavailable(
            probe,
            (&request, &words),
            (intent.as_str(), intent_source.as_str()),
            (TEXT_SEARCH_STATUS, TEXT_SEARCH_REASON.to_string()),
            detail_enum,
            show_observability,
            format,
        );
    }

    let graph_query = crate::phase_spans::span("explore_graph_query");
    let outcome = explore::explore_with_intent(&repo, &request, intent, intent_source, &params);
    drop(graph_query);
    match outcome {
        Ok(response) => emit(probe, format, &request, &response),
        Err(explore::ExploreError::GraphUnavailable { status, reason }) => print_graph_unavailable(
            probe,
            (&request, &words),
            (intent.as_str(), intent_source.as_str()),
            (status, reason),
            detail_enum,
            show_observability,
            format,
        ),
        Err(other) => ExploreCliOutcome::Failed(format!("explore: {other}")),
    }
}
