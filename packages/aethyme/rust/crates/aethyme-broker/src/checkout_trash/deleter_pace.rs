//! The unlink rate for a host and a need.

use super::*;

impl DeleterPace {
    /// The pace for a volume that is (or is not) below its headroom on a
    /// host that is (or is not) loaded, with the trash not behind. Memory
    /// pressure is deliberately not an input: unlinking frees page cache
    /// rather than using memory.
    pub(crate) const fn for_host(below_headroom: bool, loaded: bool) -> Self {
        if below_headroom {
            Self::Unpaced
        } else if loaded {
            Self::Floor
        } else {
            Self::Steady
        }
    }

    /// The pace for `need` on a host under `host` pressure. Below the
    /// headroom it is unpaced and with no backlog it is the gentle pace of
    /// [`Self::for_host`]. Behind, it rises to the catch-up rate, held to the
    /// loaded catch-up rate under load or at the memory warning level, and
    /// to the floor at critical memory pressure.
    pub(crate) const fn for_need(need: DrainNeed, host: HostPressure) -> Self {
        match need {
            DrainNeed::DiskPressure => Self::Unpaced,
            DrainNeed::Gentle => Self::for_host(false, host.loaded),
            DrainNeed::Backlog => {
                if host.memory_critical {
                    Self::Floor
                } else if host.loaded || host.memory_warning {
                    Self::CatchupLoaded
                } else {
                    Self::Catchup
                }
            }
        }
    }

    pub(crate) const fn unlinks_per_second(self) -> Option<u32> {
        match self {
            Self::Steady => Some(DELETER_STEADY_UNLINKS_PER_SECOND),
            Self::Floor => Some(DELETER_FLOOR_UNLINKS_PER_SECOND),
            Self::CatchupLoaded => Some(DELETER_CATCHUP_LOADED_UNLINKS_PER_SECOND),
            Self::Catchup => Some(DELETER_CATCHUP_UNLINKS_PER_SECOND),
            Self::Unpaced => None,
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Steady => "steady",
            Self::Floor => "floor",
            Self::CatchupLoaded => "catchup_loaded",
            Self::Catchup => "catchup",
            Self::Unpaced => "unpaced",
        }
    }
}
