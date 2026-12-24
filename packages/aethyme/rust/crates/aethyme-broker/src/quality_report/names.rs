//! Names of report sources, statuses and routes.

use super::*;

impl QualityReportSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Ci => "ci",
            Self::Queue => "queue",
        }
    }
}

impl QualityReportStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Failed => "failed",
            Self::Unavailable => "unavailable",
            Self::Stale => "stale",
            Self::Malformed => "malformed",
        }
    }

    pub(super) fn is_neutral(self) -> bool {
        !matches!(self, Self::Complete)
    }
}

impl QualityReportRoute {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FastTrack => "fast-track",
            Self::Affected => "affected",
            Self::Standard => "standard",
            Self::FullSuite => "full-suite",
        }
    }
}
