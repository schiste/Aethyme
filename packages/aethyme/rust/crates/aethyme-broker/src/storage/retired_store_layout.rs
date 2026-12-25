//! The layout of a retired package store.

use super::*;

pub(super) fn retired_preparation_store_layout(
    path: &Path,
    deadline: Option<std::time::Instant>,
) -> bool {
    if !is_real_directory(path) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    let mut examined = 0_usize;
    for entry in entries {
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return false;
        }
        examined += 1;
        if examined > PREPARATION_RETIRED_STORE_MAX_KEYS {
            return false;
        }
        let Ok(entry) = entry else {
            return false;
        };
        let Ok(file_type) = entry.file_type() else {
            return false;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if file_type.is_symlink()
            || !file_type.is_dir()
            || !(is_preparation_cache_key(&name)
                || is_shared_package_store(&name)
                || crate::preparation::package_store::is_retired_store_name(&name))
        {
            return false;
        }
    }
    deadline.is_none_or(|deadline| std::time::Instant::now() < deadline)
}
