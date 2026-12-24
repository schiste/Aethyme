//! Payloads for cache bypasses, misses and gate trust.

use super::*;

pub fn gate_cache_bypassed_payload(gate: &str, tree: &str) -> String {
    json!({ "gate": gate, "tree": tree }).to_string()
}

/// Why a cacheable gate ran instead of reusing a verdict. A closed set: the
/// payload carries the gate name and tree hash like its sibling events, and
/// nothing that identifies a path, session, branch or task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateCacheMissReason {
    /// The indexed lookup returned no reusable row. This covers both "no
    /// verdict stored for this tree, definition and profile" and "a stored
    /// verdict that is not reusable" (cleared, or a failure other than a test
    /// failure); telling those apart would need a second query.
    NoReusableVerdict,
    /// The execution profile could not be fully captured, so no lookup ran.
    ProfileIncomplete,
}

impl GateCacheMissReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoReusableVerdict => "no_reusable_verdict",
            Self::ProfileIncomplete => "profile_incomplete",
        }
    }
}

pub fn gate_cache_missed_payload(gate: &str, tree: &str, reason: GateCacheMissReason) -> String {
    json!({ "gate": gate, "tree": tree, "reason": reason.as_str() }).to_string()
}

pub fn gate_policy_trust_payload(policy_sha256: &str, source: &str) -> String {
    json!({ "policy_sha256": policy_sha256, "source": source }).to_string()
}
