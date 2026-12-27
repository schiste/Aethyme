//! Which changed paths overlap.

fn fold(path: &str) -> String {
    path.to_lowercase()
}

pub(super) fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(move |(index, _)| &path[..index])
}

pub(super) fn overlapping_paths(
    changed: &[String],
    tracked: &[String],
    untracked: &[String],
) -> Vec<String> {
    let changed_exact = changed
        .iter()
        .map(|path| fold(path))
        .collect::<std::collections::BTreeSet<_>>();
    let changed_dirs = changed
        .iter()
        .flat_map(|path| ancestors(path).map(fold).collect::<Vec<_>>())
        .collect::<std::collections::BTreeSet<_>>();
    let mut paths = std::collections::BTreeSet::new();
    for path in tracked {
        if changed_exact.contains(&fold(path)) {
            paths.insert(path.clone());
        }
    }
    for path in untracked {
        let folded = fold(path);
        // The update writes this path, writes a file where one of its parent
        // directories is, or needs this path as a directory.
        if changed_exact.contains(&folded)
            || changed_dirs.contains(&folded)
            || ancestors(&folded).any(|dir| changed_exact.contains(dir))
        {
            paths.insert(path.clone());
        }
    }
    paths.into_iter().collect()
}
