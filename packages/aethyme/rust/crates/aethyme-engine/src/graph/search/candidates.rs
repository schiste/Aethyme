//! Scoring a symbol against a query.

use super::*;

pub(super) fn symbol_candidate_to_search_hit(candidate: SymbolCandidate) -> SearchHit {
    let reason = symbol_candidate_reason(&candidate);
    SearchHit {
        id: candidate.symbol.id,
        name: candidate.symbol.name,
        kind: stored_symbol_kind(candidate.symbol.kind).to_string(),
        file: candidate.symbol.path,
        line: candidate.symbol.line,
        score: candidate.rank,
        reason,
    }
}

fn symbol_candidate_reason(candidate: &SymbolCandidate) -> String {
    let mut signals = Vec::new();
    if candidate.signals.exact {
        signals.push("exact-name");
    }
    if candidate.signals.case_insensitive {
        signals.push("case-insensitive-name");
    }
    if candidate.signals.prefix {
        signals.push("prefix-name");
    }
    if candidate.signals.component {
        signals.push("component-name");
    }
    if candidate.signals.path {
        signals.push("path");
    }
    if candidate.signals.area {
        signals.push("area");
    }
    if candidate.signals.basename {
        signals.push("basename");
    }
    if signals.is_empty() {
        signals.push("candidate");
    }
    format!("redb-symbol-search:{}", signals.join("+"))
}
