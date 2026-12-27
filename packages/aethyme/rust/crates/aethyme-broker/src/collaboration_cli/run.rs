//! Parsing options and running a command.

use super::*;

pub(super) struct Options {
    pub(super) repo: Option<PathBuf>,
    pub(super) rest: Vec<String>,
}

pub(super) fn options(args: &[String]) -> Result<Options, Failure> {
    let mut repo = None;
    let mut rest = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--json" => {}
            "--repo" => {
                let value = iter
                    .next()
                    .ok_or_else(|| Failure::usage("--repo needs a path"))?;
                repo = Some(PathBuf::from(value));
            }
            _ => rest.push(arg.clone()),
        }
    }
    Ok(Options { repo, rest })
}

/// Run `aethyme collab <args>`; returns the exit status.
pub fn run(args: &[String]) -> u8 {
    if args.is_empty() || args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{USAGE}");
        return exit_status::SUCCESS;
    }
    let json_requested = args.iter().any(|arg| arg == "--json");
    let command = command_name(args);
    match options(args).and_then(dispatch) {
        Ok((value, text)) => {
            if json_requested {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).expect("JSON values serialize")
                );
            } else {
                print!("{text}");
            }
            exit_status::SUCCESS
        }
        Err(failure) => {
            if json_requested {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "schema": ERROR_SCHEMA,
                        "command": command,
                        "code": failure.code,
                        "message": failure.message,
                        "next_action": failure.next_action,
                    }))
                    .expect("JSON values serialize")
                );
            } else {
                eprintln!("Error: {}", failure.message);
                if let Some(next) = &failure.next_action {
                    eprintln!("next: {next}");
                }
            }
            failure.exit
        }
    }
}

/// The subcommand verbs, for the error object's `command`: only known verbs,
/// read before the first flag, so no path or argument value is echoed.
pub(super) fn command_name(args: &[String]) -> String {
    const VERBS: &[&str] = &[
        "status",
        "enroll",
        "capture",
        "recover",
        "abort",
        "receipt",
        "gc",
        "plan",
        "apply",
        "resume",
        "context",
        "brief",
        "attach",
        "target",
        "budget",
        "verifier",
        "prepare",
        "configure",
        "objective",
        "project",
        "association",
        "contribution",
        "revise",
        "capture-notice",
        "ingest",
        "list",
        "revoke",
        "policy-id",
        "native-gates",
        "propose",
        "select",
        "hold",
        "run",
        "authority",
        "stop",
        "export",
        "handoff",
        "show",
        "dispatch",
        "sync",
        "resolution",
        "mark-dispatching",
        "mark-unknown",
        "packet",
        "input",
        "import",
    ];
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .take_while(|arg| !arg.starts_with('-'))
        .take(2)
        .collect();
    if words.is_empty() {
        return String::new();
    }
    if words.iter().all(|word| VERBS.contains(word)) {
        words.join(" ")
    } else {
        "unknown".into()
    }
}
