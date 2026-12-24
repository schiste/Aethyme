//! Importer and dependency queries.

use super::*;

pub(super) fn importers_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let file = read_option(args, "--file")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let edges = store
        .neighbors(&file, NeighborDirection::Incoming, None)
        .map_err(|e| e.to_string())?;
    for edge in &edges {
        if let Some(path) = file_path_from_id(edge.other.as_str()) {
            println!("{path}");
        }
    }
    Ok(())
}

pub(super) fn deps_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let file = read_option(args, "--file")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let edges = store
        .neighbors(&file, NeighborDirection::Outgoing, None)
        .map_err(|e| e.to_string())?;
    for edge in &edges {
        if let Some(path) = file_path_from_id(edge.other.as_str()) {
            println!("{path}");
        }
    }
    Ok(())
}
