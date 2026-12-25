//! The I/O switch and the deadlines of a migration.

use super::*;

/// Which process disk policy the migration should switch to, if any:
/// `Some(true)` raise to an ordinary process's, `Some(false)` drop back to
/// the throttle, `None` leave it. Only a process that was throttled when the
/// migration began (the detached worker on macOS) is ever switched: any
/// other policy (an operator's `storage run` on Linux, an unknown platform)
/// is its own and stays.
pub fn migration_io_switch(
    base_policy: &str,
    raised_now: bool,
    lane: MigrationLane,
) -> Option<bool> {
    let raise = lane == MigrationLane::Ordinary;
    (base_policy == "throttle" && raised_now != raise).then_some(raise)
}

/// When a pass stops migrating, by lane, both from the start of the pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationDeadlines {
    pub throttled: Instant,
    pub ordinary: Instant,
}

impl MigrationDeadlines {
    /// From `started`: [`MIGRATION_BUDGET`] and [`MIGRATION_BACKLOG_BUDGET`].
    pub fn starting(started: Instant) -> Self {
        Self {
            throttled: started + MIGRATION_BUDGET,
            ordinary: started + MIGRATION_BACKLOG_BUDGET,
        }
    }

    /// One deadline whatever the lane.
    pub fn fixed(deadline: Instant) -> Self {
        Self {
            throttled: deadline,
            ordinary: deadline,
        }
    }

    pub(super) fn of(self, lane: MigrationLane) -> Instant {
        match lane {
            MigrationLane::Ordinary => self.ordinary,
            MigrationLane::Throttled => self.throttled,
        }
    }
}
