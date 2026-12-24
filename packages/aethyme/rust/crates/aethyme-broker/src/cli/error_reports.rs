//! Reporting a command or router error.

use super::*;

pub(super) fn report_command_error(
    args: &[String],
    code: u8,
    message: &str,
    output_attempted: bool,
) -> u8 {
    let before = crate::cli_output::snapshot();
    let (code, rendering) = error_output_for_command(args, code, message, output_attempted);
    emit_cli_error(rendering);
    crate::cli_output::exit_code_after_output(before, code)
}

/// Render an error raised by router preflight before broker dispatch.
/// The JSON form is a standalone, versioned error envelope.
pub fn report_dispatch_error(args: &[String], code: u8, message: &str) -> u8 {
    report_command_error(args, code, message, false)
}
