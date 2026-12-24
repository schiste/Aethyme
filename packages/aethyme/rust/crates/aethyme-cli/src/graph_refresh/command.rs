//! `aethyme graph` subcommand dispatch.

use super::*;

pub(crate) fn handles(args: &[String]) -> bool {
    matches!(
        args.first().map(String::as_str),
        Some("status" | "units" | "materialize" | "refresh")
    )
}

pub(crate) fn run(args: &[String]) -> u8 {
    match run_inner(args) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("Error: {message}");
            1
        }
    }
}

fn run_inner(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("status") => {
            let repo = option_path(args, "--repo")?;
            let json = has_flag(args, "--json") || has_flag(args, "--json-output");
            let status = GraphStatusInspector::inspect(&repo)?;
            render_status(&status, json)?;
            // `graph status` is the command a gate or an agent runs to
            // decide whether graph commands are usable. Reporting
            // `healthy: false` and `action_required: true` while
            // exiting 0 let a scripted check pass on a broken graph —
            // the one command whose exit code matters most was the one
            // that always succeeded.
            //
            // `--json-output` keeps the historical always-zero contract
            // for consumers that parse the report; the human path now
            // reports health in its exit code.
            if !json && status.action_required {
                return Err(format!(
                    "graph is not healthy: fragments={:?} store={:?}; next: {}",
                    status.fragments.status, status.derived_store.status, status.next_action
                ));
            }
            Ok(())
        }
        Some("units") => {
            let repo = option_path(args, "--repo")?;
            let revision = optional_option(args, "--revision");
            let cursor = optional_option(args, "--cursor");
            let limit = optional_option(args, "--limit")
                .map(|value| {
                    value
                        .parse::<usize>()
                        .map_err(|_| "--limit must be a positive integer".to_string())
                })
                .transpose()?
                .unwrap_or(100);
            if limit == 0 {
                return Err("--limit must be a positive integer".into());
            }
            let page = read_units_page(&repo, revision, cursor, limit)?;
            if has_flag(args, "--json") || has_flag(args, "--json-output") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&page).map_err(|error| error.to_string())?
                );
            } else {
                render_units_text(&page);
            }
            Ok(())
        }
        Some("materialize") => {
            let repo = option_path(args, "--repo")?;
            let report = materialize(&repo)?;
            if has_flag(args, "--json") || has_flag(args, "--json-output") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
                );
            } else {
                println!(
                    "Graph store {:?} for {} at {} ({} files, {} ms)",
                    report.action,
                    report.canonical_repository,
                    short(&report.source_head),
                    report.file_count,
                    report.elapsed_ms
                );
                render_performance_text(&report.performance);
                render_cache_text(&report.cache);
            }
            Ok(())
        }
        Some("refresh") => match args.get(1).map(String::as_str) {
            Some("plan") => {
                let repo = option_path(args, "--repo")?;
                let json = has_flag(args, "--json") || has_flag(args, "--json-output");
                let diff = has_flag(args, "--diff");
                if json && diff {
                    return Err("--json and --diff are separate review surfaces".into());
                }
                let built = build_plan(&repo)?;
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&built.plan).map_err(|e| e.to_string())?
                    );
                } else {
                    render_plan_text(&built.plan);
                }
                if diff {
                    print!("{}", render_change_summary(&built.plan));
                }
                Ok(())
            }
            Some("execute") => {
                let repo = option_path(args, "--repo")?;
                let confirmation = required_option(args, "--confirm")?;
                let plan = execute(&repo, confirmation)?;
                if has_flag(args, "--json") || has_flag(args, "--json-output") {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&plan).map_err(|error| error.to_string())?
                    );
                } else {
                    println!(
                        "Graph refresh complete for {} at {} ({} fragment change(s)); derived store {:?}",
                        plan.canonical_repository,
                        short(&plan.source.head_sha),
                        plan.changes.len(),
                        plan.derived_store.action
                    );
                    render_performance_text(&plan.performance);
                    render_cache_text(&plan.cache);
                }
                Ok(())
            }
            Some("recover") => {
                let repo = option_path(args, "--repo")?;
                let digest = required_option(args, "--plan")?;
                recover(&repo, digest)?;
                println!("Graph refresh recovery completed for plan {digest}");
                Ok(())
            }
            _ => Err(
                "usage: aethyme graph refresh <plan|execute|recover> --repo <path> [--json|--diff]"
                    .into(),
            ),
        },
        _ => Err("usage: aethyme graph <status|units|materialize|refresh> --repo <path>".into()),
    }
}
