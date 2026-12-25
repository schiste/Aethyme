//! Naming a version drift status.

use super::*;

impl VersionDriftStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::BehindIntegration => "behind integration",
            Self::ReleaseBehindIntegration => "release behind integration",
            Self::AheadOfIntegration => "ahead of integration",
            Self::NotAethymeSource => "not aethyme source",
            Self::Unknown => "unknown",
        }
    }

    pub fn is_drift(self) -> bool {
        matches!(
            self,
            Self::BehindIntegration | Self::ReleaseBehindIntegration
        )
    }
}
