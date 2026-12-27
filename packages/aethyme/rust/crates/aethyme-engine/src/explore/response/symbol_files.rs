//! Substring tests used to shape a response.

use super::*;

/// Group symbol-search hits by file, rank by query coverage + cumulative
/// score, emit AnswerItems with `kind = "symbol_search_file"`. Mirrors
/// `_task_localization_symbol_file_items` in the Python orchestrator so
/// downstream consumers see the same shape.
///
/// Confidence scoring:
///   - 2+ distinct queries matched in this file → 0.88 (multi-term match)
///   - 1 query matched                          → 0.76
///
/// These are the same numbers Python uses; preserving them keeps the
/// trust-policy heuristics consistent across implementations.
pub(in crate::explore) fn build_symbol_file_items(
    symbol_matches: &SymbolBatchResults,
    cap: usize,
) -> Vec<AnswerItem> {
    use std::collections::BTreeMap;
    use std::collections::BTreeSet;

    #[derive(Default)]
    struct PerFile {
        queries: BTreeSet<String>,
        symbols: Vec<serde_json::Value>,
        score: i64,
    }

    let mut by_file: BTreeMap<String, PerFile> = BTreeMap::new();
    // Iterate queries in original order so the most relevant query
    // dominates `symbols[0]` for a given file.
    for query in &symbol_matches.query_order {
        let Some(hits) = symbol_matches.by_query.get(query) else {
            continue;
        };
        for hit in hits {
            if hit.file.trim().is_empty() {
                continue;
            }
            let entry = by_file.entry(hit.file.clone()).or_default();
            entry.queries.insert(query.clone());
            entry.symbols.push(serde_json::json!({
                "name": hit.name,
                "kind": hit.kind,
                "line": hit.line,
                "score": hit.score,
            }));
            entry.score += hit.score;
        }
    }

    let mut ranked: Vec<(String, PerFile)> = by_file.into_iter().collect();
    ranked.sort_by(|(la, a), (lb, b)| {
        // Primary: more distinct queries. Secondary: total score. Final:
        // stable path order.
        b.queries
            .len()
            .cmp(&a.queries.len())
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| la.cmp(lb))
    });

    let mut items: Vec<AnswerItem> = Vec::new();
    for (file_path, summary) in ranked.into_iter().take(cap) {
        let matched_queries: Vec<String> = summary.queries.iter().cloned().collect();
        let multi = matched_queries.len() > 1;
        let confidence: f64 = if multi { 0.88 } else { 0.76 };
        let reason = if multi {
            "Multiple request terms matched symbols in this file."
        } else {
            "A request term matched a symbol in this file."
        };
        let symbols_preview: Vec<serde_json::Value> = summary.symbols.into_iter().take(5).collect();
        let evidence = serde_json::json!({
            "source": "query-symbol",
            "matched_queries": matched_queries,
            "symbols": symbols_preview,
            "combined_score": summary.score,
        });
        items.push(AnswerItem {
            kind: "symbol_search_file".into(),
            target: file_path.clone(),
            path: Some(file_path),
            status: "candidate".into(),
            confidence,
            reason: reason.into(),
            role: "candidate".into(),
            evidence,
        });
    }
    items
}

pub(in crate::explore) fn bucket_confidence(items: &[AnswerItem]) -> ConfidenceSummary {
    let mut summary = ConfidenceSummary::default();
    for item in items {
        if item.confidence >= 0.8 {
            summary.high += 1;
        } else if item.confidence >= 0.6 {
            summary.medium += 1;
        } else {
            summary.low += 1;
        }
    }
    summary
}

pub(in crate::explore) fn merge_symbol_search_evidence(
    existing: &mut AnswerItem,
    symbol_item: &AnswerItem,
) {
    let mut merged = serde_json::Map::new();
    for key in [
        "matched_queries",
        "symbols",
        "combined_score",
        "ranking_bonus",
        "ranking_signals",
    ] {
        if let Some(value) = symbol_item.evidence.get(key).cloned() {
            merged.insert(key.to_string(), value);
        }
    }
    if merged.is_empty() {
        return;
    }
    if let Some(obj) = existing.evidence.as_object_mut() {
        obj.insert(
            "also_symbol_search".to_string(),
            serde_json::Value::Object(merged),
        );
    }
}
