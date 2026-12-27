//! Checking sparse paths and resolving the existing part of a path.

use super::*;

/// Validate and normalize cone-mode directory paths before passing them to Git.
/// The sparse paths are literal repository paths, never gitignore patterns.
pub(super) fn validate_sparse_paths(paths: &mut [String]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for path in paths.iter_mut() {
        let normalized = path.strip_suffix('/').unwrap_or(path.as_str());
        let drive_relative = normalized.as_bytes().get(1) == Some(&b':');
        if normalized.is_empty()
            || Path::new(normalized).is_absolute()
            || normalized.starts_with('\\')
            || drive_relative
        {
            return Err(format!(
                "[worktrees] sparse_paths entries must be repository-relative directories, got {path:?}"
            ));
        }
        if normalized.chars().any(|character| {
            character.is_control() || matches!(character, '\\' | '*' | '?' | '[' | ']')
        }) {
            return Err(format!(
                "[worktrees] sparse_paths entries must be literal directory paths without control characters or glob syntax, got {path:?}"
            ));
        }
        if normalized
            .split('/')
            .any(|component| component.is_empty() || matches!(component, "." | ".." | ".git"))
        {
            return Err(format!(
                "[worktrees] sparse_paths entries cannot contain empty, `.`, `..`, or `.git` components, got {path:?}"
            ));
        }
        if !seen.insert(normalized.to_string()) {
            return Err(format!(
                "[worktrees] sparse_paths contains duplicate directory {normalized:?}"
            ));
        }
        *path = normalized.to_string();
    }
    Ok(())
}

/// `path` with its nearest existing ancestor canonicalized and the missing
/// remainder re-attached.
pub(super) fn canonical_prefix(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(canonical) = ancestor.canonicalize() {
            let rest = path.strip_prefix(ancestor).unwrap_or(Path::new(""));
            return canonical.join(rest);
        }
    }
    path.to_path_buf()
}
