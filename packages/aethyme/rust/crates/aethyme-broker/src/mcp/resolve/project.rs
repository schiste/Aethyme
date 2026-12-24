use super::*;

/// npm's cache directory for a caller environment.
pub fn npm_cache_dir(npm_config_cache: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    npm_config_cache
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".npm"))
        })
}

/// The directories from `cwd` up to its project root, nearest first. Without
/// a repository root or project marker above it, `cwd` alone.
pub fn project_directories(cwd: &Path) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    for dir in cwd.ancestors() {
        directories.push(dir.to_path_buf());
        let root = dir.join(".git").exists()
            || PROJECT_MARKERS
                .iter()
                .any(|marker| dir.join(marker).is_file());
        if root {
            return directories;
        }
    }
    vec![cwd.to_path_buf()]
}
