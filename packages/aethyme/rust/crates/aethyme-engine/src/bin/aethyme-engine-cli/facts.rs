//! Function fact commands.

use super::*;

pub(super) fn facts_public_functions_command(
    args: &[String],
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let scope = read_option(args, "--scope")?;
    let include_methods = has_flag(args, "--include-methods");
    let map = build_map(&repo, no_cache, fragment_mode)?;
    let facts = public_function_facts(&map, &scope, include_methods);
    println!(
        "{}",
        serde_json::to_string_pretty(&facts).map_err(|e| e.to_string())?
    );
    Ok(())
}

pub(super) fn facts_function_usage_command(
    args: &[String],
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let boundary = read_option(args, "--boundary")?;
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
    let fact = public_function_facts(&map, &boundary, true)
        .into_iter()
        .find(|fact| fact.id == target || fact.name == target || fact.qualified_name == target)
        .ok_or_else(|| format!("function fact not found for target: {target}"))?;
    let usage = function_usage_fact(&map, &fact, &boundary, &roots);
    println!(
        "{}",
        serde_json::to_string_pretty(&usage).map_err(|e| e.to_string())?
    );
    Ok(())
}
