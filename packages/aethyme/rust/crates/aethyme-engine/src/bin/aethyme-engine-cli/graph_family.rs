//! Node, children, parents and callers commands.

use super::*;

pub(super) fn graph_node_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let view = node_view_redb(&store, &target)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("node not found: {target}"))?;
    println!("{}", aethyme_engine::json::graph_node_view(&view));
    Ok(())
}

pub(super) fn graph_children_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    println!(
        "{}",
        aethyme_engine::json::graph_relation(
            &children_view_redb(&store, &target).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}

pub(super) fn graph_parents_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    println!(
        "{}",
        aethyme_engine::json::graph_relation(
            &parents_view_redb(&store, &target).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}

pub(super) fn graph_callers_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    println!(
        "{}",
        aethyme_engine::json::graph_relation(
            &callers_view_redb(&store, &target).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}
