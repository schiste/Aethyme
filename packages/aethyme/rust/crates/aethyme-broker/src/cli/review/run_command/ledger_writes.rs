//! The ledger rows a real run writes before it touches GitHub.

use super::*;

/// Which rows exist already, and which row answers for which dimension.
pub(super) struct Recorded {
    pub(super) skipped: Vec<serde_json::Value>,
    pub(super) rows_by_type: std::collections::BTreeMap<String, i64>,
}

pub(super) fn write_waivers(
    broker: &mut Broker,
    target: &Target<'_>,
    waivers: &[crate::PlannedWaiver],
    reconciled: &[crate::ReviewRequest],
) -> Result<(), UsageError> {
    // Automatic waivers (#584) are recorded through the same ledger write as
    // `review waive`, bound to this head, before anything is projected that
    // shows them. One already written at this head is left alone, and a
    // satisfied review is never replaced by an excuse.
    for planned in waivers {
        if crate::waiver_for(reconciled, &planned.review_type, target.head).is_some() {
            continue;
        }
        if let Some(existing) = broker
            .store()
            .latest_review_request(
                target.repository,
                target.pull_request,
                &planned.review_type,
                Some(target.head),
            )
            .map_err(to_usage)?
            && existing.state == crate::ReviewRequestState::Satisfied
        {
            continue;
        }
        let waiver = crate::ReviewWaiver::new(Some(&auto_waiver_author(planned)), &planned.reason);
        broker
            .store()
            .waive_review_request(
                target.repository,
                target.pull_request,
                &planned.review_type,
                target.head,
                &waiver.detail(),
                now_ms(),
            )
            .map_err(to_usage)?;
    }

    Ok(())
}

pub(super) fn record_requests(
    broker: &mut Broker,
    target: &Target<'_>,
    plan: &crate::ReviewExecutionPlan,
    base_commit: Option<&str>,
    trigger: Option<crate::ReviewTrigger>,
) -> Result<Recorded, UsageError> {
    // Record before performing. See `review_execution`'s module comment: a
    // crash after this point costs a missed review, and a crash before it would
    // cost a duplicated one.
    let mut recorded_now = Vec::new();
    let mut skipped = Vec::new();
    // Which row answers for which dimension, so a `gh` call that fails can
    // reopen exactly the review it failed to ask for.
    let mut rows_by_type: std::collections::BTreeMap<String, i64> =
        std::collections::BTreeMap::new();
    for write in &plan.ledger {
        let (request, created) = broker
            .store()
            .record_review_request_with_trigger(
                target.repository,
                target.pull_request,
                &write.review_type,
                target.head,
                base_commit,
                write.backend,
                trigger,
                now_ms(),
            )
            .map_err(to_usage)?;
        if !created {
            skipped.push(serde_json::json!({
                "review_type": write.review_type,
                "why": "already recorded for this head",
                "state": request.state,
            }));
            continue;
        }
        if write.state != crate::ReviewRequestState::Requested {
            broker
                .store()
                .set_review_request_state(
                    request.id,
                    write.state,
                    write.detail.as_deref(),
                    now_ms(),
                )
                .map_err(to_usage)?;
        }
        rows_by_type.insert(write.review_type.clone(), request.id);
        recorded_now.push(write.review_type.clone());
    }

    Ok(Recorded {
        skipped,
        rows_by_type,
    })
}
