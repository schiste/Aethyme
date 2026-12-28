//! The requests the schedule makes, turned into dispatch actions.

use super::*;

pub(super) fn dispatch_requests(
    policies: &Policies,
    target: &Target<'_>,
    decisions: &[crate::ReviewTriggerDecision],
    tabs: &[crate::Chau7Tab],
    in_flight: &[crate::InFlightReview],
    reconciled: &[crate::ReviewRequest],
) -> Vec<crate::ReviewDispatchAction> {
    decisions
        .iter()
        .filter_map(|decision| match decision {
            crate::ReviewTriggerDecision::Request { review_type, .. } => {
                Some(crate::dispatch_review(
                    &policies.routing,
                    &policies.reporting,
                    target.root,
                    target.repository,
                    review_type,
                    target.pull_request,
                    target.head,
                    tabs,
                    in_flight,
                    // From `reconciled` rather than `recorded`: this tick's
                    // expiries are already applied there, so a review the
                    // router just gave up on is read as the abandoned row it
                    // has become.
                    crate::last_refusal(reconciled, review_type),
                ))
            }
            _ => None,
        })
        .collect()
}
