//! Reducing commands and failure classes to safe forms.

use super::*;

pub(super) fn safe_command_surface(surface: &str) -> bool {
    surface.starts_with("broker.")
        && surface.len() <= 80
        && surface
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'.' || byte == b'-')
}

pub(super) fn safe_failure_class(class: &str) -> bool {
    !class.is_empty()
        && class.len() <= 64
        && class
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
}

pub(super) fn compare_failure_candidates(
    left: &FailureCandidate,
    right: &FailureCandidate,
) -> Ordering {
    left.recorded_at
        .cmp(&right.recorded_at)
        .then_with(|| left.source_rank.cmp(&right.source_rank))
        .then_with(|| left.stable_key.cmp(&right.stable_key))
}

pub(super) fn operation_failed(operation: &CoordinatedOperation) -> bool {
    operation.exit_code.is_some_and(|code| code != 0)
        || matches!(
            operation.status,
            OperationStatus::Failed
                | OperationStatus::OutcomeUnknown
                | OperationStatus::ReconciledFailed
        )
}
