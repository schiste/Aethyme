//! Names of recommendation kinds.

use super::*;

impl RecommendationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RepeatedMergeConflict => "repeated_merge_conflict",
            Self::SessionPassMergedFail => "session_pass_merged_fail",
            Self::RepeatedInfrastructureFailure => "repeated_infrastructure_failure",
            Self::SlowGate => "slow_gate",
            Self::RepeatedCacheBypass => "repeated_cache_bypass",
            Self::OutOfLeaseWrites => "out_of_lease_writes",
            Self::UntrackedRuntimeArtifacts => "untracked_runtime_artifacts",
            Self::ResourceContention => "resource_contention",
            Self::LeaseExpiration => "lease_expiration",
        }
    }
}
