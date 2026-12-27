//! Refusals for commands Windows does not support yet.

use super::*;

/// `aethyme collab` keeps its JSON contract here too: with `--json` the
/// refusal is an `aethyme.collab-error/experimental-v0` object on stdout,
/// exit 3 (refused), as on Unix.
pub(super) fn collab_unavailable(args: &[String]) -> ExitCode {
    let message = "aethyme collab needs the broker, which is not yet supported on Windows";
    if args.iter().any(|arg| arg == "--json") {
        println!(
            "{{\n  \"code\": \"unsupported_platform\",\n  \"command\": \"\",\n  \"message\": \"{message}\",\n  \"next_action\": \"run aethyme collab on macOS or Linux\",\n  \"schema\": \"aethyme.collab-error/experimental-v0\"\n}}"
        );
    } else {
        eprintln!("Error: {message}");
        eprintln!("next: run aethyme collab on macOS or Linux");
    }
    ExitCode::from(3)
}

/// `aethyme env` keeps its JSON contract on Windows: an
/// `aethyme.env-error/v1` refusal, exit 3, as on Unix.
pub(super) fn env_unavailable(args: &[String]) -> ExitCode {
    let message = "aethyme env needs the broker, which is not yet supported on Windows";
    if args.iter().any(|arg| arg == "--json") {
        println!(
            "{{\n  \"code\": \"unsupported_platform\",\n  \"message\": \"{message}\",\n  \"next_action\": \"run aethyme env on macOS or Linux\",\n  \"schema\": \"aethyme.env-error/v1\"\n}}"
        );
    } else {
        eprintln!("Error: {message}");
        eprintln!("next: run aethyme env on macOS or Linux");
    }
    ExitCode::from(3)
}

pub(super) fn broker_unavailable() -> ExitCode {
    eprintln!("aethyme: the broker is not yet supported on Windows");
    ExitCode::from(1)
}
