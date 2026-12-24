//! When to search for transcripts again, and what known links keep.

use super::*;

pub(super) fn full_discovery_due(index: &Index, now_ms: i64) -> bool {
    let interval_ms = i64::try_from(FULL_DISCOVERY_INTERVAL.as_millis()).unwrap_or(i64::MAX);
    index
        .meta(META_LAST_FULL_DISCOVERY)
        .ok()
        .flatten()
        .and_then(|value| value.parse::<i64>().ok())
        .is_none_or(|last| now_ms < last || now_ms.saturating_sub(last) >= interval_ms)
}

/// The reason the links already in the index keep this transcript, if they
/// do. More links can only add such a reason, never remove one, so the
/// verdict needs no link discovery. `None` decides nothing.
pub(super) fn kept_by_known_links(
    index: &Index,
    databases: &mut BrokerDbs,
    transcript: &Transcript,
    now_ms: i64,
    inactive_days: u32,
) -> Option<SkipReason> {
    let links = index
        .links_for(transcript.agent_session_id.as_deref(), &transcript.path)
        .ok()?;
    let linkage = databases.linkage(&links);
    let facts = Facts {
        now_ms,
        modified_ms: transcript.modified_ms,
        record_ms: None,
        inactive_days,
        linkage: &linkage,
    };
    eligibility::judge_static(&facts).err().filter(|reason| {
        matches!(
            reason,
            SkipReason::SessionOpen
                | SkipReason::CheckoutPresent
                | SkipReason::CheckoutUnknown
                | SkipReason::RecentSessionActivity
        )
    })
}
