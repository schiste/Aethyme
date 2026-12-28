//! Reviews a provider refused.

use super::*;

pub(super) fn read_refusals(broker: &Broker) -> Result<Vec<ReviewRefusalView>, BrokerOpError> {
    // A review a provider refused, said out loud. The ledger has always
    // held these rows; what it could not say was why, so they arrived
    // looking exactly like a review nobody had asked for yet (#173).
    let review_refusals = broker
        .store
        .review_refusals(REVIEW_REFUSAL_STATUS_LIMIT)?
        .into_iter()
        .filter_map(|row| {
            let refusal = crate::ReviewRefusal::parse(row.detail.as_deref()?)?;
            Some(ReviewRefusalView {
                repository: row.repository,
                pull_request: row.pr_number,
                review_type: row.review_type,
                head_commit: row.head_commit,
                class: refusal.class,
                text: refusal.text,
                refused_at: row.updated_at,
            })
        })
        .collect::<Vec<_>>();
    Ok(review_refusals)
}

pub(super) fn add_refusal_advice(
    review_refusals: &[ReviewRefusalView],
    advice: &mut Vec<StatusAdvice>,
) {
    if !review_refusals.is_empty() {
        let count = review_refusals.len();
        // Whether waiting helps is the question the operator in #173 could
        // not answer, so it leads. A spent budget is the class where
        // waiting is not the answer, which is why it is called out apart
        // from the classes where it is.
        let quota = review_refusals
            .iter()
            .filter(|refusal| refusal.class == crate::RefusalClass::QuotaExhausted)
            .count();
        advice.push(StatusAdvice {
            id: "review.provider-refusals",
            severity: if quota > 0 {
                StatusAdviceSeverity::Warning
            } else {
                StatusAdviceSeverity::Notice
            },
            reason: "a review provider refused, so those gates cannot clear on their own",
            summary: format!(
                "{count} refused {} outstanding{}",
                plural_word(count, "review", "reviews"),
                if quota > 0 {
                    format!("; {quota} on exhausted provider quota, which retrying does not clear")
                } else {
                    String::new()
                }
            ),
            session_id: None,
            queue_entry_id: None,
            // The provider's own words, not a paraphrase: the
            // classification is scraped and may be wrong, and the reader
            // needs to be able to see that for themselves.
            evidence: review_refusals
                .iter()
                .take(4)
                .map(|refusal| {
                    format!(
                        "{}#{} {} ({}) at {}: {}",
                        refusal.repository,
                        refusal.pull_request,
                        refusal.review_type,
                        short_commit(&refusal.head_commit),
                        refusal.class.label(),
                        refusal.text
                    )
                })
                .collect(),
            commands: review_refusals
                .first()
                .map(|refusal| {
                    vec![format!(
                        "aethyme broker advanced review ledger --repo {} --pr {}",
                        refusal.repository, refusal.pull_request
                    )]
                })
                .unwrap_or_default(),
        });
    }
}
