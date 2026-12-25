//! Reading repository watch rows.

use super::*;

pub(super) fn repository_watch_from_row(row: &rusqlite::Row<'_>) -> RowResult<RepositoryWatch> {
    let status: String = row.get(5)?;
    let kinds: String = row.get(6)?;
    let excluded: String = row.get(8)?;
    let interval: i64 = row.get(10)?;
    Ok((|| {
        Ok(RepositoryWatch {
            schema_version: REPOSITORY_WATCH_SCHEMA_VERSION,
            id: row.get(0)?,
            session_id: row.get(1)?,
            provider: row.get(2)?,
            canonical_repository: row.get(3)?,
            display_repository: row.get(4)?,
            status: RepositoryWatchStatus::parse(&status)?,
            event_kinds: serde_json::from_str(&kinds).map_err(|source| {
                BrokerError::InvalidEnumValue {
                    field: "repository_watches.event_kinds_json",
                    value: source.to_string(),
                }
            })?,
            include_drafts: row.get(7)?,
            exclude_authors: serde_json::from_str(&excluded).map_err(|source| {
                BrokerError::InvalidEnumValue {
                    field: "repository_watches.exclude_authors_json",
                    value: source.to_string(),
                }
            })?,
            auto_watch: row.get(9)?,
            poll_interval_seconds: interval as u64,
            last_polled_at: row.get(11)?,
            next_poll_at: row.get(12)?,
            last_error_code: row.get(13)?,
            created_at: row.get(14)?,
            updated_at: row.get(15)?,
        })
    })())
}

pub(super) fn repository_event_from_row(
    row: &rusqlite::Row<'_>,
) -> RowResult<RepositoryWatchEvent> {
    let kind: String = row.get(3)?;
    Ok((|| {
        Ok(RepositoryWatchEvent {
            id: row.get(0)?,
            watch_id: row.get(1)?,
            pr_number: row.get(2)?,
            kind: RepositoryEventKind::parse(&kind).map_err(|_| BrokerError::InvalidEnumValue {
                field: "repository_watch_events.kind",
                value: kind.clone(),
            })?,
            title: row.get(4)?,
            author: row.get(5)?,
            url: row.get(6)?,
            head_sha: row.get(7)?,
            is_draft: row.get(8)?,
            created_at: row.get(9)?,
        })
    })())
}

pub(super) fn repository_subscription_from_row(
    row: &rusqlite::Row<'_>,
) -> RowResult<RepositoryDeliverySubscription> {
    let policy: String = row.get(4)?;
    Ok((|| {
        Ok(RepositoryDeliverySubscription {
            id: row.get(0)?,
            repository_watch_id: row.get(1)?,
            adapter: row.get(2)?,
            target: row.get(3)?,
            policy: RepositoryDeliveryPolicy::parse(&policy).map_err(|_| {
                BrokerError::InvalidEnumValue {
                    field: "repository_delivery_subscriptions.policy",
                    value: policy.clone(),
                }
            })?,
            active: row.get(5)?,
            created_at: row.get(6)?,
            updated_at: row.get(7)?,
        })
    })())
}

pub(super) fn repository_outbox_from_row(
    row: &rusqlite::Row<'_>,
) -> RowResult<RepositoryDeliveryItem> {
    let status: String = row.get(3)?;
    Ok((|| {
        Ok(RepositoryDeliveryItem {
            schema_version: crate::DELIVERY_OUTBOX_SCHEMA_VERSION,
            id: row.get::<_, i64>(0)? + REPOSITORY_DELIVERY_ID_BASE,
            source: "repository".into(),
            subscription_id: row.get(1)?,
            event_id: row.get(2)?,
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
