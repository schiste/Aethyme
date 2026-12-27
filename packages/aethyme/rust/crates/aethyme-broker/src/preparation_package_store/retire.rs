//! Retiring an idle store.

use super::*;

/// Rename `<repository>/packages` to a retired name. The caller holds the
/// repository's exclusive preparation-cache lease, so no preparation is
/// using it. Returns the retired path, or `None` when there is no store.
pub(crate) fn retire_shared_store(repository_dir: &Path) -> io::Result<Option<PathBuf>> {
    let store = repository_dir.join(SHARED_PACKAGE_STORE_DIR);
    match fs::symlink_metadata(&store) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(io::Error::other(
                "the shared package store is not a real directory",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let retired = repository_dir.join(format!(
        "{RETIRED_PACKAGE_STORE_PREFIX}{nanos}-{}",
        std::process::id()
    ));
    fs::rename(&store, &retired)?;
    Ok(Some(retired))
}

/// Whether the store at `path` holds more than `cap` logical bytes: `Some`
/// when a bounded no-follow walk decided, `None` when it stopped at
/// `deadline` or `max_entries` first.
pub(crate) fn store_exceeds(
    path: &Path,
    cap: u64,
    deadline: std::time::Instant,
    max_entries: usize,
) -> Option<bool> {
    let mut stack = vec![path.to_path_buf()];
    let mut bytes = 0_u64;
    let mut entries = 0_usize;
    while let Some(directory) = stack.pop() {
        let Ok(children) = fs::read_dir(&directory) else {
            continue;
        };
        for child in children.flatten() {
            entries += 1;
            if entries > max_entries || std::time::Instant::now() >= deadline {
                return None;
            }
            let Ok(metadata) = fs::symlink_metadata(child.path()) else {
                continue;
            };
            if metadata.is_dir() {
                stack.push(child.path());
            } else {
                bytes = bytes.saturating_add(metadata.len());
                if bytes > cap {
                    return Some(true);
                }
            }
        }
    }
    Some(false)
}
