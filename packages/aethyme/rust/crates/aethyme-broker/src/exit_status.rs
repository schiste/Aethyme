//! Process exit codes for `aethyme broker`.
//!
//! Agents drive the broker and branch on how a command ended. A single
//! "exit 1 for everything" made a policy refusal, a failed gate, and a remote
//! write whose outcome is unknown look alike, and `submit --json` exited 0 even
//! when it rejected. Each code below names one outcome a caller acts on
//! differently; anything not classified stays `FAILED` (1), as before.

use crate::{BrokerOpError, MergeStatus};

/// The command did what it was asked.
pub const SUCCESS: u8 = 0;
/// An unclassified failure: the pre-existing meaning of a non-zero exit.
pub const FAILED: u8 = 1;
/// The command line itself was wrong; see `--help`.
pub const USAGE: u8 = 2;
/// A policy, lease, confirmation or state precondition refused the request.
/// Nothing was changed; fix the precondition, then retry.
pub const REFUSED: u8 = 3;
/// Verification ran and did not pass (a gate or graph integrity check).
pub const VERIFICATION_FAILED: u8 = 4;
/// A remote write may or may not have happened. Inspect external state and
/// reconcile; never retry blindly.
pub const OUTCOME_UNKNOWN: u8 = 5;
/// The host could not run the command: a missing tool, path or remote base,
/// an I/O failure outside the broker's control, or a host-wide resource that
/// stayed busy for the whole wait budget.
pub const ENVIRONMENT: u8 = 6;
/// `leases wait`: the holder was gone past the stale grace and the broker
/// granted the release (#359). The path is free, as with `SUCCESS`
/// (released), but nobody let go of it.
pub const LEASE_WAIT_GRANTED: u8 = 10;
/// `leases wait`: the holder declined the release request.
pub const LEASE_WAIT_DECLINED: u8 = 11;
/// `leases wait`: the path was still held when `--timeout` ran out.
pub const LEASE_WAIT_TIMED_OUT: u8 = 12;
/// `leases wait`: the requester session closed while the holder still held
/// the path, cancelling the release request.
pub const LEASE_WAIT_CANCELLED: u8 = 13;

/// The exit code for a broker error, by what the caller should do next.
pub fn for_broker_error(error: &BrokerOpError) -> u8 {
    use BrokerOpError as E;
    match error {
        E::CoordinatedOperationTimedOut { .. } => OUTCOME_UNKNOWN,
        // A read changed nothing; what did not answer was the provider or the
        // host, so the next step is the environment, not reconciliation.
        E::ReadOperationTimedOut { .. } | E::PrePushHookTimedOut { .. } => ENVIRONMENT,
        // A git killed at its deadline judged nothing: the host, a remote or
        // a lock is wedged, so the next step is to look at the environment.
        E::Git(crate::GitError::TimedOut { .. }) => ENVIRONMENT,
        E::GraphIntegrityRejected { .. }
        | E::ExposureVerificationFailed { .. }
        | E::ShipVerificationMismatch { .. } => VERIFICATION_FAILED,
        E::Spawn { .. }
        | E::OperationSpawn { .. }
        | E::OperationIo { .. }
        | E::AdvisoryProjectionIo { .. }
        | E::WorktreeRootUnavailable { .. }
        | E::StartBaseUnavailable { .. }
        | E::UpstreamRefNotFound { .. }
        | E::RepresentationUnavailable { .. }
        | E::MainReconcileUnavailable { .. }
        | E::LeaseClaimPreparationTimedOut { .. }
        | E::ExposurePlanUnavailable { .. }
        | E::ShipPlanUnavailable { .. }
        | E::ShipDeliveryUnavailable { .. }
        | E::ShipRemoteBaseUnavailable { .. } => ENVIRONMENT,
        E::DuplicatePendingOperation { .. }
        | E::CoordinatedLockBusy { .. }
        | E::AdmissionTimedOut { .. }
        | E::DirtyWorktree { .. }
        | E::CleanupArtifactUseRetained { .. }
        | E::CleanupSessionNotTerminal { .. }
        | E::WorktreeInUseByLiveSession { .. }
        | E::SessionHeldByAnotherAgent { .. }
        | E::CleanupConfirmationNotSha256
        | E::CleanupConfirmationMismatch { .. }
        | E::GcConfirmationNotSha256
        | E::GcConfirmationMismatch { .. }
        | E::GcResumeConfirmationMismatch { .. }
        | E::GcAbandonConfirmationMismatch { .. }
        | E::GcJournalAbandonRefused { .. }
        | E::GcLocked { .. }
        | E::UnsafeRepairPlan { .. }
        | E::RepairNotApplicable { .. }
        | E::UnsafeCheckpointRecovery { .. }
        | E::CheckpointConfirmationNotSha256
        | E::CheckpointConfirmationMismatch { .. }
        | E::CheckpointPreservationRefConflict { .. }
        | E::InvalidReconciliationResolution { .. }
        | E::ReconciliationRecoveryRequired { .. }
        | E::ReviewRequiresPullRequestHead { .. }
        | E::NestedWorktreePath { .. }
        | E::RepositoryContract { .. }
        | E::OwnershipClaimHeld { .. }
        | E::InvalidOwnershipClaim { .. }
        | E::InvalidLeasePath { .. }
        | E::OwnershipViolation { .. }
        | E::CapturedHeadMoved { .. }
        | E::SubmissionHistoryViewMoved { .. }
        | E::InvalidCoordinatedOperation { .. }
        | E::ClosedSessionOperation { .. }
        | E::SessionRepositoryMismatch { .. }
        | E::CoordinatedOperationBlocked { .. }
        | E::UnsafeSubmissionPlan { .. }
        | E::UnsupportedSubmissionCommit { .. }
        | E::ExposurePlanUnsafe { .. }
        | E::ExposureConfirmationNotSha256
        | E::ExposureConfirmationMismatch { .. }
        | E::ExposureRemoteMoved { .. }
        | E::ShipEntryNotPromoted { .. }
        | E::ShipEntryNotOnIntegration { .. }
        | E::ShipPublicationPolicy { .. }
        | E::ShipConfirmationNotFullSha
        | E::ShipConfirmationMismatch { .. }
        | E::ReconciliationConfirmationRequired { .. }
        | E::ReconciliationConfirmationNotSha256
        | E::ReconciliationConfirmationMismatch { .. }
        | E::ShipRemoteMoved { .. }
        | E::ShipNonFastForward { .. }
        | E::ShipLocalMainUnsafe { .. }
        | E::SessionExistsForWorktree { .. }
        | E::AdoptMainCheckoutRefused { .. }
        | E::ReuseSyncRequiresReuse
        | E::ReuseSyncDirty { .. }
        | E::ReuseSyncNotFastForward { .. }
        | E::GatePolicyUntrusted { .. }
        | E::SessionPushRefused { .. }
        | E::LeaseRequestRefused { .. }
        | E::SessionSyncRefused { .. }
        | E::GuardedExecTimeoutRequiresSupervision { .. } => REFUSED,
        // A host-wide resource (the shared preparation cache) stayed busy for
        // the whole wait budget: nothing ran, and retrying later is the remedy.
        // Any other refusal (a dead holder to reconcile, a capacity-policy
        // mismatch) needs its precondition fixed first.
        // Every host install slot stayed busy for the wait budget: retrying
        // later is the remedy. A refusal waiting cannot resolve needs a fix.
        E::Preparation(crate::PreparationError::InstallSlotUnavailable { timed_out, .. }) => {
            if *timed_out {
                ENVIRONMENT
            } else {
                REFUSED
            }
        }
        E::Preparation(crate::PreparationError::HostResource(
            crate::HostResourceError::Conflict { code, .. },
        )) => {
            if code == "resource_contention" {
                ENVIRONMENT
            } else {
                REFUSED
            }
        }
        _ => FAILED,
    }
}

/// The stable `outcome_reason` code for a typed broker error: its variant
/// name in snake case, one wrapped enum level deep (`Git(TimedOut {..})` is
/// `git_timed_out`). Only the identifiers of the type are read, never a
/// field value, so the set is bounded by the enum's variants and a path, id
/// or message can not reach a metrics row.
pub fn reason_for_broker_error(error: &BrokerOpError) -> String {
    variant_reason(&format!("{error:?}"))
}

fn variant_reason(debug: &str) -> String {
    fn ident(text: &str) -> &str {
        let end = text
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(text.len());
        &text[..end]
    }
    fn snake(name: &str) -> String {
        let mut out = String::new();
        for (index, c) in name.chars().enumerate() {
            if c.is_ascii_uppercase() {
                if index > 0 {
                    out.push('_');
                }
                out.push(c.to_ascii_lowercase());
            } else {
                out.push(c);
            }
        }
        out
    }
    let outer = ident(debug);
    let mut reason = snake(outer);
    if let Some(rest) = debug[outer.len()..].strip_prefix('(') {
        let inner = ident(rest);
        if inner.starts_with(|c: char| c.is_ascii_uppercase())
            && !matches!(inner, "Some" | "None" | "Ok" | "Err")
        {
            reason.push('_');
            reason.push_str(&snake(inner));
        }
    }
    reason.truncate(64);
    if reason.is_empty() {
        "unclassified".into()
    } else {
        reason
    }
}

/// The reason code for a non-success exit that no typed error classified:
/// the exit class itself, so a row never lacks one.
pub fn fallback_reason_for_exit(exit: u8) -> &'static str {
    match exit {
        USAGE => "usage",
        REFUSED => "refused_unclassified",
        VERIFICATION_FAILED => "verification_failed",
        OUTCOME_UNKNOWN => "outcome_unknown_unclassified",
        ENVIRONMENT => "environment_unclassified",
        _ => "failed_unclassified",
    }
}

/// Whether every failing gate failed because the host could not run it
/// (low disk, lock or resource contention, environment) rather than because
/// the code failed. An empty set is not: a graph-integrity rejection has no
/// gate outcomes and did judge the tree.
pub fn failures_are_environmental<'a>(classes: impl IntoIterator<Item = Option<&'a str>>) -> bool {
    let mut any = false;
    for class in classes {
        any = true;
        if !matches!(class, Some("resource_contention" | "environment")) {
            return false;
        }
    }
    any
}

/// The exit code for a finished submission. Only a conflict or a rejection
/// is non-zero; a queued or verify-only outcome is the command succeeding.
/// A rejection whose failing gates never ran for host reasons is ENVIRONMENT,
/// not VERIFICATION_FAILED: the code was not judged, so "fix the code" is the
/// wrong next step.
pub fn for_submission(status: MergeStatus, gates: &[crate::gates::GateRunOutcome]) -> u8 {
    match status {
        MergeStatus::Conflict => REFUSED,
        MergeStatus::Rejected
            if failures_are_environmental(
                gates
                    .iter()
                    .filter(|gate| gate.status != crate::GateStatus::Pass)
                    .map(|gate| gate.failure_class.map(|class| class.as_str())),
            ) =>
        {
            ENVIRONMENT
        }
        MergeStatus::Rejected => VERIFICATION_FAILED,
        _ => SUCCESS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_come_from_variant_names_never_field_values() {
        let refused = BrokerOpError::GuardedExecTimeoutRequiresSupervision {
            session_id: 42,
            reason: "/secret/path task text".into(),
        };
        assert_eq!(
            reason_for_broker_error(&refused),
            "guarded_exec_timeout_requires_supervision"
        );
        let timed_out = BrokerOpError::Git(crate::GitError::timed_out_before_start(
            "fetch /secret",
            None,
            std::time::Duration::ZERO,
        ));
        assert_eq!(reason_for_broker_error(&timed_out), "git_timed_out");
        assert_eq!(variant_reason("Plain(\"/x\")"), "plain");
        assert_eq!(fallback_reason_for_exit(REFUSED), "refused_unclassified");
    }

    #[test]
    fn codes_are_distinct() {
        let codes = [
            SUCCESS,
            FAILED,
            USAGE,
            REFUSED,
            VERIFICATION_FAILED,
            OUTCOME_UNKNOWN,
            ENVIRONMENT,
        ];
        let unique: std::collections::BTreeSet<_> = codes.iter().collect();
        assert_eq!(unique.len(), codes.len());
    }

    #[test]
    fn pre_push_hook_timeout_reports_known_failure() {
        let error = BrokerOpError::PrePushHookTimedOut {
            operation_id: 7,
            repository: "fixture".into(),
            budget: "1m".into(),
        };
        assert_eq!(for_broker_error(&error), ENVIRONMENT);
        assert!(error.to_string().contains("no update was sent"));
    }

    #[test]
    fn a_timed_out_git_is_an_environment_failure_and_other_git_errors_are_not() {
        let timed_out = BrokerOpError::Git(crate::GitError::timed_out_before_start(
            "fetch origin",
            None,
            std::time::Duration::ZERO,
        ));
        assert_eq!(for_broker_error(&timed_out), ENVIRONMENT);
        let failed = BrokerOpError::Git(crate::GitError::Git {
            args: "fetch origin".to_string(),
            stderr: "fatal: bad".to_string(),
        });
        assert_eq!(for_broker_error(&failed), FAILED);
        assert_eq!(
            for_broker_error(&BrokerOpError::LeaseClaimPreparationTimedOut { budget_ms: 30_000 }),
            ENVIRONMENT
        );
    }

    #[test]
    fn host_resource_refusals_during_preparation_are_classified() {
        let conflict = |code: &str| {
            BrokerOpError::Preparation(crate::PreparationError::HostResource(
                crate::HostResourceError::Conflict {
                    code: code.into(),
                    message: "preparation_cache: exclusive key is held by lease x".into(),
                    conflicts: Vec::new(),
                },
            ))
        };
        assert_eq!(
            for_broker_error(&conflict("resource_contention")),
            ENVIRONMENT
        );
        assert_eq!(for_broker_error(&conflict("orphaned_holder")), REFUSED);
        assert_eq!(
            for_broker_error(&conflict("capacity_policy_mismatch")),
            REFUSED
        );
    }

    #[test]
    fn guarded_exec_timeout_refusal_is_a_policy_refusal() {
        let error = BrokerOpError::GuardedExecTimeoutRequiresSupervision {
            session_id: 42,
            reason: "terminal mode".into(),
        };
        assert_eq!(for_broker_error(&error), REFUSED);
    }

    #[test]
    fn a_submission_is_non_zero_only_when_it_did_not_pass() {
        assert_eq!(for_submission(MergeStatus::Promoted, &[]), SUCCESS);
        assert_eq!(for_submission(MergeStatus::Verified, &[]), SUCCESS);
        assert_eq!(for_submission(MergeStatus::Conflict, &[]), REFUSED);
        // A graph-integrity rejection has no gate outcomes and did judge the tree.
        assert_eq!(
            for_submission(MergeStatus::Rejected, &[]),
            VERIFICATION_FAILED
        );
    }

    #[test]
    fn only_host_failures_count_as_environmental() {
        assert!(failures_are_environmental([Some("resource_contention")]));
        assert!(failures_are_environmental([
            Some("environment"),
            Some("resource_contention")
        ]));
        assert!(!failures_are_environmental([
            Some("resource_contention"),
            Some("test_failure")
        ]));
        assert!(!failures_are_environmental([None]));
        assert!(!failures_are_environmental(
            std::iter::empty::<Option<&str>>()
        ));
    }
}
