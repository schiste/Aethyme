//! How hard the migration may work now.

use super::*;

/// How hard the migration may use the disks right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationLane {
    /// No foreground work on either volume and memory not critical: an
    /// ordinary process's disk priority, unpaced, the backlog budget.
    Ordinary,
    /// Foreground work, critical memory pressure or a destination volume
    /// below its free floor: the worker's throttled disk policy, paced,
    /// [`MIGRATION_BUDGET`].
    Throttled,
}

impl MigrationLane {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ordinary => "ordinary",
            Self::Throttled => "throttled",
        }
    }

    /// The most archives one pass moves in this lane.
    pub(super) fn cap(self) -> usize {
        match self {
            Self::Ordinary => MIGRATIONS_PER_ORDINARY_PASS,
            Self::Throttled => MIGRATIONS_PER_PASS,
        }
    }

    /// The pause after each archive: none in the ordinary lane, where the
    /// lane itself is read again between archives.
    pub(super) fn pace(self, pace: Duration) -> Duration {
        match self {
            Self::Ordinary => Duration::ZERO,
            Self::Throttled => pace,
        }
    }
}

/// The lane for what the host does now: ordinary only while no foreground
/// run writes to the source or destination volume, memory is not critical
/// and the destination volume is not below its free floor (filling a volume
/// short of space at full speed competes with whatever else needs it).
pub fn migration_lane(
    foreground_active: bool,
    memory_critical: bool,
    destination_below_floor: bool,
) -> MigrationLane {
    if foreground_active || memory_critical || destination_below_floor {
        MigrationLane::Throttled
    } else {
        MigrationLane::Ordinary
    }
}
