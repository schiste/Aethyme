//! Walking a tree within its bounds.

use super::*;

/// Names under `~/Library/Caches` the janitor never touches: Apple's own
/// caches (left to macOS) and Aethyme's host cache (owned by the storage
/// ledger, which budgets it).
pub fn cache_excluded(name: &str) -> bool {
    name.starts_with("com.apple.")
        || matches!(name, "CloudKit" | "FamilyCircle")
        || name.eq_ignore_ascii_case("aethyme")
}

/// Walk `root` without following links or crossing devices, until
/// `deadline` or `limit` entries. `protect(name)` names an entry that marks
/// the whole tree as someone else's: the walk records it and stops.
pub fn walk(
    root: &Path,
    cutoff_ms: u64,
    deadline: Instant,
    limit: u64,
    protect: &dyn Fn(&str) -> Option<String>,
) -> Result<Walked, WalkStop> {
    let mut walked = Walked::default();
    let Ok(top) = fs::symlink_metadata(root) else {
        return Ok(walked);
    };
    let device = top.dev();
    walked.newest_ms = mtime_ms(&top);
    if !top.is_dir() {
        if top.is_file() {
            walked.total_files = 1;
            walked.total_bytes = top.len();
            if walked.newest_ms < cutoff_ms {
                walked.old_files.push(root.to_path_buf());
                walked.old_bytes = top.len();
            }
        }
        return Ok(walked);
    }
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0_u64;
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > limit {
                return Err(WalkStop::EntryLimit);
            }
            if visited.is_multiple_of(256) && Instant::now() >= deadline {
                return Err(WalkStop::Deadline);
            }
            let name = entry.file_name();
            if let Some(reason) = name.to_str().and_then(protect) {
                walked.protected = Some(reason);
                return Ok(walked);
            }
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            let modified = mtime_ms(&metadata);
            walked.newest_ms = walked.newest_ms.max(modified);
            if metadata.dev() != device {
                continue;
            }
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file() {
                walked.total_files += 1;
                walked.total_bytes = walked.total_bytes.saturating_add(metadata.len());
                if modified < cutoff_ms {
                    walked.old_bytes = walked.old_bytes.saturating_add(metadata.len());
                    walked.old_files.push(path);
                }
            }
            // A symbolic link (or socket, FIFO) is neither followed nor
            // proposed: only regular files go one by one.
        }
    }
    if Instant::now() >= deadline {
        return Err(WalkStop::Deadline);
    }
    Ok(walked)
}

pub(super) fn no_protection(_: &str) -> Option<String> {
    None
}
