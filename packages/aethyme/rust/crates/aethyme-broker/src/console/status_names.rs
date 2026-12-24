//! Names of checkout states and stale reasons.

use super::*;

impl ConsoleCheckoutStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Missing => "missing",
            Self::Unknown => "unknown",
        }
    }
}

impl ConsoleStaleReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorktreeMissing => "worktree_missing",
            Self::HolderGone => "holder_gone",
            Self::LeaseExpired => "lease_expired",
        }
    }
}

impl ConsoleHealth {
    pub fn is_stale(&self) -> bool {
        !self.stale_reasons.is_empty()
    }
}
