//! Entry point of the env command and its failure report.

use super::{ERROR_SCHEMA, Failure, USAGE, parse_options, run_plan, run_validate};
use crate::exit_status;
use serde_json::json;

pub fn run(args: &[String]) -> u8 {
    let Some((command, rest)) = args.split_first() else {
        print!("{USAGE}");
        return exit_status::USAGE;
    };
    // Help anywhere answers help and does nothing else, so the router can
    // pass any `env ... --help` line through unchanged.
    if command == "help"
        || args
            .iter()
            .take_while(|arg| *arg != "--")
            .any(|arg| arg == "-h" || arg == "--help")
    {
        print!("{USAGE}");
        return exit_status::SUCCESS;
    }
    if command == "exec" {
        return super::super::operate::run_exec(rest);
    }
    let options = match parse_options(command, rest) {
        Ok(options) => options,
        Err(failure) => return report(false, failure),
    };
    let json = options.json;
    let result = match command.as_str() {
        "validate" => run_validate(&options),
        "plan" => run_plan(&options),
        "status" => super::super::inspect::run_status(&options),
        "list" => super::super::inspect::run_list(&options),
        "history" => super::super::inspect::run_history(&options),
        "logs" => super::super::inspect::run_logs(&options),
        "supervise" => super::super::inspect::run_supervise(&options),
        "up" => super::super::operate::run_up(&options),
        "down" => super::super::operate::run_down(&options),
        "destroy" => super::super::operate::run_destroy(&options),
        "sweep" => super::super::operate::run_sweep(&options),
        "park" => super::super::operate::run_park(&options),
        "wake" => super::super::operate::run_wake(&options),
        "restart" => super::super::operate::run_restart(&options),
        "touch" => super::super::operate::run_touch(&options),
        "pin" => super::super::operate::run_pin(&options),
        "unpin" => super::super::operate::run_unpin(&options),
        "routes" => super::super::operate::run_routes(&options),
        "infer" => super::super::operate::run_infer(&options),
        "shared" => super::super::operate::run_shared(&options),
        "calibrate" => super::super::operate::run_calibrate(&options),
        "budgets" => super::super::operate::run_budgets(&options),
        "prebuild" => super::super::operate::run_prebuild(&options),
        "cache" => super::super::operate::run_cache(&options),
        other => Err(Failure {
            code: "unknown_subcommand",
            message: format!("unknown env subcommand {other:?}"),
            next_action: "run `aethyme env --help`".into(),
            exit: exit_status::USAGE,
        }),
    };
    match result {
        Ok((value, text, exit)) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                );
            } else {
                print!("{text}");
            }
            exit
        }
        Err(failure) => report(json, failure),
    }
}

fn report(json: bool, failure: Failure) -> u8 {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "schema": ERROR_SCHEMA,
                "code": failure.code,
                "message": failure.message,
                "next_action": failure.next_action,
            }))
            .unwrap_or_default()
        );
    } else {
        eprintln!("Error: {} ({})", failure.message, failure.code);
        eprintln!("next: {}", failure.next_action);
    }
    failure.exit
}
