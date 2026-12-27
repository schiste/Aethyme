//! What a review run leaves for the next one.

/// Whether this run left something undecided that reading the pull request's
/// provenance would settle.
///
/// The observation is what makes the next run see no transition, so recording
/// it then would settle by omission what this run only postponed. A short file
/// list does not count: at the provider's own limit no later run reads more.
pub(super) fn waits_for_provenance(
    snapshot: &crate::ProviderPullRequest,
    eligible: &[crate::EligibleReview],
    actions: &crate::RuleActions,
    comments: &crate::RuleCommentPlan,
) -> bool {
    (snapshot.from_fork.is_none() || snapshot.author_association.is_none())
        && (eligible.iter().any(|review| review.undetermined.is_some())
            || !actions.undetermined_labels.is_empty()
            || comments
                .decisions
                .iter()
                .any(|comment| comment.decision == "suppressed"))
}
