use super::*;

impl Listeners {
    /// The reason recorded when the server cannot be used.
    pub fn reason(&self) -> Option<String> {
        match self {
            Self::Ours | Self::None => None,
            Self::NotOurs => Some("listener_not_ours".into()),
            Self::NotLoopback => Some("not_loopback".into()),
            Self::Unverifiable(why) | Self::Inconsistent(why) => {
                Some(format!("listener_unverifiable:{why}"))
            }
        }
    }

    /// Ownership is unknown: nothing is proven wrong with the server.
    pub fn unproven(&self) -> bool {
        matches!(self, Self::Unverifiable(_) | Self::Inconsistent(_))
    }

    /// Unknown only because the two snapshots raced: looking again shortly
    /// may give a verdict. An `Unverifiable` listing (an empty `netstat`
    /// table, a missing or failing tool) stays so, and is never transient.
    pub fn transient(&self) -> bool {
        matches!(self, Self::Inconsistent(_))
    }
}
