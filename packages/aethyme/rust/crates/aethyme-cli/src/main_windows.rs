// Phase 1 Windows CLI. This deliberately links no broker modules: the broker
// remains unavailable until its Windows coordination and IPC design lands.
use std::env;
use std::process::ExitCode;

#[path = "main_windows/commands.rs"]
mod commands;
#[path = "main_windows/unavailable.rs"]
mod unavailable;
use commands::{run_deploy, run_explore, run_graph};
use unavailable::{broker_unavailable, collab_unavailable, env_unavailable};

fn main() -> ExitCode {
    aethyme_engine::build_identity::install(
        env!("AETHYME_GIT_REVISION"),
        env!("AETHYME_GIT_COMMIT"),
    );
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        print_help();
        return ExitCode::from(2);
    };
    if matches!(command, "-h" | "--help") {
        print_help();
        return ExitCode::SUCCESS;
    }
    if matches!(command, "-V" | "--version") {
        print_version();
        return ExitCode::SUCCESS;
    }

    match command {
        "collab" => collab_unavailable(&args[1..]),
        "env" => env_unavailable(&args[1..]),
        "broker" | "certify" | "init" | "hook" | "plugin" | "update" | "self-update"
        | "upgrade" => broker_unavailable(),
        "knowledge" => ExitCode::from(aethyme_engine::knowledge_service::run(&args[1..])),
        "explore" => run_explore(&args[1..]),
        "graph" => run_graph(&args[1..]),
        "deploy" => run_deploy(&args[1..]),
        other => {
            eprintln!(
                "Error: unsupported command {other:?} on Windows; supported commands are explore, graph navigation, and generated-only deploy"
            );
            ExitCode::from(2)
        }
    }
}

fn print_help() {
    println!("aethyme — repository navigation and generated policy deployment");
    println!();
    println!("Windows x64 phase 1:");
    println!("  aethyme explore --request <text> [--repo <path>] [--format brief|answer-json]");
    println!("  aethyme graph <navigation-command> ...");
    println!("  aethyme deploy [--generated-only] [--repo <path>] [--force]");
    println!();
    println!("Broker commands are not yet supported on Windows.");
    println!("Run aethyme graph --help for the native graph navigation commands.");
}

fn print_version() {
    println!(
        "aethyme {} build_date={}",
        aethyme_engine::build_identity::current(),
        env!("AETHYME_BUILD_DATE")
    );
}
