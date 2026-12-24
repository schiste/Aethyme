//! Rendering a command error.

use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ErrorRendering {
    Json(String),
    Text(String),
    Diagnostic(String),
}

pub fn json_requested(args: &[String]) -> bool {
    let mut args = args.iter();
    while let Some(argument) = args.next() {
        if argument == "--" {
            break;
        }
        if VALUE_FLAGS.contains(&argument.as_str()) {
            args.next();
            continue;
        }
        if matches!(argument.as_str(), "--json" | "--json-output") {
            return true;
        }
    }
    false
}

fn render_cli_error(
    args: &[String],
    code: u8,
    message: &str,
    output_attempted: bool,
) -> ErrorRendering {
    if json_requested(args) {
        if output_attempted {
            // Keep an already-started report as the only stdout document,
            // while preserving the failure reason and any recovery handoff.
            // This also covers a partial stdout write, where appending a
            // second JSON value could not repair the first one.
            return ErrorRendering::Diagnostic(message.to_string());
        }
        let mut error = serde_json::json!({
            "code": code,
            "message": message,
        });
        // A refusal with a structured next step (a closed session whose
        // checkout must be restored first) carries it as data.
        if let Some(action) = crate::session_auto_close::take_refusal_action() {
            error["action"] = action;
        }
        ErrorRendering::Json(
            serde_json::json!({
                "schema": "aethyme.broker-error/v1",
                "error": error,
            })
            .to_string(),
        )
    } else {
        ErrorRendering::Text(message.to_string())
    }
}

pub(super) fn emit_cli_error(rendering: ErrorRendering) {
    match rendering {
        ErrorRendering::Json(json) => out!("{}", json),
        ErrorRendering::Text(message) => eprintln!("Error: {message}"),
        ErrorRendering::Diagnostic(message) => eprintln!("Error: {message}"),
    }
}

pub(super) fn error_output_for_command(
    args: &[String],
    code: u8,
    message: &str,
    output_attempted: bool,
) -> (u8, ErrorRendering) {
    (
        code,
        render_cli_error(args, code, message, output_attempted),
    )
}
