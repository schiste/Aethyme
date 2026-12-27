//! The `host-janitor` command.

use super::*;

/// `aethyme storage janitor ...`
pub fn cli(args: &[String]) -> u8 {
    let json_output = args.iter().any(|arg| arg == "--json");
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{USAGE}");
        return crate::exit_status::SUCCESS;
    }
    let Some(host_state) = crate::host_state::default_host_state_dir() else {
        eprintln!("Error: the host state directory cannot be resolved");
        return crate::exit_status::ENVIRONMENT;
    };
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    match args.first().map(String::as_str) {
        Some("plan") | Some("run") => {
            let plan = args[0] == "plan";
            let mode = if plan {
                Mode::Plan
            } else if flag("--dry-run") {
                Mode::DryRun
            } else {
                Mode::Apply
            };
            let scheduled = flag("--scheduled");
            if scheduled
                && mode == Mode::Apply
                && let Err(error) = service::verify_scheduled_tick()
            {
                let message = format!("refused service tick: {error}");
                record_error(&host_state, &message);
                eprintln!("Error: {message}");
                return crate::exit_status::REFUSED;
            }
            match production_pass(&host_state, mode, scheduled) {
                Ok(report) => {
                    if json_output {
                        print_json(&pass_json(&report));
                    } else {
                        print_pass(&report);
                    }
                    crate::exit_status::SUCCESS
                }
                Err(PassError::Busy(message)) => {
                    eprintln!("another janitor pass is running: {message}");
                    if scheduled {
                        crate::exit_status::SUCCESS
                    } else {
                        crate::exit_status::REFUSED
                    }
                }
                Err(PassError::Failed(message)) => {
                    if mode == Mode::Apply {
                        record_error(&host_state, &message);
                    }
                    eprintln!("Error: {message}");
                    crate::exit_status::FAILED
                }
            }
        }
        Some("status") => status(&host_state, json_output),
        Some("service") => service::cli(&args[1..]),
        None | Some("help") => {
            print!("{USAGE}");
            if args.is_empty() {
                crate::exit_status::USAGE
            } else {
                crate::exit_status::SUCCESS
            }
        }
        Some(other) => {
            eprintln!("Error: unknown janitor command {other:?}\n\n{USAGE}");
            crate::exit_status::USAGE
        }
    }
}
