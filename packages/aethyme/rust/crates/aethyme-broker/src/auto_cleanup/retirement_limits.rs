//! Keys and limits of the session-retirement lanes.

use super::*;

pub(super) const SESSION_RETIREMENT_CURSOR_KEY: &str = "auto_cleanup.session_retirement_cursor";

pub(super) const SESSION_RETIREMENT_CURSOR_VERSION: u32 = 1;

pub(super) const SESSION_RETIREMENT_PAGE_SIZE: usize = 128;

/// A landed proof that alone exhausts a pass this long is passed over for the
/// rest of the lap instead of holding the retirement cursor.
pub(super) const LANDED_SEARCH_HOLD_LIMIT: Duration = Duration::from_secs(10);

/// Meta key naming the session a pass left the retirement cursor on because
/// its landed proof ran out of budget. The next pass judges it once more and
/// then moves on whatever the answer, so one session never holds every later
/// session back for more than one pass.
pub(super) const SESSION_RETIREMENT_BUDGET_HOLD_KEY: &str =
    "auto_cleanup.session_retirement_budget_hold";

/// Meta key: sessions whose landed proof ran out of budget (JSON: session id
/// to consecutive exhaustions and the time until which it is not asked).
pub(super) const LANDED_BUDGET_BACKOFF_KEY: &str = "auto_cleanup.landed_budget_backoff";

pub(super) const LANDED_BUDGET_BACKOFF_BASE_MS: i64 = 3_600_000;

pub(super) const LANDED_BUDGET_BACKOFF_MAX_MS: i64 = 24 * 3_600_000;

pub(super) const LANDED_BUDGET_BACKOFF_MAX_ENTRIES: usize = 4_096;

/// Meta key of [`NotDueMemo`]: when each session the abandonment window kept
/// for recent activity can first be due.
pub(super) const SESSION_RETIREMENT_NOT_DUE_KEY: &str = "auto_cleanup.session_retirement_not_due";

/// Entries the not-due memo keeps at most (the nearest due times win).
pub(super) const SESSION_RETIREMENT_NOT_DUE_MAX: usize = 4096;
