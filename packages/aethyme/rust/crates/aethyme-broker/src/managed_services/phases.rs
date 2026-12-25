//! Transitions and names of a managed service phase.

use super::*;

impl ManagedServicePhase {
    /// Topology only. The store/controller must separately verify the evidence
    /// for the transition; this method is never a permission to dispatch.
    pub fn may_follow(self, previous: Self) -> bool {
        use ManagedServicePhase::*;
        matches!(
            (previous, self),
            (Intent, AdmissionPending | Settled)
                | (AdmissionPending, Admitted | Settled)
                | (Admitted, CreatePending | Removed)
                | (CreatePending, Created)
                | (Created, StartPending | RemovalPending)
                | (StartPending, Running | RemovalPending)
                | (Running, RemovalPending)
                | (RemovalPending, Removed)
                | (Removed, Settled)
        )
    }

    pub fn retains_worktree(self) -> bool {
        self != Self::Settled
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Intent => "intent",
            Self::AdmissionPending => "admission_pending",
            Self::Admitted => "admitted",
            Self::CreatePending => "create_pending",
            Self::Created => "created",
            Self::StartPending => "start_pending",
            Self::Running => "running",
            Self::RemovalPending => "removal_pending",
            Self::Removed => "removed",
            Self::Settled => "settled",
        }
    }
}
