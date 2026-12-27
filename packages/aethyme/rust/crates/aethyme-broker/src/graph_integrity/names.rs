//! Names of integrity statuses and verdicts.

use super::*;

impl GraphIntegrityStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Passed => "passed",
            Self::Stale => "stale",
            Self::Incompatible => "incompatible",
            Self::Error => "error",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "disabled" => Some(Self::Disabled),
            "passed" => Some(Self::Passed),
            "stale" => Some(Self::Stale),
            "incompatible" => Some(Self::Incompatible),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

impl GraphIntegrityVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Fresh => "fresh",
            Self::Stale => "stale",
            Self::Unknown => "unknown",
        }
    }
}

impl GraphIntegrityStatus {
    pub fn verdict(self) -> GraphIntegrityVerdict {
        match self {
            Self::Disabled => GraphIntegrityVerdict::Disabled,
            Self::Passed => GraphIntegrityVerdict::Fresh,
            Self::Stale => GraphIntegrityVerdict::Stale,
            Self::Incompatible | Self::Error => GraphIntegrityVerdict::Unknown,
        }
    }
}
