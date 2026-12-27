//! Writing a map into the graph store.

use super::*;

pub(super) fn build_map(
    repo: &str,
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<RepositoryMap, String> {
    build_map_with_profile(repo, no_cache, fragment_mode).map(|(map, _)| map)
}

pub(super) fn build_map_with_profile(
    repo: &str,
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(RepositoryMap, aethyme_engine::map::RepositoryBuildProfile), String> {
    match fragment_mode {
        FragmentBuildMode::Force => RepositoryMap::build_from_fragments(&PathBuf::from(repo)),
        FragmentBuildMode::Prefer => {
            // Default path as of Phase 4.7.12: committed fragments are the
            // only map source. Missing `.aethyme/graph` is a build error.
            RepositoryMap::build_with_fragment_preference(&PathBuf::from(repo), no_cache, |_| {})
        }
    }
}

pub(super) fn legacy_pass_removed_error() -> String {
    "--no-fragments is no longer supported: the legacy pass pipeline was deleted in 4.7.12; remove the flag and ensure .aethyme/graph is indexed".to_string()
}
