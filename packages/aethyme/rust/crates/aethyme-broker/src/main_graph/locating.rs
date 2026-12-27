//! Locating a repository's map.

use super::*;

/// Resolve the repository containing `path` (any worktree) to its map root.
pub fn locate(path: &Path) -> Result<Locator, String> {
    locate_in(path, None)
}

/// [`locate`] with an explicit map root, for tests and ephemeral builds.
pub fn locate_in(path: &Path, root_override: Option<PathBuf>) -> Result<Locator, String> {
    let repo = {
        let _span = phase_telemetry::span("main_graph_locate_discover");
        GitRepo::discover(path)
            .map_err(|error| format!("{} is not in a Git repository: {error}", path.display()))?
    };
    let main_root = {
        let _span = phase_telemetry::span("main_graph_locate_main_root");
        repo.main_root()
            .map_err(|error| format!("cannot resolve the main checkout: {error}"))?
    };
    let root = match root_override {
        Some(root) => root,
        None => {
            let _span = phase_telemetry::span("main_graph_locate_identity");
            let common = repo
                .git_common_dir()
                .map_err(|error| format!("cannot resolve the Git common directory: {error}"))?;
            let common = std::fs::canonicalize(&common).unwrap_or(common);
            let uuid = crate::store::repository_identity::read_repository_uuid_marker(&common)
                .map_err(|error| format!("cannot read the repository identity: {error}"))?
                .unwrap_or_default();
            main_graph_root(&uuid).ok_or_else(|| {
                "this repository has no identity marker yet; run `aethyme broker status` once, or set AETHYME_MAIN_GRAPH_DIR".to_string()
            })?
        }
    };
    Ok(Locator {
        repo,
        main_root,
        root,
    })
}
