//! Ledger rows: what is stopped waiting for, spent and in flight.

use super::*;

/// What the ledger says before this tick decides anything.
pub(super) struct Slots {
    pub(super) expired: Vec<crate::ExpiredReview>,
    expired_ids: std::collections::BTreeSet<i64>,
    recorded: Vec<crate::ReviewRequest>,
    pub(super) spend: std::collections::BTreeMap<String, crate::ReviewSpend>,
    pub(super) in_flight: Vec<crate::InFlightReview>,
}

pub(super) fn expire_and_count(
    broker: &mut Broker,
    routing: &crate::ReviewRoutingPolicy,
    dry_run: bool,
    repository: &str,
    pull_request: i64,
) -> Result<Slots, UsageError> {
    // Before reading anything, stop waiting on reviews nobody is coming back
    // for. This has to happen first: an expired row becomes `abandoned`, which
    // is neither spend nor in flight, so a tick that read either before
    // expiring would plan against a repository whose slots are still held by
    // reviewers that died days ago.
    let open = broker
        .store()
        .review_requests_in_flight(repository)
        .map_err(to_usage)?;
    let expired = crate::expired(routing, &open, now_ms());
    if !dry_run {
        for review in &expired {
            broker
                .store()
                .set_review_request_state(
                    review.id,
                    crate::ReviewRequestState::Abandoned,
                    Some(&review.why),
                    now_ms(),
                )
                .map_err(to_usage)?;
        }
    }
    let expired_ids: std::collections::BTreeSet<i64> =
        expired.iter().map(|review| review.id).collect();

    // The three facts `review plan` has to assume. Spend is this pull request's
    // history; concurrency is the whole repository's, because `max_concurrent`
    // is a per-repository budget. Reading the slot count from this pull
    // request's rows would quietly multiply the cap by the number of open pull
    // requests, which is the opposite of what a cap is for.
    let recorded = broker
        .store()
        .review_requests_for_pr(repository, pull_request)
        .map_err(to_usage)?;
    let spend = crate::spend_by_type(
        &recorded
            .iter()
            .filter(|row| !expired_ids.contains(&row.id))
            .cloned()
            .collect::<Vec<_>>(),
    );
    // A dry run performs nothing, so the rows it just decided to expire are
    // still open in the database. Dropping them here is what makes the plan it
    // prints the plan a real run would follow.
    let still_open: Vec<crate::ReviewRequest> = open
        .into_iter()
        .filter(|row| !expired_ids.contains(&row.id))
        .collect();
    let in_flight = crate::in_flight(&still_open);
    Ok(Slots {
        expired,
        expired_ids,
        recorded,
        spend,
        in_flight,
    })
}

impl Slots {
    pub(super) fn reconciled(&self) -> Vec<crate::ReviewRequest> {
        // Reviewer workspaces nobody is using any more. Every row this pull
        // request ever had, with this tick's expiries applied so a dry run plans
        // what a real run would do, and the tab list as the other half: a
        // dimension whose rows have all settled but whose tab is still standing in
        // the workspace is a reviewer that finished and was never released.
        //
        // Derived here rather than inside `dispatch_review` because it is not a
        // per-requested-review decision. A dimension can need reclaiming on a tick
        // that requests nothing at all -- which is the common case, since the
        // reviewer usually posts long after the push that asked for it.
        self.recorded
            .iter()
            .cloned()
            .map(|mut row| {
                if self.expired_ids.contains(&row.id) {
                    row.state = crate::ReviewRequestState::Abandoned;
                }
                row
            })
            .collect()
    }
}
