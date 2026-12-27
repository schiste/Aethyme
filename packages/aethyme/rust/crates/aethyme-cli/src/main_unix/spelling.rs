//! Current spellings, removed aliases and self-update.

use super::*;

/// Translate current broker spellings and refuse removed aliases before
/// compatibility policy or command dispatch.
///
/// The broker line is resolved exactly once, here, to the command the broker
/// will dispatch, so the compatibility preflight classifies that command. A
/// line resolution refuses (a public verb under `advanced`) never runs.
pub(super) fn resolve_spelling(args: Vec<String>) -> Result<Vec<String>, ExitCode> {
    match args[0].as_str() {
        "broker" => {
            let resolved = aethyme_broker::cli::resolve(&args[1..]);
            if let Some(refusal) = &resolved.refusal {
                let code = aethyme_broker::cli::report_dispatch_error(&args, 2, refusal);
                return Err(ExitCode::from(code));
            }
            if resolved.args.is_empty() {
                return Ok(args);
            }
            Ok(std::iter::once("broker".to_string())
                .chain(resolved.args)
                .collect())
        }
        "readiness" => {
            let message = aethyme_broker::cli::removed_spelling_message(
                "aethyme readiness",
                "aethyme broker status readiness",
            );
            let code = aethyme_broker::cli::report_dispatch_error(&args, 2, &message);
            Err(ExitCode::from(code))
        }
        "enhance" => match args.get(1).map(String::as_str) {
            Some("deploy") => {
                let message = aethyme_broker::cli::removed_spelling_message(
                    "aethyme enhance deploy",
                    "aethyme deploy --generated-only",
                );
                let code = aethyme_broker::cli::report_dispatch_error(&args, 2, &message);
                Err(ExitCode::from(code))
            }
            Some("verify") => {
                let message = aethyme_broker::cli::removed_spelling_message(
                    "aethyme enhance verify",
                    "aethyme deploy verify --generated-only",
                );
                let code = aethyme_broker::cli::report_dispatch_error(&args, 2, &message);
                Err(ExitCode::from(code))
            }
            _ => Ok(args),
        },
        _ => Ok(args),
    }
}

/// `aethyme self-update <args>` is `aethyme update apply <args>`.
pub(super) fn self_update_args(args: &[String]) -> Vec<String> {
    std::iter::once("apply".to_string())
        .chain(args.iter().cloned())
        .collect()
}
