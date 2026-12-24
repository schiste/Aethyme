//! `aethyme deploy` arguments and usage.

use super::*;

pub(super) fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut action = Action::Deploy;
    let mut repo = PathBuf::from(".");
    let mut force = false;
    let mut generated_only = false;
    let mut local_only = false;
    let mut with_graph = false;
    let mut graph_repository = None;
    let mut index = 0;
    match args.first().map(String::as_str) {
        Some("verify") => {
            action = Action::Verify;
            index += 1;
        }
        Some("bridge") => {
            action = Action::Bridge;
            index += 1;
        }
        _ => {}
    }
    while index < args.len() {
        match args[index].as_str() {
            "--repo" => {
                let value = args.get(index + 1).ok_or("--repo requires a directory")?;
                repo = PathBuf::from(value);
                index += 2;
            }
            "--force" if action == Action::Deploy => {
                force = true;
                index += 1;
            }
            "--generated-only" if action != Action::Bridge => {
                generated_only = true;
                index += 1;
            }
            "--local-only" if action != Action::Bridge => {
                local_only = true;
                index += 1;
            }
            "--with-graph" if action == Action::Deploy => {
                with_graph = true;
                index += 1;
            }
            "--graph-repository" if action == Action::Deploy => {
                let value = args
                    .get(index + 1)
                    .ok_or("--graph-repository requires owner/name")?;
                graph_repository = Some(value.clone());
                index += 2;
            }
            option if option.starts_with('-') => {
                return Err(format!("unknown option {option}"));
            }
            value => return Err(format!("unexpected argument {value}")),
        }
    }
    if graph_repository.is_some() && !with_graph {
        return Err("--graph-repository requires --with-graph".into());
    }
    if generated_only && (local_only || with_graph || graph_repository.is_some()) {
        return Err(
            "--generated-only cannot be combined with --local-only or graph options".into(),
        );
    }
    Ok(Options {
        action,
        repo,
        force,
        generated_only,
        local_only,
        with_graph,
        graph_repository,
    })
}

pub(super) fn print_usage() {
    println!("Usage:");
    println!("  aethyme deploy plan [--repo <path>] [--diff|--json]");
    println!("  aethyme deploy execute [--repo <path>] --confirm <plan-sha256> [--json]");
    println!(
        "  aethyme deploy [--repo <path>] [--force] [--generated-only] [--with-graph [--graph-repository <owner/name>]]"
    );
    println!("  aethyme deploy bridge [--repo <path>]");
    println!("  aethyme deploy --local-only [--repo <path>] [--force]");
    println!("  aethyme deploy verify [--repo <path>] [--local-only|--generated-only]");
}

pub(super) fn in_repo(repo: &Path, operation: impl FnOnce() -> u8) -> u8 {
    let original = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("aethyme deploy: resolve current directory: {error}");
            return 1;
        }
    };
    if let Err(error) = std::env::set_current_dir(repo) {
        eprintln!("aethyme deploy: enter {}: {error}", repo.display());
        return 1;
    }
    let code = operation();
    if let Err(error) = std::env::set_current_dir(&original) {
        eprintln!(
            "aethyme deploy: restore current directory {}: {error}",
            original.display()
        );
        return 1;
    }
    code
}
