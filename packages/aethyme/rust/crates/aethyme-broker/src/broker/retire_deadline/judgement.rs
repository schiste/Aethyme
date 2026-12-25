//! One judgement against the deadline.

use super::*;

/// A checkout removed (or, in report-only mode, that would be removed) past
/// its deadline.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ForceRecord {
    pub(crate) age_ms: i64,
    pub(crate) at_ms: i64,
    /// The transient keep codes the deadline overrode.
    pub(crate) codes: Vec<String>,
}

/// The decision of one judgement against the deadline: whether the checkout
/// is past it, and which transient keeps it overrode.
#[derive(Debug)]
pub(in super::super) struct Deadline {
    pub(in super::super) age_ms: i64,
    pub(in super::super) past: bool,
    pub(in super::super) overridden: Vec<&'static str>,
    /// The closed session's leases are released just before the removal.
    pub(in super::super) release_leases: bool,
}

impl Deadline {
    /// The deadline of `session` at `now_ms`: `closed_at`, or
    /// `cleanup_completed_at` for the leftover folder of a cleaned session.
    /// A session with no recorded anchor is never past it.
    pub(in super::super) fn of(session: &Session, now_ms: i64) -> Self {
        let leftover = session.cleanup_state == crate::SessionCleanupState::Cleaned;
        let anchor = if leftover {
            session.cleanup_completed_at.or(session.closed_at)
        } else {
            session.closed_at
        };
        let age_ms = anchor.map_or(0, |anchor| now_ms.saturating_sub(anchor));
        Self {
            age_ms,
            past: anchor.is_some() && age_ms >= FORCE_AFTER_MS,
            overridden: Vec::new(),
            release_leases: false,
        }
    }

    /// A transient condition holds. Inside the window it keeps the checkout
    /// (`Some`); past the deadline it is overridden and recorded (`None`).
    pub(in super::super) fn transient(&mut self, code: &'static str) -> Option<RetireOutcome> {
        debug_assert_eq!(classify(code), CodeClass::Transient, "{code}");
        // The snapshot could not be written here: no deadline makes removal
        // without one acceptable.
        debug_assert!(!never_overridden(code), "{code} is never overridden");
        if self.past {
            if !self.overridden.contains(&code) {
                self.overridden.push(code);
            }
            None
        } else {
            Some(RetireOutcome::Kept(code))
        }
    }
}
