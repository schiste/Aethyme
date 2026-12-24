//! Names of verdicts and refusal classes.

use super::*;

impl ReviewVerdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::ChangesRequested => "changes_requested",
            Self::Commented => "commented",
        }
    }

    /// Parse the stable CLI/database spelling. Provider-native aliases are
    /// accepted at the boundary and normalized to the shared vocabulary.
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "pass" | "passed" | "approve" | "approved" => Self::Pass,
            "fail" | "failed" | "reject" | "rejected" => Self::Fail,
            "changes_requested" | "request_changes" => Self::ChangesRequested,
            "commented" | "comment" => Self::Commented,
            _ => return None,
        })
    }
}

impl RefusalClass {
    pub fn label(self) -> &'static str {
        match self {
            Self::QuotaExhausted => "quota_exhausted",
            Self::RateLimited => "rate_limited",
            Self::ProviderError => "provider_error",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "quota_exhausted" => Some(Self::QuotaExhausted),
            "rate_limited" => Some(Self::RateLimited),
            "provider_error" => Some(Self::ProviderError),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}
