//! Environment phase names and allowed transitions.

use super::EnvironmentPhase;

impl EnvironmentPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Provisioning => "provisioning",
            Self::Starting => "starting",
            Self::Active => "active",
            Self::Stopping => "stopping",
            Self::Parked => "parked",
            Self::Waking => "waking",
            Self::Destroying => "destroying",
            Self::Destroyed => "destroyed",
            Self::Failed => "failed",
            Self::DestroyFailed => "destroy_failed",
            Self::Quarantined => "quarantined",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "planned" => Self::Planned,
            "provisioning" => Self::Provisioning,
            "starting" => Self::Starting,
            "active" => Self::Active,
            "stopping" => Self::Stopping,
            "parked" => Self::Parked,
            "waking" => Self::Waking,
            "destroying" => Self::Destroying,
            "destroyed" => Self::Destroyed,
            "failed" => Self::Failed,
            "destroy_failed" => Self::DestroyFailed,
            "quarantined" => Self::Quarantined,
            _ => return None,
        })
    }

    /// Topology only: whether `self` may directly follow `previous`. The
    /// caller still proves the evidence for the transition.
    pub fn may_follow(self, previous: Self) -> bool {
        use EnvironmentPhase::*;
        matches!(
            (previous, self),
            (Planned, Provisioning | Destroying | Destroyed)
                | (Provisioning, Starting | Parked | Failed | Destroying)
                // An `up` or a wake that was killed leaves its phase behind.
                // Destroy holds the operation lock, so it cannot meet a live one.
                | (Starting, Active | Stopping | Failed | Destroying)
                | (Active, Stopping | Destroying | Quarantined)
                | (Stopping, Parked | Destroying | Quarantined)
                | (Parked, Waking | Destroying)
                // A failed wake rolls back to parked; it never stays half-up.
                | (Waking, Active | Parked | Quarantined | Destroying)
                | (Failed, Provisioning | Destroying)
                | (Destroying, Destroyed | DestroyFailed)
                | (DestroyFailed, Destroying)
                | (Quarantined, Active | Parked | Destroying)
                // Re-creating a destroyed environment reuses its stable id.
                | (Destroyed, Planned)
        )
    }
}
