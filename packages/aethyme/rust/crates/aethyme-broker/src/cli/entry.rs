//! The public entry points.

use super::*;

pub fn run(args: &[String]) -> u8 {
    run_with_mode(args, CompatibilityMode::Normal)
}

pub fn run_with_mode(args: &[String], mode: CompatibilityMode) -> u8 {
    let before = crate::cli_output::snapshot();
    let code = run_with_mode_inner(args, mode);
    crate::cli_output::exit_code_after_output(before, code)
}

fn run_with_mode_inner(args: &[String], mode: CompatibilityMode) -> u8 {
    let resolved = resolve(args);
    if let Some(refusal) = &resolved.refusal {
        return report_dispatch_error(args, crate::exit_status::USAGE, refusal);
    }
    // Help is answered before anything opens the broker or records a metric:
    // asking what a command does must never do any of it (Phase 4, P4.3).
    if wants_help(args) {
        return match help_text(args) {
            Some(text) => {
                out!("{}", text.trim_end());
                0
            }
            None => report_dispatch_error(
                args,
                crate::exit_status::USAGE,
                &format!(
                    "unknown broker subcommand {:?} — see aethyme broker --help",
                    args.iter()
                        .find(|arg| !arg.starts_with('-'))
                        .map(String::as_str)
                        .unwrap_or_default()
                ),
            ),
        };
    }
    if resolved.args.is_empty() {
        let text = if args.is_empty() {
            surface::public_help()
        } else {
            surface::advanced_help()
        };
        eprint!("{text}");
        return crate::exit_status::USAGE;
    }
    run_resolved_with_mode(&resolved.args, mode)
}

/// Dispatch an internal command produced by `resolve`, for trusted in-process
/// callers that have already applied the public-surface checks.
pub fn run_resolved(args: &[String]) -> u8 {
    run_resolved_with_mode(args, CompatibilityMode::Normal)
}
