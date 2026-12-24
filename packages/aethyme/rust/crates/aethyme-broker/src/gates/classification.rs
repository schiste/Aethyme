//! Classifying a gate result.

use super::*;

pub(super) struct GateClassification {
    pub(super) status: GateStatus,
    pub(super) failure_class: Option<GateFailureClass>,
    pub(super) exit_code: Option<i64>,
    /// Decided once, here, so recording never depends on reading the log again.
    pub(super) environment_text_test_failure: bool,
}

/// Classify a run, and settle environment text in the log of a vitest run.
///
/// Only an ordinary exit 1, the code vitest fails with, that would be an
/// environment error is looked at, so every other fault keeps its class.
pub(super) fn classify_gate_run(
    command: &str,
    log_path: &Path,
    status: Result<GateCommandOutcome, std::io::Error>,
) -> GateClassification {
    let ordinary_failure = status.as_ref().is_ok_and(|outcome| {
        outcome.exit_code == Some(1)
            && !outcome.timed_out
            && outcome.resource_error.is_none()
            && outcome.capture_error.is_none()
    });
    let (status, failure_class, exit_code) = classify_gate_result(command, log_path, status);
    let environment_text_test_failure =
        ordinary_failure && failure_class == Some(GateFailureClass::Environment) && {
            let _span = crate::phase_telemetry::span("gate_vitest_summary_parse");
            vitest_summary::complete_failure(log_path)
        };
    let (status, failure_class) = if environment_text_test_failure {
        (GateStatus::Fail, Some(GateFailureClass::TestFailure))
    } else {
        (status, failure_class)
    };
    GateClassification {
        status,
        failure_class,
        exit_code,
        environment_text_test_failure,
    }
}

pub(super) fn classify_gate_result(
    command: &str,
    log_path: &Path,
    status: Result<GateCommandOutcome, std::io::Error>,
) -> (GateStatus, Option<GateFailureClass>, Option<i64>) {
    match status {
        Ok(GateCommandOutcome {
            timed_out: true,
            exit_code,
            resource_error: None,
            ..
        }) => (
            GateStatus::Error,
            Some(GateFailureClass::Timeout),
            exit_code.map(i64::from),
        ),
        Ok(GateCommandOutcome {
            capture_error: Some(_),
            resource_error: None,
            exit_code,
            ..
        }) => (
            GateStatus::Error,
            Some(GateFailureClass::Environment),
            exit_code.map(i64::from),
        ),
        Ok(GateCommandOutcome {
            exit_code,
            resource_error: Some(error),
            ..
        }) => {
            let _ = append_gate_log(log_path, &format!("aethyme host resource error: {error}\n"));
            (
                GateStatus::Error,
                Some(GateFailureClass::ResourceContention),
                exit_code.map(i64::from),
            )
        }
        Ok(GateCommandOutcome {
            exit_code: Some(0),
            resource_error: None,
            ..
        }) => (GateStatus::Pass, None, Some(0)),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if code == 124 => (
            GateStatus::Error,
            Some(GateFailureClass::Timeout),
            Some(code as i64),
        ),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if is_resource_contention_error(command, log_path) => (
            GateStatus::Error,
            Some(GateFailureClass::ResourceContention),
            Some(code as i64),
        ),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if code == 126
            && !has_environment_error_diagnostic(log_path)
            && complete_tap_failure(log_path) =>
        {
            (
                GateStatus::Fail,
                Some(GateFailureClass::TestFailure),
                Some(code as i64),
            )
        }
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if is_environment_error(code, log_path) => (
            GateStatus::Error,
            Some(GateFailureClass::Environment),
            Some(code as i64),
        ),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if is_build_failure(command, log_path) => (
            GateStatus::Fail,
            Some(GateFailureClass::BuildFailure),
            Some(code as i64),
        ),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) => (
            GateStatus::Fail,
            Some(GateFailureClass::TestFailure),
            Some(code as i64),
        ),
        // Killed by a signal (cancellation, OOM, operator kill): not a
        // verdict on the code. Recording a conclusive fail here poisons
        // the tree-hash cache — if the same tree recurs, the cached
        // "fail" rejects a submission without ever running the gate.
        Ok(GateCommandOutcome {
            exit_code: None,
            resource_error: None,
            ..
        }) => (GateStatus::Cancelled, None, None),
        // The gate never started, so nothing wrote to the log and the only
        // account of why is `error` itself. Discarding it is what made #167's
        // headroom refusal unreachable: the message was composed, returned,
        // and dropped, leaving an operator with an empty log and a verdict
        // that named no cause. `write_gate_diagnostic` rather than
        // `append_gate_log` because the refusal is raised *before* the log
        // file is created, so an append-only write would lose the same message
        // a second time.
        Err(error) => {
            let class = match error.kind() {
                // Not a different condition from the `resource_error` arm
                // above, just one detected early enough to refuse instead of
                // letting the build discover it as link failures.
                std::io::ErrorKind::StorageFull => GateFailureClass::ResourceContention,
                _ => GateFailureClass::Environment,
            };
            let what = if error
                .get_ref()
                .is_some_and(|inner| inner.is::<HostBrokerDatabaseChanged>())
            {
                "invalidated this gate"
            } else {
                "could not start this gate"
            };
            let _ = write_gate_diagnostic(log_path, &format!("aethyme {what}: {error}\n"));
            (GateStatus::Error, Some(class), None)
        }
    }
}

pub(super) fn cached_failure_class(status: GateStatus) -> Option<GateFailureClass> {
    match status {
        GateStatus::Fail => Some(GateFailureClass::CachedPriorFail),
        _ => None,
    }
}
