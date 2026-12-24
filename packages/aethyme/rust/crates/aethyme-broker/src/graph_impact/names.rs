//! Names of contract status, confidence and lookup status.

use super::*;

impl GraphImpactContractStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Unavailable => "unavailable",
            Self::Stale => "stale",
        }
    }
}

impl GraphImpactConfidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Unknown => "unknown",
        }
    }
}

impl GraphImpactStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::GraphMissing => "graph_missing",
            Self::GraphStale => "graph_stale",
            Self::ProviderError => "provider_error",
        }
    }
}
