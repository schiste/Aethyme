//! Filling the answer slots from each evidence source, in priority order.

use super::*;

/// Merges the evidence sources into at most `max_answer_items` answers.
pub(super) fn merge_answer_items(
    params: &ExploreParams,
    symbol_items: &[AnswerItem],
    text_items: &[AnswerItem],
    callsite_items: &[AnswerItem],
    anchor_items: &[AnswerItem],
    in_scope_files: &[String],
) -> Vec<AnswerItem> {
    let mut answers: Vec<AnswerItem> = Vec::new();
    // Slot budgeting: if symbol search has multi-query hits, reserve up
    // to 2 slots so they always land in `answer[]` even when text
    // matches are plentiful. Without this, a query like "find suppliers
    // grader scoring logic" gets 5 weak text matches and zero symbol
    // matches in the response — even when the most relevant file
    // (suppliers_grader.py) was found by symbol search.
    //
    // The reservation is conservative: only ≥2 slots, only when symbol
    // has multi-query hits. Single-query symbol matches stay weakly
    // ranked.
    let multi_query_symbol_count = symbol_items
        .iter()
        .filter(|item| {
            item.evidence
                .get("matched_queries")
                .and_then(|v| v.as_array())
                .map(|arr| arr.len() >= 2)
                .unwrap_or(false)
        })
        .count();
    let symbol_reserved = multi_query_symbol_count.min(2);
    let text_budget = params.max_answer_items.saturating_sub(symbol_reserved);

    for item in text_items.iter().take(text_budget.max(1)) {
        if answers.len() >= text_budget {
            break;
        }
        if answers
            .iter()
            .any(|a| a.path.as_deref() == item.path.as_deref())
        {
            continue;
        }
        answers.push(item.clone());
    }

    for item in symbol_items {
        if let Some(existing) = answers
            .iter_mut()
            .find(|a| a.path.as_deref() == item.path.as_deref())
        {
            merge_symbol_search_evidence(existing, item);
            continue;
        }
        if answers.len() >= params.max_answer_items {
            break;
        }
        if answers
            .iter()
            .any(|a| a.path.as_deref() == item.path.as_deref())
        {
            continue;
        }
        answers.push(item.clone());
    }

    // Callsite evidence: files that CALL one of our candidate symbols.
    // Ranks just after symbol_search_file because "this file calls X"
    // is behavioural evidence (similar strength to "this file's
    // source-text contains X's name"). Multi-symbol callsites
    // (rank ≥0.86 confidence) often surface dispatch hubs the agent
    // cares about more than the symbol's home file.
    for item in callsite_items {
        // Always allow merging into an existing answer (no new slot
        // consumed); only the push-new branch checks the cap.
        if let Some(existing) = answers
            .iter_mut()
            .find(|a| a.path.as_deref() == item.path.as_deref())
        {
            // Pull symbols list from the callsite item's evidence and
            // attach it to the existing item under `also_callsite_for`.
            // Bump confidence by a small amount (capped at 0.9) since
            // multiple corroborating sources increase trust.
            if let Some(syms) = item.evidence.get("symbols").cloned()
                && let Some(obj) = existing.evidence.as_object_mut()
            {
                obj.insert("also_callsite_for".to_string(), syms);
                obj.insert(
                    "callsite_hit_count".to_string(),
                    item.evidence
                        .get("hit_count")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                );
            }
            existing.confidence = ((existing.confidence + 0.05).min(0.9) * 100.0).round() / 100.0;
            continue;
        }
        if answers.len() >= params.max_answer_items {
            continue;
        }
        answers.push(item.clone());
    }

    // Backfill text again now that symbol items have landed — the
    // budget cap above held remaining text out; if there's room left
    // (no symbol items, or symbol items dedup'd against text), let
    // text fill the rest.
    for item in text_items {
        if answers.len() >= params.max_answer_items {
            break;
        }
        if answers
            .iter()
            .any(|a| a.path.as_deref() == item.path.as_deref())
        {
            continue;
        }
        answers.push(item.clone());
    }

    for item in anchor_items {
        if answers.len() >= params.max_answer_items {
            break;
        }
        if answers
            .iter()
            .any(|a| a.path.as_deref() == item.path.as_deref())
        {
            continue;
        }
        answers.push(item.clone());
    }

    for file in in_scope_files {
        if answers.len() >= params.max_answer_items {
            break;
        }
        if answers
            .iter()
            .any(|a| a.path.as_deref() == Some(file.as_str()))
        {
            continue;
        }
        answers.push(AnswerItem {
            kind: "in_scope_file".into(),
            target: file.clone(),
            path: Some(file.clone()),
            status: "candidate".into(),
            confidence: 0.7,
            reason: "Within graph-derived scope for this task".into(),
            role: "candidate".into(),
            evidence: serde_json::json!({
                "source": "task-localize.scope",
            }),
        });
    }
    answers
}
