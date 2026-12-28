//! What the pull request's review record will say.

use super::*;

pub(super) fn projected_reviews(
    decisions: &[crate::ReviewTriggerDecision],
    reconciled: &[crate::ReviewRequest],
    head: &str,
    rule_actions: &crate::RuleActions,
) -> Vec<crate::ProjectedReview> {
    let mut reviews: Vec<crate::ProjectedReview> = decisions
        .iter()
        .map(|decision| {
            // A waived dimension settles, so `schedule` reports it exactly as
            // it reports one already reviewed: `Skip`. Rendering that as
            // "skipped" would put a waiver and a completed review under the
            // same word on the pull request, which is the confusion #172 is
            // about. The ledger is consulted only for the `Skip` case and only
            // at this head, so nothing else can be relabelled by a waiver.
            let waiver = match decision {
                crate::ReviewTriggerDecision::Skip { .. } => {
                    crate::waiver_for(reconciled, decision.review_type(), head)
                }
                _ => None,
            };
            crate::ProjectedReview {
                review_type: decision.review_type().to_string(),
                state: match decision {
                    crate::ReviewTriggerDecision::Request { .. } => {
                        crate::ProjectedReviewState::Requested
                    }
                    crate::ReviewTriggerDecision::Defer { .. } => {
                        crate::ProjectedReviewState::Deferred
                    }
                    crate::ReviewTriggerDecision::Skip { .. } if waiver.is_some() => {
                        crate::ProjectedReviewState::Waived
                    }
                    crate::ReviewTriggerDecision::Skip { .. } => {
                        crate::ProjectedReviewState::Skipped
                    }
                },
                detail: waiver.map(|waiver| format!("{}: {}", waiver.who, waiver.reason)),
            }
        })
        .collect();
    reviews.extend(auto_waived_reviews(rule_actions));
    reviews
}
