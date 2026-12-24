//! Compacting and comparing text.

use super::*;

pub(super) fn symbol_name_counts(symbols: &[ScopedSymbol]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for symbol in symbols {
        *counts.entry(symbol.fact.name.clone()).or_insert(0) += 1;
    }
    counts
}

pub(super) fn ambiguity_for(
    symbol: &ScopedSymbol,
    usage: &UsageEvidence,
    name_counts: &BTreeMap<String, usize>,
) -> Vec<String> {
    let mut ambiguity = Vec::new();
    if usage.external_callers.is_empty() && !usage.internal_callers.is_empty() {
        ambiguity.push("exported_but_internal_only".to_string());
    }
    if usage.external_callers.is_empty() && !usage.docs_config_references.is_empty() {
        ambiguity.push("docs_config_only_references".to_string());
    }
    if usage.external_callers.is_empty()
        && symbol
            .class_kind
            .as_deref()
            .is_some_and(|kind| matches!(kind, "interface" | "trait"))
    {
        ambiguity.push("interface_or_trait_public_method".to_string());
    }
    if name_counts
        .get(&symbol.fact.name)
        .copied()
        .unwrap_or_default()
        > 1
    {
        ambiguity.push("name_collision_in_scope".to_string());
    }
    ambiguity
}

pub(super) fn confidence_for(status: &AnswerStatus, usage: &UsageEvidence) -> f32 {
    match status {
        AnswerStatus::Unused => 0.95,
        AnswerStatus::Ambiguous => {
            if !usage.docs_config_references.is_empty() {
                0.75
            } else if !usage.internal_callers.is_empty() {
                0.65
            } else {
                0.6
            }
        }
        AnswerStatus::Used => 0.98,
    }
}

pub(super) fn rationale_for(
    status: &AnswerStatus,
    usage: &UsageEvidence,
    ambiguity: &[String],
    roots: &[String],
) -> String {
    let searched = if roots.is_empty() {
        "the repository".to_string()
    } else {
        roots.join(", ")
    };
    match status {
        AnswerStatus::Unused => format!("No external callers found under [{}].", searched),
        AnswerStatus::Ambiguous => format!(
            "No external callers found under [{}], but ambiguity remains: {}.",
            searched,
            ambiguity.join(", ")
        ),
        AnswerStatus::Used => format!(
            "External callers found: {}.",
            usage
                .external_callers
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}
