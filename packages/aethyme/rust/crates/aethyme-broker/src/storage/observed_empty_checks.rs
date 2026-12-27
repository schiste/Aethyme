//! Whether a preparation cache was observed empty.

use super::*;

// Absence or an observed empty directory needs no consumer census: there
// are no generic entries to prune. This never authorizes removal and must
// not treat a failed or truncated inventory as empty.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn preparation_cache_is_observed_empty(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    deadline: std::time::Instant,
) -> bool {
    if root_binding.is_some_and(|binding| binding.validate().is_err()) {
        return false;
    }
    let before = match preparation_rotation_journal_root_identity(
        cache_root,
        expected_root_identity,
        deadline,
    ) {
        Ok(identity) => identity,
        Err(()) => return false,
    };
    if before.is_some() {
        let Ok(mut entries) = std::fs::read_dir(cache_root) else {
            return false;
        };
        if entries.next().is_some() {
            return false;
        }
    }
    root_binding.is_none_or(|binding| binding.validate().is_ok())
        && preparation_rotation_journal_root_identity(cache_root, expected_root_identity, deadline)
            == Ok(before)
}
