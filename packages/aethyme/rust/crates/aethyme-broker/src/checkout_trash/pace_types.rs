//! How much the deleter needs and what the host reports.

use super::*;

/// How fast the deleter may unlink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeleterPace {
    /// The steady rate.
    Steady,
    /// The host is loaded: the floor rate.
    Floor,
    /// The trash is behind and the host is loaded (or at the memory warning
    /// level): the loaded catch-up rate.
    CatchupLoaded,
    /// The trash is behind and the host shows no pressure: the catch-up
    /// rate, the bounded maximum outside disk pressure.
    Catchup,
    /// The volume is below its headroom: as fast as the disk allows.
    Unpaced,
}

/// Why the deleter needs the pace it runs at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DrainNeed {
    /// The volume is below its headroom.
    DiskPressure,
    /// The trash is behind ([`TrashBacklog::behind`]).
    Backlog,
    /// Neither: the gentle steady pace.
    Gentle,
}

impl DrainNeed {
    pub(crate) const fn of(below_headroom: bool, behind: bool) -> Self {
        if below_headroom {
            Self::DiskPressure
        } else if behind {
            Self::Backlog
        } else {
            Self::Gentle
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::DiskPressure => "disk_pressure",
            Self::Backlog => "backlog",
            Self::Gentle => "gentle",
        }
    }
}

/// The host's pressure as the deleter reads it, from the signals the
/// unattended pacer already samples.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct HostPressure {
    /// One-minute load above the core count, or a pacer load or Linux I/O
    /// pressure signal.
    pub(crate) loaded: bool,
    /// Memory at the warning level (or a level that could not be read).
    pub(crate) memory_warning: bool,
    /// Memory at the critical level.
    pub(crate) memory_critical: bool,
}
