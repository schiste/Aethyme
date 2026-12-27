//! What a gate run reports.

use super::*;

/// Outcome of running (or cache-resolving) one gate.
#[derive(Debug, serde::Serialize)]
pub struct GateRunOutcome {
    pub gate: String,
    /// Stored result row that produced or was reused for this outcome.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
    /// Full Git tree object id proven by this result.
    pub tree_hash: String,
    /// Digest of the command, triggers, cache policy, and resource profile.
    pub definition_hash: String,
    /// Execution profile that governs whether this result can be reused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_provenance: Option<crate::GateCacheProvenance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_lease: Option<GateResourceProvenance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_cache: Option<ManagedGateCacheProvenance>,
    /// The disposable broker database the command's children resolved; absent
    /// for a cache hit or a run refused before the command was prepared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broker_database: Option<crate::GateBrokerDatabase>,
    pub status: GateStatus,
    pub failure_class: Option<GateFailureClass>,
    pub cached: bool,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
    /// Time spent waiting for host-load admission, owner locks, host resources,
    /// and cache preparation.
    pub wait_duration_ms: Option<i64>,
    /// Time from command spawn until the first stdout/stderr byte appeared.
    pub first_output_ms: Option<i64>,
    /// Total stdout/stderr bytes observed, including bytes omitted from the bounded log.
    pub output_bytes: Option<i64>,
    pub log_path: Option<String>,
    /// Machine load and free disk around this execution; all `null` for a
    /// cache hit or a result recorded before the command stage.
    #[serde(flatten)]
    pub environment: GateEnvironment,
    /// The broker itself observed that this gate could not judge the change.
    /// Serialized only when true. See [`GateRunOutcome::is_host_fault`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub host_fault: bool,
    /// A completed vitest failure whose log also contains environment text.
    /// The stored row is never reused, and a rerun may differ. Serialized only
    /// when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub environment_text_test_failure: bool,
}

impl GateRunOutcome {
    /// Whether the *host*, not the change, stopped this gate from producing a
    /// verdict -- the only failures a submission may defer instead of reject.
    ///
    /// This is deliberately narrower than `failure_class`. That class is partly
    /// inferred from the command's own log, which is the change's test output:
    /// a deleted script reported as "command not found" is classified
    /// `Environment`, while timeout classification requires the broker's
    /// explicit deadline flag or the conventional exit code 124. Arbitrary
    /// test output such as "request timed out" is not enough. Deferring on the
    /// class would let a change be deferred forever, with the agent told to
    /// resubmit unchanged code. The flag is set only where the broker observed
    /// the fault itself: host resources were refused, the command never
    /// started (disk headroom, spawn failure, an invalidated broker database),
    /// the broker detected a host resource error or incomplete output capture,
    /// the command ran out of disk, or the broker's own deadline killed it for
    /// the first time on this tree. A second timeout on the same tree is a
    /// verdict, so a change that hangs is still rejected.
    pub fn is_host_fault(&self) -> bool {
        self.host_fault && self.status != GateStatus::Pass
    }
}

/// Whether the broker, rather than the command's output, shows that a gate run
/// could not judge the change. The command's log is consulted only for storage
/// exhaustion, which no test output plausibly fakes and which the broker
/// already treats as never a verdict (#222). Incomplete output capture is also
/// a broker-observed condition: a successful exit cannot be trusted when
/// descendants kept the output pipes open past the drain deadline.
pub(super) fn observed_host_fault(
    status: &Result<GateCommandOutcome, std::io::Error>,
    log_path: &Path,
) -> bool {
    match status {
        Err(_) => true,
        Ok(outcome)
            if outcome.resource_error.is_some()
                || outcome.capture_error.is_some()
                || outcome.timed_out =>
        {
            true
        }
        Ok(outcome) if outcome.exit_code.is_some_and(|code| code != 0) => {
            log_contains_any(log_path, &["no space left on device"])
        }
        Ok(_) => false,
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedGateCacheProvenance {
    pub key: String,
    pub max_bytes: u64,
    pub bytes_before: u64,
    pub bytes_after: Option<u64>,
    pub inodes_before: u64,
    pub inodes_after: Option<u64>,
    pub rotated_before_run: bool,
    /// Files of the tree under test whose mtime the broker advanced before
    /// the command ran, so Cargo rebuilds workspace members from this tree
    /// instead of reusing another worktree's artifacts (issue #391).
    pub sources_refreshed: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GateResourceProvenance {
    pub lease_id: String,
    pub generation: u64,
    pub expires_at: i64,
    pub allocations: Vec<crate::HostResourceAllocation>,
}

/// One ref update received from Git's `pre-push` hook protocol.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct PrePushUpdate {
    pub local_ref: String,
    pub local_sha: String,
    pub remote_ref: String,
    pub remote_sha: String,
}

/// Reviewed, read-only interpretation of a `pre-push` hook invocation.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct PrePushPlan {
    pub remote: String,
    pub pushed_sha: Option<String>,
    pub updates: Vec<PrePushUpdate>,
}

/// Result of the opt-in repository-owned pre-push adapter.
#[derive(Debug, serde::Serialize)]
pub struct PrePushReport {
    pub plan: PrePushPlan,
    pub gate_outcomes: Vec<GateRunOutcome>,
}

#[derive(Debug, thiserror::Error)]
pub enum PrePushValidationError {
    #[error(transparent)]
    Git(#[from] crate::GitError),
    #[error(
        "pre-push received no ref updates on stdin; invoke this command from a Git pre-push hook"
    )]
    NoUpdates,
    #[error(
        "invalid pre-push update on line {line}; expected <local-ref> <local-sha> <remote-ref> <remote-sha>"
    )]
    MalformedUpdate { line: usize },
    #[error("pre-push cannot prove multiple different local tips in one checkout: {shas}")]
    MultipleTips { shas: String },
    #[error(
        "pre-push local tip {pushed_sha} is not this checkout's HEAD {head_sha}; run validation from a clean worktree checked out at the pushed tip"
    )]
    TipNotHead {
        pushed_sha: String,
        head_sha: String,
    },
    #[error(
        "pre-push requires a clean checkout so evidence matches the pushed commit; dirty paths: {paths}"
    )]
    DirtyCheckout { paths: String },
}
