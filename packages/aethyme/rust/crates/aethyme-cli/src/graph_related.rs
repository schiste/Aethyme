//! `aethyme graph related <path>... [--repo <path>] [--json]`: importers,
//! tests and docs of files, read from the import/test/doc map of the default
//! branch. The map is built from Git objects at the fetched tracking ref, so
//! the answer is about main, not about the worktree it is asked from; the
//! label on every answer says which commit and how far behind.

use std::path::PathBuf;

/// Lines printed per list in the human form; `--json` carries everything.
const LIST_LIMIT: usize = 8;

const USAGE: &str = "usage: aethyme graph related <path>... [--repo <path>] [--json]\n\
Importers, tests and docs of each path, as of the default branch's import map.\n\
Paths are relative to the repository root or to the current directory.";

/// A committed path as printed: control and bidirectional characters escaped.
fn show(path: &str) -> String {
    aethyme_broker::main_graph::printable_path(path)
}

pub(crate) fn run(args: &[String]) -> u8 {
    match run_inner(args) {
        Ok(()) => 0,
        Err((message, code)) => {
            eprintln!("Error: {message}");
            code
        }
    }
}

fn run_inner(args: &[String]) -> Result<(), (String, u8)> {
    let mut paths: Vec<String> = Vec::new();
    let mut json = false;
    let mut repo: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        match argument.as_str() {
            "--json" | "--json-output" => json = true,
            "--repo" => {
                let value = iter
                    .next()
                    .ok_or_else(|| ("--repo requires a path".to_string(), 2))?;
                repo = Some(PathBuf::from(value));
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            flag if flag.starts_with('-') => {
                return Err((format!("unknown flag {flag}\n{USAGE}"), 2));
            }
            path => paths.push(path.to_string()),
        }
    }
    if paths.is_empty() {
        return Err((format!("graph related needs at least one path\n{USAGE}"), 2));
    }
    let start = match repo {
        Some(path) => path,
        None => {
            std::env::current_dir().map_err(|error| (format!("cannot read cwd: {error}"), 1))?
        }
    };
    let report = aethyme_broker::main_graph::related_report(&start, &paths)
        .map_err(|message| (message, 1))?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| (error.to_string(), 1))?
        );
        return Ok(());
    }
    match (&report.status, &report.label) {
        (&"complete", Some(label)) => println!("Related files, {label}"),
        _ => {
            println!(
                "Main import map unavailable: {}",
                report.reason.as_deref().unwrap_or("unknown")
            );
            return Ok(());
        }
    }
    for related in &report.results {
        if !related.known {
            println!(
                "  {}: not in the map (new since it was built, or not a tracked file)",
                show(&related.path)
            );
            continue;
        }
        println!(
            "  {}: {} importer(s), {} test(s), {} doc(s)",
            show(&related.path),
            related.importers_total.max(related.importers.len()),
            related.tests_total.max(related.tests.len()),
            related.docs_total.max(related.docs.len())
        );
        if let Some(scope) = &related.scope_wide {
            println!(
                "    scope-wide: {} ({}) can affect all {} {} test(s) under {}; they are not listed",
                show(&scope.file),
                scope.kind.replace('_', " "),
                scope.tests_in_scope,
                scope.ecosystem,
                show(&scope.scope)
            );
        }
        if related.truncated {
            println!(
                "    nearest {} per list shown; counts above are the totals",
                aethyme_graph_storage::main_graph::MAX_RELATED_PER_LIST
            );
        }
        for (name, hits) in [
            ("importers", &related.importers),
            ("tests", &related.tests),
            ("docs", &related.docs),
        ] {
            if hits.is_empty() {
                continue;
            }
            let shown: Vec<String> = hits
                .iter()
                .take(LIST_LIMIT)
                .map(|hit| match &hit.via {
                    Some(via) if hit.reason == "barrel" => {
                        format!("{} (through {})", show(&hit.path), show(via))
                    }
                    _ if hit.reached == "data_2hop" => {
                        format!("{} (two hop via data)", show(&hit.path))
                    }
                    _ if matches!(hit.reason.as_str(), "sibling" | "two_hop" | "transitive" | "data") => {
                        format!("{} ({})", show(&hit.path), hit.reason.replace('_', " "))
                    }
                    _ => show(&hit.path),
                })
                .collect();
            let more = hits.len().saturating_sub(LIST_LIMIT);
            println!(
                "    {name}: {}{}",
                shown.join(", "),
                if more > 0 {
                    format!(" (+{more} more; --json lists all)")
                } else {
                    String::new()
                }
            );
        }
    }
    Ok(())
}
