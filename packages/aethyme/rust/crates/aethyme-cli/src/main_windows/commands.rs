//! The commands Windows supports.

use super::*;

pub(super) fn run_explore(args: &[String]) -> ExitCode {
    use aethyme_engine::explore_cli::{ExploreCliOutcome, run};
    match run(args) {
        ExploreCliOutcome::Done => ExitCode::SUCCESS,
        ExploreCliOutcome::BadUsage(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
        ExploreCliOutcome::Failed(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}

pub(super) fn run_graph(args: &[String]) -> ExitCode {
    if matches!(
        args.first().map(String::as_str),
        Some("status" | "units" | "materialize" | "refresh" | "impact")
    ) {
        eprintln!(
            "aethyme graph {} is not yet supported on Windows; native graph navigation is available",
            args[0]
        );
        return ExitCode::from(1);
    }
    match aethyme_engine::graph_cli::run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::from(error.exit_code())
        }
    }
}

pub(super) fn run_deploy(args: &[String]) -> ExitCode {
    if matches!(
        args.first().map(String::as_str),
        Some("plan" | "execute" | "bridge")
    ) {
        return broker_unavailable();
    }
    let mut action = "deploy";
    let mut repo = ".".to_string();
    let mut generated_only = false;
    let mut force = false;
    let mut index = 0;
    if args.first().is_some_and(|arg| arg == "verify") {
        action = "verify";
        index = 1;
    }
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        println!("Usage:");
        println!("  aethyme deploy --generated-only [--repo <path>] [--force]");
        println!("  aethyme deploy verify --generated-only [--repo <path>]");
        println!(
            "Generated-only deployment writes embedded repository guidance without broker enrollment."
        );
        return ExitCode::SUCCESS;
    }
    while index < args.len() {
        match args[index].as_str() {
            "--repo" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("aethyme deploy: --repo requires a directory");
                    return ExitCode::from(2);
                };
                repo = value.clone();
                index += 2;
            }
            "--generated-only" => {
                generated_only = true;
                index += 1;
            }
            "--force" if action == "deploy" => {
                force = true;
                index += 1;
            }
            "--local-only" | "--with-graph" | "--graph-repository" => {
                return broker_unavailable();
            }
            option => {
                eprintln!("aethyme deploy: unsupported Windows option or argument {option:?}");
                return ExitCode::from(2);
            }
        }
    }
    if !generated_only {
        return broker_unavailable();
    }

    let mut enhance_args = vec![action.to_string(), "--repo".to_string(), repo];
    if force {
        enhance_args.push("--force".to_string());
    }
    ExitCode::from(aethyme_enhance::cli::run(&enhance_args))
}
