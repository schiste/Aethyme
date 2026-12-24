//! The query subcommands.

use super::*;

pub(super) fn run_symbol(rest: &[String]) -> Result<(), CliError> {
    let usage = "usage: aethyme query symbol <repo_path> <query> [--json-output]";
    let repo = repo_arg(rest, usage)?;
    let query = rest
        .iter()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .ok_or_else(|| usage.to_string())?;
    let json_output = rest.iter().any(|a| a == "--json-output");

    let store = GraphStore::open_read_only(&repo).map_err(|e| e.to_string())?;
    let hits = symbol_search_redb(&store, query, SYMBOL_LIMIT).map_err(|e| e.to_string())?;

    if json_output {
        // Python re-emitted the engine JSON via json.dumps(..., indent=2);
        // round-trip through serde_json::Value for the same 2-space shape.
        let value: serde_json::Value =
            serde_json::from_str(&crate::json::search_hits(&hits)).map_err(|e| e.to_string())?;
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    for hit in &hits {
        println!(
            "- {} ({}) at {}:{} [score={}]",
            hit.name, hit.kind, hit.file, hit.line, hit.score
        );
    }
    Ok(())
}

pub(super) fn run_deps(rest: &[String]) -> Result<(), CliError> {
    let usage = "usage: aethyme query deps <repo_path> <target-file>";
    let repo = repo_arg(rest, usage)?;
    let target = rest.get(1).ok_or_else(|| usage.to_string())?;

    let store = GraphStore::open_read_only(&repo).map_err(|e| e.to_string())?;
    let edges = store
        .neighbors(target, NeighborDirection::Outgoing, None)
        .map_err(|e| e.to_string())?;
    for edge in &edges {
        if let Some(path) = file_path_from_id(edge.other.as_str()) {
            println!("- {path}");
        }
    }
    Ok(())
}

pub(super) fn run_impact(rest: &[String]) -> Result<(), CliError> {
    let usage = "usage: aethyme query impact <repo_path> <target>";
    let repo = repo_arg(rest, usage)?;
    let target = rest.get(1).ok_or_else(|| usage.to_string())?;

    let store = GraphStore::open_read_only(&repo).map_err(|e| e.to_string())?;
    let impact = impact_frontier_redb(&store, target).map_err(|e| e.to_string())?;
    for item in &impact {
        println!("- {item}");
    }
    Ok(())
}

/// `file:<repo>:<path>` → `<path>`; other node kinds are filtered out —
/// the same projection the engine CLI's `deps` arm applies.
pub(super) fn file_path_from_id(id: &str) -> Option<String> {
    let rest = id.strip_prefix("file:")?;
    let after_repo = rest.split_once(':')?.1;
    Some(after_repo.to_string())
}
