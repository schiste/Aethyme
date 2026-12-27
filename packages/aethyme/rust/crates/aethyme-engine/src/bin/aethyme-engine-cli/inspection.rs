//! Commands that print the built map or its profile.

use super::*;

pub(super) fn inspect_command(
    args: &[String],
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let mode = read_option(args, "--mode").unwrap_or_else(|_| "full".to_string());
    let map = build_map(&repo, no_cache, fragment_mode)?;
    let mut stdout = std::io::stdout().lock();
    match mode.as_str() {
        "brief" => writeln!(stdout, "{}", aethyme_engine::json::inspect_brief(&map))
            .map_err(|e| e.to_string())?,
        "structure" => {
            aethyme_engine::json::write_inspect_structure(&mut stdout, &map)
                .map_err(|e| e.to_string())?;
            writeln!(stdout).map_err(|e| e.to_string())?;
        }
        "full" => {
            aethyme_engine::json::write_repository_map(&mut stdout, &map)
                .map_err(|e| e.to_string())?;
            writeln!(stdout).map_err(|e| e.to_string())?;
        }
        other => return Err(format!("unsupported inspect mode: {other}")),
    }
    Ok(())
}

pub(super) fn build_profile_command(
    args: &[String],
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let (_map, profile) = match fragment_mode {
        FragmentBuildMode::Force => RepositoryMap::build_from_fragments(&PathBuf::from(&repo))?,
        FragmentBuildMode::Prefer => RepositoryMap::build_with_fragment_preference(
            &PathBuf::from(&repo),
            no_cache,
            |stage| eprintln!("stage={} duration_ms={}", stage.name, stage.duration_ms),
        )?,
    };
    println!("{}", aethyme_engine::json::build_profile(&profile));
    Ok(())
}

pub(super) fn warm_command(
    args: &[String],
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let _map = build_map(&repo, no_cache, fragment_mode)?;
    eprintln!("map cached");
    Ok(())
}
