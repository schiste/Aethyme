//! `record-wrapper-invocation`.

use super::*;

// ── telemetry ───────────────────────────────────────────────────────────────

/// Best-effort ledger note for hook arg-parse failures: the deployed
/// hooks call this command behind `>/dev/null 2>&1 || true`, so a usage
/// error would otherwise vanish without a trace (plan Phase 3 risk).
fn log_wrapper_arg_failure(rest: &[String], message: &str) {
    let Some(repo) = rest
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
    else {
        return;
    };
    let mut payload = Value::object();
    payload.set("error", Value::str(message));
    payload.set(
        "argv",
        Value::Array(rest.iter().map(|a| Value::str(a.clone())).collect()),
    );
    let _ = telemetry::append_event(&repo, "wrapper.invocation-error", payload);
}

pub(in crate::repo_cli) fn run_record_wrapper_invocation(rest: &[String]) -> u8 {
    let parsed = match parse_args(rest, &[], &["--wrapper", "--detail"]) {
        Ok(parsed) => parsed,
        Err(message) => {
            log_wrapper_arg_failure(rest, &message);
            return usage_error(&message);
        }
    };
    let repo = match require_repo_dir(&parsed) {
        Ok(repo) => repo,
        Err(message) => {
            log_wrapper_arg_failure(rest, &message);
            return usage_error(&message);
        }
    };
    let Some(wrapper_name) = parsed.last_option("--wrapper") else {
        let message = "Missing option '--wrapper'.";
        log_wrapper_arg_failure(rest, message);
        return usage_error(message);
    };
    let mut details = Value::object();
    for item in parsed.option_values("--detail") {
        let Some((key, value)) = item.split_once('=') else {
            continue;
        };
        details.set(key, Value::str(value));
    }
    let details = if details.truthy() {
        Some(details)
    } else {
        None
    };
    match telemetry::record_wrapper_invocation(&repo, wrapper_name, details) {
        Ok(()) => 0,
        Err(message) => runtime_error(&message),
    }
}
