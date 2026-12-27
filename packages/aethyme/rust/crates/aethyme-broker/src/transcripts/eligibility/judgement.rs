//! Whether a transcript may be archived, and why not.

use super::*;

/// The last-record rule: a record timestamped within the inactive days
/// keeps the transcript.
pub(crate) fn judge_record(
    now_ms: i64,
    record_ms: Option<i64>,
    inactive_days: u32,
) -> Result<(), SkipReason> {
    match record_ms {
        Some(record) if !inactive_long_enough(now_ms, record, inactive_days) => {
            Err(SkipReason::RecentRecord)
        }
        _ => Ok(()),
    }
}

/// Every rule except "not open".
pub(crate) fn judge_static(facts: &Facts<'_>) -> Result<(), SkipReason> {
    judge_age(facts.now_ms, facts.modified_ms, facts.inactive_days)?;
    judge_record(facts.now_ms, facts.record_ms, facts.inactive_days)?;
    match facts.linkage {
        Linkage::Unlinked => Ok(()),
        Linkage::Unreadable => Err(SkipReason::LinkageUnreadable),
        Linkage::Linked(sessions) => {
            let all_closed = sessions.iter().all(|session| {
                matches!(session.cleanup_state.as_deref(), Some("closed" | "cleaned"))
            });
            if !all_closed {
                return Err(SkipReason::SessionOpen);
            }
            for session in sessions {
                match session.checkout {
                    CheckoutState::Absent => {}
                    CheckoutState::Present => return Err(SkipReason::CheckoutPresent),
                    CheckoutState::Unknown => return Err(SkipReason::CheckoutUnknown),
                }
            }
            let recent_session = sessions.iter().any(|session| {
                session.last_activity_ms.is_some_and(|activity| {
                    !inactive_long_enough(facts.now_ms, activity, facts.inactive_days)
                })
            });
            if recent_session {
                return Err(SkipReason::RecentSessionActivity);
            }
            Ok(())
        }
    }
}

/// The "not open" rule.
pub(crate) fn judge_open(open: OpenState) -> Result<(), SkipReason> {
    match open {
        OpenState::Closed => Ok(()),
        OpenState::Open => Err(SkipReason::OpenByProcess),
        OpenState::Unknown => Err(SkipReason::OpenCheckUnavailable),
    }
}

/// The whole decision.
pub(crate) fn judge(facts: &Facts<'_>, open: OpenState) -> Result<(), SkipReason> {
    judge_static(facts)?;
    judge_open(open)
}
