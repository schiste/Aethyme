//! The index command.

use super::*;

pub(super) fn index_command(
    args: &[String],
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let profile = has_flag(args, "--profile");
    let compact = has_flag(args, "--compact");
    let disposable_fast = has_flag(args, "--disposable-fast");
    let mut profiler = StageProfiler::new("index", profile);
    eprintln!("Building repository map...");
    let (map, build_profile) = profiler.stage("map_build", || {
        build_map_with_profile(&repo, no_cache, fragment_mode)
    })?;
    if profile {
        profiler.attach_substages("map_build", &build_profile);
    }
    eprintln!(
        "Map built: {} areas, {} files, {} functions, {} classes, {} edges",
        map.areas.len(),
        map.files.len(),
        map.functions.len(),
        map.classes.len(),
        map.edges.len(),
    );
    eprintln!("Writing to redb graph store...");
    index_to_store(
        &PathBuf::from(&repo),
        &map,
        &mut profiler,
        compact,
        disposable_fast,
    )?;
    eprintln!("Generating Chau7 snippets...");
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    profiler.stage("snippet_generation", || {
        aethyme_engine::context::snippets::generate_and_write(&canonical, &map)
            .map_err(|e| e.to_string())
    })?;
    eprintln!(
        "Snippets written to {}/.chau7/snippets.json",
        canonical.display()
    );
    profiler.report();
    Ok(())
}
