//! The task localization command.

use super::*;

pub(super) fn task_localize_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let task_value = read_option(args, "--task")?;
    let profile = has_flag(args, "--profile");
    let mut profiler = StageProfiler::new("task-localize", profile);

    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = profiler.stage("redb_open", || {
        GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())
    })?;
    let task = profiler.stage_pure("task_parse", || TaskInput::from_task_text(&task_value));
    let anchors = profiler.stage("anchors", || {
        task_anchors_view_redb(&store, &task).map_err(|e| e.to_string())
    })?;
    let scope = profiler.stage("scope", || {
        task_scope_view_redb(&store, &task).map_err(|e| e.to_string())
    })?;
    let next = profiler.stage("next", || {
        task_next_view_redb(&store, &task).map_err(|e| e.to_string())
    })?;
    let rendered = profiler.stage_pure("json_render", || {
        aethyme_engine::json::task_localization_view(&anchors, &scope, &next)
    });
    println!("{rendered}");
    profiler.report();
    Ok(())
}
