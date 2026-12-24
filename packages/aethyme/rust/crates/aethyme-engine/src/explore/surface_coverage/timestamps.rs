//! Modification times of the store and its fragments.

use super::*;

pub(in crate::explore) fn modified_unix_secs(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(system_time_to_unix_secs)
}

pub(in crate::explore) fn newest_fragment_modified_unix_secs(root: &Path) -> Option<u64> {
    let mut newest = modified_unix_secs(root);
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                newest = newest.max(modified_unix_secs(&path));
            }
        }
    }
    newest
}

pub(in crate::explore) fn system_time_to_unix_secs(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}
