//! Why a finding is reported, and why it is degraded.

use super::*;

pub(super) fn degraded_reasons(
    public_function_count: usize,
    summary: &DeadCodeSummary,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if public_function_count == 0 {
        reasons.push("no_public_functions_found_in_scope".to_string());
    }
    if summary.ambiguous > 0 {
        reasons.push("ambiguous_no_external_caller_candidates_present".to_string());
    }
    reasons
}

pub(super) fn rationale_for(
    status: &AnswerStatus,
    usage: &crate::model::analysis::FunctionUsageFact,
    ambiguity: &[String],
) -> String {
    let searched = if usage.searched_roots.is_empty() {
        "the indexed repository".to_string()
    } else {
        usage.searched_roots.join(", ")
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
            usage.external_callers.join(", ")
        ),
    }
}
