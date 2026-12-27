//! Whether a cache root has debt.

use super::*;

pub(crate) fn probe(cache_root: &Path, max_entries: usize, deadline: Instant) -> DebtProbe {
    if Instant::now() >= deadline {
        return DebtProbe::Unknown;
    }
    match std::fs::symlink_metadata(cache_root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // An absent cache directory under an observed, real parent cannot
            // contain a published witness. Missing or ambiguous ancestors can
            // mean an unavailable mount, so they remain Unknown and keep the
            // recovery request visible. This is a local path observation; it
            // does not prove that the original filesystem is still mounted.
            return match cache_root_absent_under_observed_parent(cache_root, deadline) {
                Ok(true) => DebtProbe::NoDebt,
                Ok(false) => DebtProbe::Unknown,
                Err(_) => DebtProbe::Unknown,
            };
        }
        Err(_) => return DebtProbe::Unknown,
        Ok(_) => {}
    }
    let inventory = match inventory(cache_root, max_entries, deadline) {
        Ok(inventory) => inventory,
        Err(_) => return DebtProbe::Unknown,
    };
    if !inventory.repositories.is_empty() || !inventory.blocked_repositories.is_empty() {
        DebtProbe::Pending
    } else if inventory.complete && !inventory.block_legacy_retired {
        DebtProbe::NoDebt
    } else {
        DebtProbe::Unknown
    }
}

pub(super) fn open_real_directory_chain(path: &Path, deadline: Instant) -> io::Result<File> {
    #[cfg(test)]
    ROOT_PATH_WALKS.set(ROOT_PATH_WALKS.get() + 1);
    let mut directory = open_directory(Path::new("/"))?;
    let mut saw_root = false;
    for component in path.components() {
        if Instant::now() >= deadline {
            return Err(deadline_error());
        }
        match component {
            Component::RootDir if !saw_root => saw_root = true,
            Component::Normal(name) if saw_root => {
                let name = CString::new(name.as_bytes())
                    .map_err(|_| invalid_record("cache parent path contains NUL"))?;
                directory = open_directory_at(directory.as_raw_fd(), &name)?;
            }
            _ => return Err(invalid_record("cache parent path is not canonical")),
        }
    }
    if !saw_root {
        return Err(invalid_record("cache parent path is not absolute"));
    }
    Ok(directory)
}

/// Return true only when the cache-root entry is absent under a pinned, real
/// parent directory. A missing or ambiguous ancestor is an error, not proof
/// that the cache is clear; in particular, a detached or unavailable mount
/// must keep recovery pending.
pub(crate) fn cache_root_absent_under_observed_parent(
    cache_root: &Path,
    deadline: Instant,
) -> io::Result<bool> {
    if Instant::now() >= deadline {
        return Err(deadline_error());
    }
    let parent = cache_root
        .parent()
        .ok_or_else(|| invalid_record("cache root has no parent directory"))?;
    let name = cache_root
        .file_name()
        .ok_or_else(|| invalid_record("cache root has no final component"))?;
    let parent = open_real_directory_chain(parent, deadline)?;
    let name = CString::new(name.as_bytes())
        .map_err(|_| invalid_record("cache root component contains NUL"))?;
    Ok(!entry_exists(parent.as_raw_fd(), &name)?)
}
