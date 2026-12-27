//! Callees, docs, configs and expand commands.

use super::*;

pub(super) fn graph_callees_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    println!(
        "{}",
        aethyme_engine::json::graph_relation(
            &callees_view_redb(&store, &target).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}

pub(super) fn graph_docs_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    println!(
        "{}",
        aethyme_engine::json::graph_relation(
            &docs_view_redb(&store, &target).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}

pub(super) fn graph_configs_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    println!(
        "{}",
        aethyme_engine::json::graph_relation(
            &configs_view_redb(&store, &target).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}

pub(super) fn graph_expand_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let view = graph_expand_view_redb(&store, &target)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("node not found: {target}"))?;
    println!("{}", aethyme_engine::json::graph_expand_view(&view));
    Ok(())
}
