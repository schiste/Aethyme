//! Overview and area queries.

use super::*;

pub(super) fn graph_overview_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    println!(
        "{}",
        aethyme_engine::json::repo_overview_view(
            &graph_overview_view_redb(&store).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}

pub(super) fn query_areas_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let depth = read_option(args, "--depth")
        .ok()
        .and_then(|v| v.parse::<u32>().ok());
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let areas = store.list_areas(depth).map_err(|e| e.to_string())?;
    println!("{}", serde_json::to_string_pretty(&areas).unwrap());
    Ok(())
}

pub(super) fn query_overview_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let overview = store
        .overview_v2(OverviewV2Limits::default())
        .map_err(|e| e.to_string())?;
    // Hand-roll JSON to keep the output stable: native Overview isn't
    // serde::Serialize on the AreaNode/RiskFlag side either, so we
    // build a serde_json::Value here.
    let json = serde_json::json!({
        "repo": overview.repo,
        "areas": overview.areas,
        "entrypoints": overview.entrypoint_paths,
        "risks": overview.risks,
    });
    println!("{}", serde_json::to_string_pretty(&json).unwrap());
    Ok(())
}
