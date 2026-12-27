//! Compacting and comparing text.

use super::*;

pub(super) fn build_usage_boundary_answer(
    scope: String,
    roots: Vec<String>,
    include_methods: bool,
    symbols: Vec<ScopedSymbol>,
    usage: Vec<UsageEvidence>,
    stats: ScanStats,
    mut degraded_reasons: Vec<String>,
) -> DeadCodeAnswer {
    let name_counts = symbol_name_counts(&symbols);
    let mut candidates = Vec::new();
    let mut excluded = Vec::new();
    let mut internal_caller_count = 0;
    let mut external_caller_count = 0;
    let mut docs_config_reference_count = 0;

    for (index, symbol) in symbols.iter().enumerate() {
        let usage = &usage[index];
        internal_caller_count += usage.internal_callers.len();
        external_caller_count += usage.external_callers.len();
        docs_config_reference_count += usage.docs_config_references.len();
        let ambiguity = ambiguity_for(symbol, usage, &name_counts);
        let status = if !usage.external_callers.is_empty() {
            AnswerStatus::Used
        } else if ambiguity.is_empty() {
            AnswerStatus::Unused
        } else {
            AnswerStatus::Ambiguous
        };
        let confidence = confidence_for(&status, usage);
        let rationale = rationale_for(&status, usage, &ambiguity, &roots);
        let candidate = DeadCodeCandidate {
            function: symbol.fact.clone(),
            status: status.clone(),
            confidence,
            evidence: EvidencePacket {
                searched_roots: roots.clone(),
                internal_callers: usage.internal_callers.iter().cloned().collect(),
                external_callers: usage.external_callers.iter().cloned().collect(),
                docs_config_references: usage.docs_config_references.iter().cloned().collect(),
            },
            ambiguity,
            rationale,
        };
        match status {
            AnswerStatus::Used => excluded.push(candidate),
            _ => candidates.push(candidate),
        }
    }

    candidates.sort_by(|left, right| {
        right
            .confidence
            .partial_cmp(&left.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.function.defined_in.cmp(&right.function.defined_in))
            .then_with(|| left.function.line.cmp(&right.function.line))
            .then_with(|| left.function.name.cmp(&right.function.name))
    });
    excluded.sort_by(|left, right| {
        left.function
            .defined_in
            .cmp(&right.function.defined_in)
            .then_with(|| left.function.line.cmp(&right.function.line))
            .then_with(|| left.function.name.cmp(&right.function.name))
    });

    let summary = DeadCodeSummary {
        total_candidates: candidates.len() + excluded.len(),
        unused: candidates
            .iter()
            .filter(|candidate| matches!(candidate.status, AnswerStatus::Unused))
            .count(),
        ambiguous: candidates
            .iter()
            .filter(|candidate| matches!(candidate.status, AnswerStatus::Ambiguous))
            .count(),
        used: excluded.len(),
    };
    if summary.total_candidates == 0 {
        degraded_reasons.push("no_public_functions_found_in_scope".to_string());
    }
    if summary.ambiguous > 0 {
        degraded_reasons.push("ambiguous_no_external_caller_candidates_present".to_string());
    }
    dedupe(&mut degraded_reasons);

    let edge_count = internal_caller_count + external_caller_count + docs_config_reference_count;
    let observability = DeadCodeObservability {
        graph_counts: DeadCodeGraphCounts {
            functions: summary.total_candidates,
            docs: stats.docs,
            configs: stats.configs,
            edges: edge_count,
        },
        fact_counts: DeadCodeFactCounts {
            public_functions: summary.total_candidates,
            usage_facts: summary.total_candidates,
            internal_callers: internal_caller_count,
            external_callers: external_caller_count,
            docs_config_references: docs_config_reference_count,
        },
        confidence_summary: confidence_summary(candidates.iter().chain(excluded.iter())),
        degraded_reasons,
    };

    DeadCodeAnswer {
        analyzer: "usage-boundary".to_string(),
        version: "1".to_string(),
        query: DeadCodeQuery {
            scope,
            searched_roots: roots,
            include_methods,
        },
        candidates,
        excluded,
        summary,
        observability,
    }
}
