//! Which repositories have been recorded.

use super::*;

/// Every main checkout recorded on this host, deleted ones included.
pub fn ever_recorded(host_state: &Path) -> BTreeSet<PathBuf> {
    let mut paths: BTreeSet<PathBuf> = crate::storage_ledger::checkout_counts(host_state)
        .into_keys()
        .map(PathBuf::from)
        .collect();
    paths.extend(crate::storage_ledger::check::registered_repositories(
        host_state,
    ));
    paths
}

/// Main checkouts recorded on this host that still exist. Records of deleted
/// test repositories outnumber real ones, so a path must be an absolute, real
/// directory holding a `.git` directory, outside temp and session scratch.
pub fn recorded(host_state: &Path) -> Vec<PathBuf> {
    let mut paths = ever_recorded(host_state);
    paths.retain(|path| {
        path.is_absolute()
            && !path
                .components()
                .any(|part| part.as_os_str() == crate::session_scratch::SCRATCH_CONTAINER)
            && std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
            && std::fs::symlink_metadata(path.join(".git")).is_ok_and(|found| found.is_dir())
            && !crate::host_state::path_is_ephemeral(path)
    });
    paths.into_iter().collect()
}
