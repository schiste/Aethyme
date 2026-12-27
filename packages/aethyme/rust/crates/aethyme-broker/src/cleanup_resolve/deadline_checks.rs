//! Archive deadlines and the staging reserve.

use super::*;

/// The portable mode field is intentionally absent where Unix mode bits are
/// unavailable. Never guess a mode on another platform.
pub(super) fn check_archive_deadline(deadline: Option<Instant>, label: &str) -> Result<(), String> {
    if effective_archive_deadline(deadline).is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(format!("{label} exceeded its bounded background deadline"));
    }
    Ok(())
}

pub(super) fn check_archive_deadline_io(deadline: Option<Instant>) -> std::io::Result<()> {
    if effective_archive_deadline(deadline).is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "bounded archive operation deadline expired",
        ));
    }
    Ok(())
}

pub(super) fn ensure_auto_retirement_staging_reserve(
    deadline: Option<Instant>,
    session_id: i64,
) -> Result<(), BrokerOpError> {
    if deadline.is_some_and(|deadline| {
        deadline.saturating_duration_since(Instant::now()) < AUTO_COMPACTION_STAGING_RESERVE
    }) {
        return Err(BrokerOpError::CleanupResolveRefused {
            id: session_id,
            reason: "automatic retirement reached its bounded staging reserve; retry in a later background pass".into(),
        });
    }
    Ok(())
}

pub(super) fn effective_archive_deadline(deadline: Option<Instant>) -> Option<Instant> {
    match (deadline, crate::git::active_git_deadline()) {
        (Some(explicit), Some(active)) => Some(explicit.min(active)),
        (Some(explicit), None) => Some(explicit),
        (None, Some(active)) => Some(active),
        (None, None) => None,
    }
}
