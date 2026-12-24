//! Questions asked of a set of review requests.

use super::*;

/// The waiver excusing one dimension at exactly this head, if there is one.
///
/// Scoped on all three of repository-local rows, `review_type` and `head`
/// together. A waiver recorded against an earlier head is not returned and
/// cannot be: that is what makes this a per-dimension, per-head decision rather
/// than a standing exemption, and it is why nothing has to remember to withdraw
/// one when the branch moves.
pub fn waiver_for(rows: &[ReviewRequest], review_type: &str, head: &str) -> Option<ReviewWaiver> {
    rows.iter()
        .filter(|row| row.review_type == review_type && row.head_commit == head)
        .filter(|row| row.state == ReviewRequestState::Waived)
        .find_map(|row| ReviewWaiver::parse(row.detail.as_deref()?))
}

/// What has been spent per dimension, for [`crate::schedule`].
///
/// `last_requested_commit` is the most recently requested or externally
/// completed head, by the timestamp available for that fact. Including a
/// completed unsolicited row prevents the scheduler from asking twice for a
/// review the provider already performed, while its row still makes clear
/// that no Aethyme request existed.
///
/// Revivable rows are not spend. `schedule` skips a dimension whose last
/// request is bound to the current head, so counting a review nobody was ever
/// asked to do would turn one failed `gh` call into a dimension that is never
/// reviewed again for that head.
pub fn spend_by_type(rows: &[ReviewRequest]) -> std::collections::BTreeMap<String, ReviewSpend> {
    let mut spend: std::collections::BTreeMap<String, ReviewSpend> =
        std::collections::BTreeMap::new();
    for row in rows {
        if row.state.is_revivable() {
            continue;
        }
        let entry = spend.entry(row.review_type.clone()).or_default();
        entry.requested_count += 1;
        let at = row
            .requested_at
            .or(row.completed_at)
            .unwrap_or(row.updated_at);
        if entry.last_requested_ms.is_none_or(|last| at >= last) {
            entry.last_requested_ms = Some(at);
            entry.last_requested_commit = row
                .requested_for_commit
                .clone()
                .or_else(|| row.completed_for_commit.clone())
                .or_else(|| Some(row.head_commit.clone()));
            entry.last_requested_base = row.base_commit.clone();
        }
    }
    spend
}

/// The open reviews the router should stop waiting for.
///
/// A slot is released by whoever reports the outcome, and nothing guarantees
/// anyone does. The in-flight count is derived from states rather than a
/// counter precisely so a crash cannot leak a slot -- but a row that stays
/// `running` forever leaks one just as effectively, and a repository that has
/// quietly stopped dispatching reviews looks exactly like a repository whose
/// policy asks for none.
///
/// The window is per route because `max_concurrent` is: a security review that
/// legitimately takes hours and a docs review that should take minutes cannot
/// share one number without the short one waiting on the long one's patience.
/// `0` disables expiry for that route, for an operator who would rather wedge
/// than re-ask.
///
/// Pure, and separate from the write, so the executor can show what it would
/// expire before it expires anything.
pub fn expired(
    policy: &crate::ReviewRoutingPolicy,
    rows: &[ReviewRequest],
    now: i64,
) -> Vec<ExpiredReview> {
    rows.iter()
        .filter(|row| row.state.occupies_a_slot())
        .filter_map(|row| {
            let minutes = policy.route_for(&row.review_type).stale_after_minutes;
            if minutes == 0 {
                return None;
            }
            let window = i64::from(minutes) * 60_000;
            // From the last time anything happened to this row, not from when
            // it was requested: a reviewer that reported `running` an hour ago
            // is working, and restarting it would duplicate that hour.
            let idle = now.saturating_sub(row.updated_at);
            if idle < window {
                return None;
            }
            Some(ExpiredReview {
                id: row.id,
                review_type: row.review_type.clone(),
                pull_request: row.pr_number,
                why: format!(
                    "no report in {minutes} minutes while {}; the router stopped waiting",
                    row.state.label()
                ),
            })
        })
        .collect()
}

/// The reviews still occupying a slot, for [`crate::dispatch_review`].
pub fn in_flight(rows: &[ReviewRequest]) -> Vec<InFlightReview> {
    rows.iter()
        .filter(|row| row.state.occupies_a_slot())
        .map(|row| InFlightReview {
            review_type: row.review_type.clone(),
            pull_request: row.pr_number,
        })
        .collect()
}
