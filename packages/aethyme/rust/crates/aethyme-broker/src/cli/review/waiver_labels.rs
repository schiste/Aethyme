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

/// Turn every planned waiver into a refused one.
pub(super) fn refuse_waivers(actions: &mut crate::RuleActions, why: &str) {
    let refused = actions
        .waivers
        .drain(..)
        .map(|planned| crate::RefusedWaiver {
            review_type: planned.review_type,
            rule: planned.rule,
            why: why.to_string(),
        });
    actions.refused_waivers.extend(refused);
}

/// The labels matching rules asked for, in rule order, and those of rules left
/// undetermined that the pull request already carries in `current`: not
/// knowing neither adds a label nor takes one away.
pub(super) fn rule_labels(
    actions: &crate::RuleActions,
    prefix: &str,
    current: &[String],
) -> Vec<String> {
    let kept = actions
        .undetermined_labels
        .iter()
        .filter(|wanted| current.contains(&format!("{prefix}{}", wanted.label)));
    actions
        .labels
        .iter()
        .chain(kept)
        .map(|label| label.label.clone())
        .collect()
}
