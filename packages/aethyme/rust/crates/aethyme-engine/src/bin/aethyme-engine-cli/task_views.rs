//! Task anchor, scope, next and expand commands.

use super::*;

pub(super) fn task_anchors_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let task_value = read_option(args, "--task")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let task = TaskInput::from_task_text(&task_value);
    println!(
        "{}",
        aethyme_engine::json::task_anchors_view(
            &task_anchors_view_redb(&store, &task).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}

pub(super) fn task_scope_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let task_value = read_option(args, "--task")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let task = TaskInput::from_task_text(&task_value);
    println!(
        "{}",
        aethyme_engine::json::task_scope_view(
            &task_scope_view_redb(&store, &task).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}

pub(super) fn task_next_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let task_value = read_option(args, "--task")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let task = TaskInput::from_task_text(&task_value);
    println!(
        "{}",
        aethyme_engine::json::graph_relation(
            &task_next_view_redb(&store, &task).map_err(|e| e.to_string())?
        )
    );
    Ok(())
}

pub(super) fn task_expand_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let target = read_option(args, "--target")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;
    let view = task_expand_view_redb(&store, &target).map_err(|e| e.to_string())?;
    println!("{}", aethyme_engine::json::task_expand_view(&view));
    Ok(())
}
