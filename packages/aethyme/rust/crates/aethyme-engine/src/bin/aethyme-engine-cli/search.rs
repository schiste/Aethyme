//! Symbol search and impact commands.

use super::*;

pub(super) fn symbol_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let query = read_option(args, "--query")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let hits = symbol_search_redb(&store, &query, 20).map_err(|e| e.to_string())?;
    println!("{}", aethyme_engine::json::search_hits(&hits));
    Ok(())
}

pub(super) fn symbol_batch_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let queries = read_options(args, "--query");
    if queries.is_empty() {
        return Err("missing required option: --query".to_string());
    }
    let limit = read_option(args, "--limit")
        .ok()
        .and_then(|raw| raw.parse::<usize>().ok())
        .unwrap_or(20);
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let results = queries
        .iter()
        .map(|query| {
            symbol_search_redb(&store, query, limit)
                .map(|hits| (query.clone(), hits))
                .map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    println!("{}", aethyme_engine::json::search_hits_by_query(&results));
    Ok(())
}

pub(super) fn impact_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let impact = impact_frontier_redb(&store, &target).map_err(|e| e.to_string())?;
    println!("{}", aethyme_engine::json::string_list(&impact));
    Ok(())
}
