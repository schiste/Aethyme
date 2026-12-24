//! Context pack and explanation commands.

use super::*;

pub(super) fn pack_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let task_value = read_option(args, "--task")?;
    let root = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&root).map_err(|e| e.to_string())?;
    let task = TaskInput::from_task_text(&task_value);
    let pack = build_context_pack_redb(&root, &store, task).map_err(|e| e.to_string())?;
    let mut stdout = std::io::stdout().lock();
    aethyme_engine::json::write_context_pack(&mut stdout, &pack).map_err(|e| e.to_string())?;
    writeln!(stdout).map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn context_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let task_value = read_option(args, "--task")?;
    let content_budget: usize = read_option(args, "--content-budget")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(80_000);
    let root = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&root).map_err(|e| e.to_string())?;
    let task = TaskInput::from_task_text(&task_value);
    let pack = build_context_pack_with_content_redb(&root, &store, task, content_budget)
        .map_err(|e| e.to_string())?;
    let mut stdout = std::io::stdout().lock();
    aethyme_engine::json::write_context_pack(&mut stdout, &pack).map_err(|e| e.to_string())?;
    writeln!(stdout).map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn explain_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let task_value =
        read_option(args, "--task").unwrap_or_else(|_| "Explain this repo".to_string());
    let root = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&root).map_err(|e| e.to_string())?;
    let task = TaskInput::from_task_text(&task_value);
    let pack = build_context_pack_redb(&root, &store, task).map_err(|e| e.to_string())?;
    print_explanation(&pack);
    Ok(())
}
