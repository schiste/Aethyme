//! Spreading activation commands.

use super::*;

pub(super) fn activate_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let task_value = read_option(args, "--task")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let task = TaskInput::from_task_text(&task_value);
    let anchor_limit = if task.kind.is_explain_repo() { 5 } else { 3 };
    let anchors = resolve_anchors_redb(&store, &task, anchor_limit).map_err(|e| e.to_string())?;
    let profile = hormone_profile(&task.kind);
    let activation =
        spread_activation_redb(&store, &anchors, &profile).map_err(|e| e.to_string())?;
    println!("{}", aethyme_engine::json::activation_map(&activation));
    Ok(())
}

pub(super) fn activate_from_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let seed = read_option(args, "--seed")?;
    let hops = read_option(args, "--hops")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(3);
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let activation = spread_from_seed_redb(&store, &seed, hops).map_err(|e| e.to_string())?;
    println!("{}", aethyme_engine::json::activation_map(&activation));
    Ok(())
}
