//! Why a finding is reported, and why it is degraded.

use super::*;

pub(super) fn ambiguity_for(usage: &crate::model::analysis::FunctionUsageFact) -> Vec<String> {
    let mut ambiguity = Vec::new();
    if usage.external_callers.is_empty() && !usage.internal_callers.is_empty() {
        ambiguity.push("exported_but_internal_only".to_string());
    }
    if usage.external_callers.is_empty() && !usage.docs_config_references.is_empty() {
        ambiguity.push("docs_config_only_references".to_string());
    }
    if usage.function.name == "main" {
        ambiguity.push("entrypoint_like_name".to_string());
    }
    ambiguity
}

pub(super) fn confidence_for(
    status: &AnswerStatus,
    usage: &crate::model::analysis::FunctionUsageFact,
) -> f32 {
    match status {
        AnswerStatus::Unused => 0.95,
        AnswerStatus::Ambiguous => {
            if usage.external_callers.is_empty() && !usage.docs_config_references.is_empty() {
                0.75
            } else if usage.external_callers.is_empty() {
                0.65
            } else {
                0.4
            }
        }
        AnswerStatus::Used => 0.98,
    }
}

pub(in crate::graph) fn confidence_summary<'a, I>(items: I) -> DeadCodeConfidenceSummary
where
    I: Iterator<Item = &'a DeadCodeCandidate>,
{
    let mut high = 0;
    let mut medium = 0;
    let mut low = 0;
    let mut min = None::<f32>;
    let mut max = None::<f32>;

    for item in items {
        let confidence = item.confidence;
        if confidence >= 0.8 {
            high += 1;
        } else if confidence >= 0.5 {
            medium += 1;
        } else {
            low += 1;
        }
        min = Some(min.map_or(confidence, |value| value.min(confidence)));
        max = Some(max.map_or(confidence, |value| value.max(confidence)));
    }

    DeadCodeConfidenceSummary {
        high,
        medium,
        low,
        min,
        max,
    }
}
