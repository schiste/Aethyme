//! Time budgets and reuse windows for scanning and sizing.

use super::*;

/// How long a whole-root plan may spend finding candidates before it stops
/// starting new worktrees and reports itself partial. The worktree in progress
/// when the budget runs out is finished, so discovery can overrun by one
/// worktree's walk (depth-limited, and never into a build directory). Measured
/// on the busiest repository (about 626 checkouts) an unbounded plan ran
/// 8-16+ minutes.
pub const WHOLE_ROOT_DISCOVERY_BUDGET: Duration = Duration::from_secs(60);

/// How long a whole-root plan may spend measuring candidate sizes in total,
/// including any wait for another whole-root plan to finish: one deadline
/// covers both. Sizes are what an operator reads, never what a confirmation
/// authorizes, so a plan that lists every candidate and sizes the largest
/// share it can is worth more than one that never returns.
pub const WHOLE_ROOT_SIZING_BUDGET: Duration = Duration::from_secs(20);

/// How often a plan that is measuring shares what it has measured so far, so
/// a budgeted plan that finds it running reuses those sizes instead of
/// waiting minutes for a `--full-scan` to finish.
pub const SIZE_CHECKPOINT_INTERVAL_MS: i64 = 5_000;

/// How old a measurement another whole-root plan saved may be and still be
/// shown instead of walking that directory again. Long enough to cover
/// several agents reacting to the same low-disk advice within a minute or
/// so; short enough that a build growing by gigabytes is not hidden for long.
/// Sizes never authorize anything, so a stale one costs accuracy, not safety.
pub const SIZE_REUSE_WINDOW_MS: i64 = 90_000;

/// A marker whose process start time cannot be read (an unsupported
/// platform) is trusted as live only for this long after it was written.
pub(super) const IN_FLIGHT_UNVERIFIED_MAX_AGE_MS: i64 = 10 * 60_000;

/// A point in time a budget runs out at, or none for an unbounded run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deadline(pub(super) Option<Instant>);

impl Deadline {
    /// `budget` from now; an unrepresentable instant is no deadline.
    pub fn after(budget: Duration) -> Self {
        Self(Instant::now().checked_add(budget))
    }

    pub fn never() -> Self {
        Self(None)
    }

    pub fn passed(&self) -> bool {
        self.0.is_some_and(|deadline| Instant::now() >= deadline)
    }
}
