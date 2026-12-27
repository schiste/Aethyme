//! Sharing reads across the router preflight and status.

use super::*;

/// Share setup reads across the router preflight and routine status dispatch.
/// Only ordinary compact/summary observation is eligible; audits and mutations
/// retain fresh reads and their established initialization paths.
pub fn with_status_read_context<T>(args: &[String], operation: impl FnOnce() -> T) -> T {
    let args = if args.first().map(String::as_str) == Some("broker") {
        &args[1..]
    } else {
        args
    };
    if routine_status(args) {
        crate::status_reads::with_context(operation)
    } else {
        operation()
    }
}

pub(super) fn routine_status(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("status") && {
        let mut index = 1;
        let mut valid = true;
        while index < args.len() {
            if args[index] == "--session" {
                index += 1;
                valid &= args.get(index).is_some_and(|id| id.parse::<i64>().is_ok());
            } else if args[index] == "--since-revision" {
                index += 1;
                valid &= args.get(index).is_some();
            } else {
                valid &= matches!(
                    args[index].as_str(),
                    "--json" | "--json-output" | "--summary" | "--compact"
                );
            }
            index += 1;
        }
        // Compact is the default form, text and JSON alike; only `--full`
        // and `--refresh` (refused above as unknown here) leave the
        // routine path.
        valid
    }
}

/// Dispatch an internal command with the router-selected compatibility mode.
pub fn run_resolved_with_mode(args: &[String], mode: CompatibilityMode) -> u8 {
    with_status_read_context(args, || run_with_status_context(args, mode))
}

fn run_with_status_context(args: &[String], mode: CompatibilityMode) -> u8 {
    let before = crate::cli_output::snapshot();
    let code = run_resolved_with_mode_inner(args, mode);
    crate::cli_output::exit_code_after_output(before, code)
}
