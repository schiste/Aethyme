//! Substring tests used to shape a response.

use super::*;

/// Tailor the verification steps to the evidence we actually produced.
///
/// Mirrors the philosophy of Python's
/// `_task_localization_verification_steps`: the steps an agent should
/// take depend on what we found and how confident we are. Generic
/// "verify before acting" is honest but unhelpful; pointing at a
/// specific line ref or symbol gives the agent a concrete thing to do.
///
/// Step priority (we emit at most 4):
///   1. If text evidence with line_refs → read the cited line(s)
///   2. If symbol evidence → grep callers/dispatch sites of the symbol
///   3. If failed/no answers → suggest broadening the request or increasing
///      native detail for richer evidence
///   4. Generic "open top answer and confirm" as a final fallback
pub(in crate::explore) fn build_verification_steps(
    answers: &[AnswerItem],
    nav_hints: &[AnswerItem],
    trust_policy: &TrustPolicy,
    text_items: &[AnswerItem],
) -> Vec<serde_json::Value> {
    let mut steps: Vec<serde_json::Value> = Vec::new();

    // Step 1: cite a specific line ref the agent can read.
    if let Some(top_text) = text_items.first()
        && let Some(line_refs) = top_text
            .evidence
            .get("line_refs")
            .and_then(|v| v.as_array())
        && let Some(first_ref) = line_refs.first()
    {
        let line = first_ref.get("line").and_then(|v| v.as_u64()).unwrap_or(0);
        let path = top_text.path.as_deref().unwrap_or("(unknown)");
        steps.push(serde_json::json!({
            "step": format!(
                "Read {}:{} and confirm the matched terms appear in \
                 executable code (not a comment or stringified \
                 translation).",
                path, line
            ),
            "rationale": "Source-text evidence is line-level; verifying \
                          the line context takes one Read tool call.",
        }));
    }

    // Step 2: when symbol-search anchored a file (different from text
    // top), suggest checking the symbol's call sites.
    let symbol_file = answers
        .iter()
        .find(|a| a.evidence.get("also_symbol_search").is_some())
        .or_else(|| answers.iter().find(|a| a.kind == "symbol_search_file"))
        .or_else(|| nav_hints.iter().find(|h| h.kind == "anchor_symbol"));
    if let Some(item) = symbol_file {
        let path = item.path.as_deref().unwrap_or(item.target.as_str());
        let matched: Option<Vec<String>> = item
            .evidence
            .get("matched_queries")
            .or_else(|| {
                item.evidence
                    .get("also_symbol_search")
                    .and_then(|value| value.get("matched_queries"))
            })
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t.as_str().map(String::from))
                    .collect()
            });
        let term_hint = match matched {
            Some(t) if !t.is_empty() => format!(" (matched {})", t.join(", ")),
            _ => String::new(),
        };
        steps.push(serde_json::json!({
            "step": format!(
                "Search the codebase for callers of the symbol(s) Aethyme \
                 found in {}{}; the call sites confirm whether this file is \
                 the entry point or just one of many implementations.",
                path, term_hint
            ),
            "rationale": "Symbol-name matches show definition; callers show \
                          actual usage and surface dispatch.",
        }));
    }

    // Step 3: degraded/failed → suggest rerun.
    if trust_policy.trust_policy == "failed" || trust_policy.trust_policy == "needs_verification" {
        if answers.is_empty() && nav_hints.is_empty() {
            steps.push(serde_json::json!({
                "step": "Broaden the request: include domain terms (entity \
                         names, file types) or rerun with `--detail standard` \
                         for wider symbol/text coverage.",
                "rationale": "No candidates surfaced — the request may not \
                              tokenize into useful query terms.",
            }));
        } else if trust_policy.trust_policy == "needs_verification" {
            steps.push(serde_json::json!({
                "step": "If the task requires high confidence, rerun with \
                         `--detail standard`; use `--detail full \
                         --show-observability` only when the wider native \
                         evidence still needs diagnosis.",
                "rationale": "The compact native path prioritizes bounded \
                              output; higher native detail levels expose \
                              wider evidence and diagnostics.",
            }));
        }
    }

    // Final fallback if we somehow produced nothing actionable above.
    if steps.is_empty() {
        steps.push(serde_json::json!({
            "step": "Open the top answer[] item and confirm it matches the \
                     task before relying on it.",
            "rationale": "Graph navigation found this candidate; verifying \
                          that the file genuinely handles the task is fast.",
        }));
    }

    // Cap at 4: longer lists are noise; the first 1-2 are typically the
    // strongest moves an agent can take.
    steps.truncate(4);
    steps
}
