use super::*;

pub(super) fn too_large(path: &Path, limits: &Limits) -> String {
    format!(
        "{} holds more than {} files or {} MiB to hash; declare a narrower `source`",
        path.display(),
        limits.max_files,
        limits.max_bytes / (1024 * 1024)
    )
}

/// Content identity of a file or directory tree, uncached.
pub fn tree_identity(path: &Path, limits: &Limits) -> Result<String, String> {
    let metadata = path
        .metadata()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if metadata.is_file() {
        if metadata.len() > limits.max_bytes {
            return Err(too_large(path, limits));
        }
        return Ok(format!("file-v1:{}", content_digest(path)));
    }
    if in_git(path)
        && let Ok(repository) = crate::GitRepo::discover(path)
    {
        return git_tree_identity(&repository, path, limits);
    }
    walk_tree_identity(path, limits)
}

pub(super) fn in_git(path: &Path) -> bool {
    path.ancestors().any(|dir| dir.join(".git").exists())
}
