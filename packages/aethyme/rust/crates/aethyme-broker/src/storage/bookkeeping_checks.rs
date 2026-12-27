//! Whether a directory is only broker bookkeeping.

use super::*;

/// Whether a dotted root entry is something the broker itself wrote there.
///
/// Exact matches only. An operator who edited the build defaults, or anything
/// else that left a file here, has put content in the root that no plan was
/// written to judge, so the root stops being empty.
pub(super) fn is_broker_bookkeeping(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name == WORKTREE_ROOT_MARKER
        || name == ".DS_Store"
        || (name.starts_with(".aethyme-reclaim-plan-") && name.ends_with(".json"))
    {
        return is_regular_file(path);
    }
    // Session scratch directories go with their sessions (the checkout
    // retirement lane removes them); they are not content of the root.
    if name == crate::session_scratch::SCRATCH_CONTAINER {
        return is_real_directory(path)
            && crate::session_scratch::container_holds_only_scratch(path);
    }
    if name != ".cargo" || !is_real_directory(path) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    entries.flatten().all(|entry| {
        let child = entry.path();
        match entry.file_name().to_str() {
            Some(".DS_Store") => is_regular_file(&child),
            Some("config.toml") => {
                is_regular_file(&child)
                    && std::fs::read(&child)
                        .is_ok_and(|bytes| bytes == crate::broker::WORKTREE_CARGO_CONFIG.as_bytes())
            }
            _ => false,
        }
    })
}
