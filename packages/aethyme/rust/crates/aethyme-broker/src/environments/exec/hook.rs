//! Running a lifecycle hook under its timeout.

use super::{
    DriverError, HOOK_OUTPUT_LIMIT, HookOutcome, append_log, append_partial_output, command, io,
    log_tail, parse_receipt,
};
use crate::environments::logs::LogRun;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

/// Run one hook to completion. Output is appended to `log`; a non-zero exit,
/// a timeout or an invalid receipt is an error carrying the log tail.
pub fn run_hook(
    label: &str,
    text: &str,
    cwd: &Path,
    pass_env: &[String],
    vars: &BTreeMap<String, String>,
    log: &Path,
    timeout: Duration,
) -> Result<HookOutcome, DriverError> {
    run_hook_until(label, text, cwd, pass_env, vars, log, timeout, &mut || None)
}

/// [`run_hook`] that stops the hook's whole process group as soon as `stop`
/// returns a reason (polled about once a second).
#[allow(clippy::too_many_arguments)]
pub fn run_hook_until(
    label: &str,
    text: &str,
    cwd: &Path,
    pass_env: &[String],
    vars: &BTreeMap<String, String>,
    log: &Path,
    timeout: Duration,
    stop: &mut dyn FnMut() -> Option<String>,
) -> Result<HookOutcome, DriverError> {
    let mut command = command(text, cwd, pass_env, vars);
    // The start marker opens the run: `env logs --run last` selects from it,
    // and a failure points at its offset (#1522).
    let run = LogRun::next(log);
    append_log(log, &format!("[aethyme] {label}: started\n"));
    let mut reason = None;
    let mut partial = crate::bounded_output::PartialOutput::default();
    let outcome = crate::bounded_output::output_limited_in_owned_group_until(
        &mut command,
        timeout,
        HOOK_OUTPUT_LIMIT,
        &mut || {
            reason = stop();
            reason.is_some()
        },
        &mut partial,
    );
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            // Cleanup after a deadline or stop can itself fail (a process in
            // the hook's group outlived SIGKILL); the hook's output and the
            // failure still belong in the log.
            append_partial_output(log, label, &partial);
            append_log(log, &format!("[aethyme] {label}: {error}\n"));
            return Err(io(format!("run {label}"))(error));
        }
    };
    let Some(outcome) = outcome else {
        let reason = reason.unwrap_or_else(|| "stopped".into());
        append_partial_output(log, label, &partial);
        append_log(log, &format!("[aethyme] {label}: stopped: {reason}\n"));
        return Err(DriverError::Preempted {
            label: label.into(),
            reason,
        });
    };
    let output = match outcome {
        crate::bounded_output::LimitedOutput::Completed(output) => output,
        crate::bounded_output::LimitedOutput::Deadline => {
            append_partial_output(log, label, &partial);
            append_log(
                log,
                &format!(
                    "[aethyme] {label}: timed out after {}s\n",
                    timeout.as_secs()
                ),
            );
            return Err(DriverError::Timeout {
                label: label.into(),
                seconds: timeout.as_secs(),
                log: Some(run),
            });
        }
        crate::bounded_output::LimitedOutput::OutputLimit => {
            append_log(
                log,
                &format!("[aethyme] {label}: output exceeded {HOOK_OUTPUT_LIMIT} bytes\n"),
            );
            return Err(DriverError::HookFailed {
                label: label.into(),
                exit: "output limit".into(),
                tail: String::new(),
                log: Some(run),
            });
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    append_log(
        log,
        &format!("[aethyme] {label}: {}\n{stdout}{stderr}", output.status),
    );
    if !output.status.success() {
        return Err(DriverError::HookFailed {
            label: label.into(),
            exit: output.status.to_string(),
            tail: log_tail(log),
            log: Some(run),
        });
    }
    let receipt = parse_receipt(&stdout).map_err(|reason| DriverError::InvalidReceipt {
        label: label.into(),
        reason,
    })?;
    Ok(HookOutcome { receipt })
}
