//! Substring tests used to shape a response.

use super::*;

/// Build the `output_adapters.task_localization_json` structure that
/// downstream consumers (skills, eval scoring, agent post-processing)
/// read instead of poking through the heterogeneous `answer[]` list.
///
/// Filtering rules mirror Python at `cli.py:2088-2118`:
///   - candidate_files  → kinds {symbol_search_file, source_text_file,
///     call_site_file, filesystem_file, anchor, in_scope_file} that have
///     a `path`.
///   - candidate_symbols → kinds {symbol_search, in_scope_symbol} OR
///     items whose evidence carries `anchor_kind == "symbol"`.
///   - navigation_hints → empty when `detail == compact`; otherwise
///     echoes the response's nav_hints.
pub(in crate::explore) fn build_output_adapters(
    answers: &[AnswerItem],
    nav_hints: &[AnswerItem],
    next_actions: &[String],
    verification_steps: &[serde_json::Value],
    detail: Detail,
) -> serde_json::Value {
    let candidate_files: Vec<&AnswerItem> = answers
        .iter()
        .filter(|item| item.path.is_some())
        .filter(|item| {
            matches!(
                item.kind.as_str(),
                "symbol_search_file"
                    | "source_text_file"
                    | "call_site_file"
                    | "filesystem_file"
                    | "anchor"
                    | "in_scope_file"
            )
        })
        .collect();
    let candidate_symbols: Vec<&AnswerItem> = answers
        .iter()
        .filter(|item| {
            matches!(item.kind.as_str(), "symbol_search" | "in_scope_symbol")
                || item.evidence.get("anchor_kind").and_then(|v| v.as_str()) == Some("symbol")
        })
        .collect();
    let navigation_hints_field: Vec<&AnswerItem> = match detail {
        Detail::Compact => Vec::new(),
        _ => nav_hints.iter().collect(),
    };
    serde_json::json!({
        "task_localization_json": {
            "candidate_files": candidate_files,
            "candidate_symbols": candidate_symbols,
            "next_actions": next_actions,
            "verification_steps": verification_steps,
            "navigation_hints": navigation_hints_field,
        }
    })
}
