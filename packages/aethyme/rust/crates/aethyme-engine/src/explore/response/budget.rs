//! Substring tests used to shape a response.

use super::*;

pub(in crate::explore) const AGENT_OUTPUT_MAX_ANSWER_ITEMS: usize = 4;

pub(in crate::explore) const AGENT_OUTPUT_MAX_NAVIGATION_HINTS: usize = 0;

pub(in crate::explore) const AGENT_OUTPUT_MAX_DEGRADED_REASONS: usize = 6;

pub(in crate::explore) const AGENT_OUTPUT_MAX_NEXT_ACTIONS: usize = 3;

pub(in crate::explore) const AGENT_OUTPUT_MAX_VERIFICATION_STEPS: usize = 2;

pub(in crate::explore) const AGENT_OUTPUT_MAX_EVIDENCE_ARRAY_ITEMS: usize = 4;

pub(in crate::explore) const AGENT_OUTPUT_MAX_RANKING_SIGNALS: usize = 4;

pub(in crate::explore) const AGENT_OUTPUT_MAX_MATCHED_TERMS: usize = 6;

pub(in crate::explore) const AGENT_OUTPUT_MAX_MATCHED_QUERIES: usize = 4;

pub(in crate::explore) const AGENT_OUTPUT_MAX_SYMBOLS: usize = 3;

pub(in crate::explore) const AGENT_OUTPUT_MAX_LINE_REFS: usize = 2;

pub(in crate::explore) const AGENT_OUTPUT_MAX_MISSING_SURFACES: usize = 8;

pub(in crate::explore) fn agent_output_profile(params: &ExploreParams) -> bool {
    !matches!(params.detail, Detail::Full) && (params.show_observability || params.depth.is_some())
}

pub(in crate::explore) fn cap_vec<T>(
    items: &mut Vec<T>,
    max: usize,
    report: &mut OutputBudgetReport,
) {
    if items.len() > max {
        items.truncate(max);
        report.truncated = true;
    }
}

pub(in crate::explore) fn apply_agent_output_budget(
    answers: &mut Vec<AnswerItem>,
    nav_hints: &mut Vec<AnswerItem>,
    report: &mut OutputBudgetReport,
) {
    cap_vec(answers, AGENT_OUTPUT_MAX_ANSWER_ITEMS, report);
    cap_vec(nav_hints, AGENT_OUTPUT_MAX_NAVIGATION_HINTS, report);

    for item in answers.iter_mut().chain(nav_hints.iter_mut()) {
        budget_answer_item(item, report);
    }
}

pub(in crate::explore) fn apply_agent_tail_budget(
    degraded_reasons: &mut Vec<String>,
    verification_steps: &mut Vec<serde_json::Value>,
    next_actions: &mut Vec<String>,
    report: &mut OutputBudgetReport,
) {
    cap_vec(degraded_reasons, AGENT_OUTPUT_MAX_DEGRADED_REASONS, report);
    cap_vec(
        verification_steps,
        AGENT_OUTPUT_MAX_VERIFICATION_STEPS,
        report,
    );
    cap_vec(next_actions, AGENT_OUTPUT_MAX_NEXT_ACTIONS, report);
}
