//! Versioned task-lease values.

use super::*;

impl TaskLeaseHeartbeat {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Renewed => "renewed",
            Self::Current => "current",
            Self::Upgraded => "upgraded",
            Self::NotHolder => "not_holder",
            Self::LegacyProtected => "legacy_protected",
        }
    }
}

impl TaskLease {
    pub(crate) const fn current() -> Self {
        Self {
            version: TASK_LEASE_VERSION,
            duration_ms: TASK_LEASE_DURATION_MS,
        }
    }

    pub(crate) fn is_supported(self) -> bool {
        self.version == TASK_LEASE_VERSION && self.duration_ms == TASK_LEASE_DURATION_MS
    }
}
