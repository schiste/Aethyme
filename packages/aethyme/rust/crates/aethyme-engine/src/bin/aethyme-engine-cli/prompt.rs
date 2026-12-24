//! The prompt command.

use super::*;

pub(super) fn prompt_command(
    args: &[String],
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let task =
        read_option(args, "--task").unwrap_or_else(|_| "Explain this repository".to_string());
    let focus = read_option(args, "--focus").ok();
    let subsystem = read_option(args, "--subsystem").ok();
    let map = build_map(&repo, no_cache, fragment_mode)?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let prompt =
        aethyme_engine::context::prompt::generate_prompt(&canonical, &map, &task, focus.as_deref());
    println!("{prompt}");
    // If --subsystem is provided, append subsystem-specific context
    if let Some(ref sub) = subsystem {
        let sub_context =
            aethyme_engine::context::prompt::generate_subsystem_context(&canonical, &map, sub);
        println!("\n{sub_context}");
    }
    Ok(())
}
