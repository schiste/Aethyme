//! Compacting and comparing text.

use super::*;

pub(super) fn path_is_under_roots(path: &str, roots: &[String]) -> bool {
    roots.is_empty()
        || roots
            .iter()
            .any(|root| path == root || path.starts_with(&format!("{root}/")))
}

pub(super) fn relative_paths_to_full(repo: &Path, paths: BTreeSet<String>) -> Vec<PathBuf> {
    paths.into_iter().map(|path| repo.join(path)).collect()
}

pub(super) fn root_paths(
    repo: &Path,
    roots: &[String],
    degraded_reasons: &mut Vec<String>,
) -> Vec<PathBuf> {
    if roots.is_empty() {
        return vec![repo.to_path_buf()];
    }
    roots
        .iter()
        .map(|root| repo.join(root))
        .inspect(|path| {
            if !path.exists() {
                degraded_reasons.push(format!("search_root_missing:{}", relative_path(repo, path)));
            }
        })
        .filter(|path| path.exists())
        .collect()
}

pub(super) fn is_inside_boundary(path: &str, boundary: &str) -> bool {
    path == boundary || path.starts_with(&format!("{boundary}/"))
}
