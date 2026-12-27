//! Dead-code and usage-boundary analysis commands.

use super::*;

pub(super) fn analyze_dead_code_command(
    args: &[String],
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let scope = read_option(args, "--scope")?;
    let include_methods = has_flag(args, "--include-methods");
    let roots = read_option(args, "--roots")
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let map = build_map(&repo, no_cache, fragment_mode)?;
    let answer = analyze_dead_code(&map, &scope, &roots, include_methods);
    println!(
        "{}",
        serde_json::to_string_pretty(&answer).map_err(|e| e.to_string())?
    );
    Ok(())
}

pub(super) fn analyze_usage_boundary_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let scope = read_option(args, "--scope")?;
    let include_methods = has_flag(args, "--include-methods");
    let roots = read_option(args, "--roots")
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let budget_ms = read_option(args, "--budget-ms")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(10_000);
    let max_evidence_per_symbol = read_option(args, "--max-evidence-per-symbol")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(5);
    let canonical = std::path::PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| format!("failed to resolve repo path {repo}: {e}"))?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let answer = analyze_usage_boundary_scope_first_redb(
        &canonical,
        &store,
        &scope,
        &roots,
        include_methods,
        Some(budget_ms),
        max_evidence_per_symbol,
    )?;
    println!(
        "{}",
        serde_json::to_string_pretty(&answer).map_err(|e| e.to_string())?
    );
    Ok(())
}
