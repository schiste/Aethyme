//! Authority, target and native gate errors.

use super::*;

pub(super) fn authority_error(error: authority::AuthorityError) -> Failure {
    let code = match &error {
        authority::AuthorityError::Frozen => "authority_frozen",
        authority::AuthorityError::Stale => "stale_epoch",
        authority::AuthorityError::Invalid(_) => "invalid_authority",
        authority::AuthorityError::Io(_) => "io",
        authority::AuthorityError::Sqlite(_) => "sqlite",
        _ => "failed",
    };
    Failure::domain(code, error.to_string())
}

pub(in super::super) fn target_error(error: target::TargetError) -> Failure {
    if let target::TargetError::Authority(error) = error {
        return authority_error(error);
    }
    let code = match &error {
        target::TargetError::Invalid(_) => "invalid_target",
        target::TargetError::ControllerBusy => "controller_busy",
        target::TargetError::Unauthorized => "issuer_mismatch",
        target::TargetError::Missing => "target_missing",
        target::TargetError::Frozen => "target_frozen",
        target::TargetError::Transition { .. } => "invalid_transition",
        target::TargetError::StaleVersion => "stale_version",
        target::TargetError::VerificationUnavailable => "unsupported_profile",
        target::TargetError::Released => "released_revision",
        target::TargetError::SelectionRefused { .. } => "selection_refused",
        target::TargetError::Io(_) => "io",
        target::TargetError::Sqlite(_) => "sqlite",
        _ => "failed",
    };
    Failure::domain(code, error.to_string())
}

pub(super) fn native_gate_error(error: crate::native_gates::NativeGateError) -> Failure {
    use crate::native_gates::NativeGateError;
    match error {
        NativeGateError::Target(error) => target_error(error),
        NativeGateError::Sqlite(error) => sqlite(error),
        NativeGateError::Io(error) => io(error),
        NativeGateError::Mismatch => Failure::refused(
            "native_job_missing",
            "native job does not exist for this appointed target",
            "list native jobs for the current target and inspect the exact job ID",
        ),
        NativeGateError::RootsReleased => Failure::refused(
            "native_job_roots_released",
            "native job roots were released and the history is not dispatchable",
            "inspect the retained job status; do not retry a released job",
        ),
        NativeGateError::Unknown => Failure::refused(
            "native_job_unknown",
            "native job state changed during the operation",
            "inspect the exact job status before taking further action",
        ),
        error => Failure::domain("native_gate", error.to_string()),
    }
}
