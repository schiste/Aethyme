//! Whether to request reviews now.

use super::*;

impl ReviewTriggerDecision {
    pub fn review_type(&self) -> &str {
        match self {
            Self::Request { review_type, .. }
            | Self::Defer { review_type, .. }
            | Self::Skip { review_type, .. } => review_type,
        }
    }
}

/// Turn eligibility into decisions, given what has already been spent.
///
/// `head` is the commit under consideration and `base` is the commit its target
/// branch currently points at; `now_ms` is the caller's clock. A manual request
/// bypasses eligibility entirely -- an operator asking for a review by name has
/// already made the decision this function exists to make.
///
/// `base` is read only by a dimension declaring `freshness = "head_and_base"`,
/// so a caller that cannot determine one passes `None` and every dimension
/// routes exactly as it did before the key existed.
pub fn schedule(
    policy: &ReviewTriggerPolicy,
    eligible: &[EligibleReview],
    spend: &BTreeMap<ReviewType, ReviewSpend>,
    head: &str,
    base: Option<&str>,
    now_ms: i64,
) -> Vec<ReviewTriggerDecision> {
    eligible
        .iter()
        .map(|candidate| {
            // First, so no spend, cap or debounce can reword it: a withheld
            // review is settled for this change, not waiting on a clock.
            if let Some(why) = &candidate.excluded {
                return ReviewTriggerDecision::Skip {
                    review_type: candidate.review_type.clone(),
                    why: why.clone(),
                };
            }
            if let Some(why) = &candidate.undetermined {
                return ReviewTriggerDecision::Defer {
                    review_type: candidate.review_type.clone(),
                    why: why.clone(),
                    retry_after_ms: None,
                };
            }
            let schedule = policy.schedule_for(&candidate.review_type);
            let spent = spend
                .get(&candidate.review_type)
                .cloned()
                .unwrap_or_default();
            let head_is_new = spent
                .last_requested_commit
                .as_deref()
                .is_none_or(|last| last != head);

            // Under `head_and_base` the base moving invalidates too. A base
            // that cannot be compared -- the caller did not supply one, or the
            // row predates the ledger recording it -- counts as moved: the
            // question is whether the base is *proven* unchanged, and silence
            // does not prove it. That costs one review; the other reading
            // passes a stale one.
            let base_is_new = match schedule.freshness {
                ReviewFreshness::Head => false,
                ReviewFreshness::HeadAndBase => {
                    match (base, spent.last_requested_base.as_deref()) {
                        (Some(now), Some(then)) => now != then,
                        _ => true,
                    }
                }
            };

            // A review already bound to this exact head -- and, where the
            // dimension says so, this exact base -- is the answer we wanted;
            // spending another buys nothing.
            if !head_is_new && !base_is_new {
                return ReviewTriggerDecision::Skip {
                    review_type: candidate.review_type.clone(),
                    why: format!("already requested for {head}"),
                };
            }
            // `always_on_new_head` says what it says. A base that moved is
            // not a new head, so it does not lift the cap: `head_and_base` on
            // a busy trunk would otherwise turn an uncapped dimension into one
            // review per merge into the base branch, forever.
            if schedule.max_per_pull_request > 0
                && spent.requested_count >= schedule.max_per_pull_request
                && !(schedule.always_on_new_head && head_is_new)
            {
                return ReviewTriggerDecision::Skip {
                    review_type: candidate.review_type.clone(),
                    why: format!(
                        "{} of {} reviews already spent on this pull request",
                        spent.requested_count, schedule.max_per_pull_request
                    ),
                };
            }
            if schedule.debounce_seconds > 0 {
                let window = schedule.debounce_seconds as i64 * 1_000;
                if let Some(last) = spent.last_requested_ms {
                    let elapsed = now_ms.saturating_sub(last);
                    if elapsed < window {
                        return ReviewTriggerDecision::Defer {
                            review_type: candidate.review_type.clone(),
                            why: format!(
                                "debounced; {}s of {}s elapsed since the last request",
                                elapsed / 1_000,
                                schedule.debounce_seconds
                            ),
                            retry_after_ms: Some(now_ms + (window - elapsed)),
                        };
                    }
                }
            }
            ReviewTriggerDecision::Request {
                review_type: candidate.review_type.clone(),
                because: candidate.because.clone(),
            }
        })
        .collect()
}

/// Evaluate a change end to end: eligibility, then scheduling.
pub fn decide(
    policy: &ReviewTriggerPolicy,
    facts: &ChangeFacts,
    spend: &BTreeMap<ReviewType, ReviewSpend>,
    head: &str,
    base: Option<&str>,
    now_ms: i64,
) -> Vec<ReviewTriggerDecision> {
    schedule(
        policy,
        &eligible_types(policy, facts),
        spend,
        head,
        base,
        now_ms,
    )
}
