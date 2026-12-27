//! Stored strings for gate results and merge queue states.

use super::*;

text_enum!(GateStatus, "gate_results.status", {
    Pass => "pass",
    Fail => "fail",
    Cancelled => "cancelled",
    Error => "error",
});

text_enum!(GateFailureClass, "gate_results.failure_class", {
    TestFailure => "test_failure",
    BuildFailure => "build_failure",
    Environment => "environment",
    ResourceContention => "resource_contention",
    Timeout => "timeout",
    CachedPriorFail => "cached_prior_fail",
    Unknown => "unknown",
});

text_enum!(MergeStatus, "merge_queue.status", {
    Submitted => "submitted",
    Simulating => "simulating",
    Conflict => "conflict",
    Verified => "verified",
    Promoted => "promoted",
    ExternallyLanded => "externally_landed",
    Rejected => "rejected",
    Superseded => "superseded",
});
