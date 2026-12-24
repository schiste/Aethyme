//! Automatic waivers and rule labels.

/// Who an automatic waiver names: the rule, never a person.
pub(super) fn auto_waiver_author(planned: &crate::PlannedWaiver) -> String {
    format!("aethyme review rule `{}`", planned.rule)
}

/// Each automatic waiver as the pull request shows it.
pub(super) fn auto_waived_reviews(actions: &crate::RuleActions) -> Vec<crate::ProjectedReview> {
    actions
        .waivers
        .iter()
        .map(|planned| crate::ProjectedReview {
            review_type: planned.review_type.clone(),
            state: crate::ProjectedReviewState::Waived,
            detail: Some(format!(
                "{}: {}",
                auto_waiver_author(planned),
                planned.reason
            )),
        })
        .collect()
}

/// The labels matching rules asked for, in rule order.
pub(super) fn rule_labels(actions: &crate::RuleActions) -> Vec<String> {
    actions
        .labels
        .iter()
        .map(|label| label.label.clone())
        .collect()
}
