//! Watch, activity and delivery projections.

use super::*;

pub(super) const PULL_REQUEST_WATCH_SELECT: &str = "SELECT id, session_id, provider, canonical_repository, \
     display_repository, pr_number, target_branch, head_sha, is_draft, status, event_kinds_json, \
     poll_interval_seconds, cursor_digest, last_polled_at, next_poll_at, last_error_code, \
     created_at, updated_at FROM pull_request_watches";

pub(super) const DELIVERY_SUBSCRIPTION_SELECT: &str = "SELECT id, watch_id, adapter, target, policy, active, \
     created_at, updated_at FROM delivery_subscriptions";

pub(super) const DELIVERY_OUTBOX_SELECT: &str = "SELECT o.id, o.subscription_id, o.batch_id, o.status, \
     o.generation, o.claimed_by, o.claim_expires_at, o.attempt_count, o.last_error_code, \
     o.delivered_at, o.created_at, o.updated_at FROM delivery_outbox o";

pub(super) fn pull_request_watch_from_row(row: &rusqlite::Row<'_>) -> RowResult<PullRequestWatch> {
    let status = PullRequestWatchStatus::parse(row.get(9)?)?;
    let event_kinds_json: String = row.get(10)?;
    let event_kinds = match serde_json::from_str(&event_kinds_json) {
        Ok(value) => value,
        Err(source) => {
            return Ok(Err(BrokerError::InvalidEnumValue {
                field: "pull_request_watches.event_kinds_json",
                value: source.to_string(),
            }));
        }
    };
    Ok(Ok(PullRequestWatch {
        schema_version: PULL_REQUEST_WATCH_SCHEMA_VERSION,
        id: row.get(0)?,
        session_id: row.get(1)?,
        provider: row.get(2)?,
        canonical_repository: row.get(3)?,
        display_repository: row.get(4)?,
        pr_number: row.get(5)?,
        target_branch: row.get(6)?,
        head_sha: row.get(7)?,
        is_draft: row.get(8)?,
        status,
        event_kinds,
        poll_interval_seconds: row.get::<_, i64>(11)? as u64,
        cursor_digest: row.get(12)?,
        last_polled_at: row.get(13)?,
        next_poll_at: row.get(14)?,
        last_error_code: row.get(15)?,
        created_at: row.get(16)?,
        updated_at: row.get(17)?,
    }))
}

pub(super) fn pull_request_activity_from_row(
    row: &rusqlite::Row<'_>,
) -> RowResult<PullRequestActivity> {
    let kind: String = row.get(2)?;
    Ok((|| {
        Ok(PullRequestActivity {
            id: row.get(0)?,
            watch_id: row.get(1)?,
            metadata: PullRequestActivityMetadata {
                kind: PullRequestActivityKind::parse(&kind)?,
                provider_id: row.get(3)?,
                author: row.get(4)?,
                state: row.get(5)?,
                url: row.get(6)?,
                updated_at: row.get(7)?,
            },
            first_seen_at: row.get(8)?,
            last_seen_at: row.get(9)?,
        })
    })())
}

pub(super) fn delivery_subscription_from_row(
    row: &rusqlite::Row<'_>,
) -> RowResult<DeliverySubscription> {
    let policy: String = row.get(4)?;
    Ok((|| {
        Ok(DeliverySubscription {
            id: row.get(0)?,
            watch_id: row.get(1)?,
            adapter: row.get(2)?,
            target: row.get(3)?,
            policy: DeliveryPolicy::parse(&policy)?,
            active: row.get(5)?,
            created_at: row.get(6)?,
            updated_at: row.get(7)?,
        })
    })())
}

pub(super) fn delivery_outbox_from_row(row: &rusqlite::Row<'_>) -> RowResult<DeliveryOutboxItem> {
    let status: String = row.get(3)?;
    Ok((|| {
        Ok(DeliveryOutboxItem {
            schema_version: DELIVERY_OUTBOX_SCHEMA_VERSION,
            id: row.get(0)?,
            subscription_id: row.get(1)?,
            batch_id: row.get(2)?,
            status: DeliveryStatus::parse(&status)?,
            generation: row.get(4)?,
            claimed_by: row.get(5)?,
            claim_expires_at: row.get(6)?,
            attempt_count: row.get(7)?,
            last_error_code: row.get(8)?,
            delivered_at: row.get(9)?,
            created_at: row.get(10)?,
            updated_at: row.get(11)?,
        })
    })())
}
