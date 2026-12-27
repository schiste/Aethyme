//! The state of one cache entry.

use super::*;

/// An entry's newest modification and byte size (top level only: an entry
/// holds `preimage`, `postimage`, `thisimage` and `conflict` files). `None`
/// when anything cannot be read, so the entry is kept.
pub(super) fn entry_state(path: &Path) -> Option<(SystemTime, u64)> {
    let mut newest = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    let mut bytes = 0;
    for (index, file) in std::fs::read_dir(path).ok()?.enumerate() {
        if index >= FILES_PER_ENTRY {
            return None;
        }
        let metadata = std::fs::symlink_metadata(file.ok()?.path()).ok()?;
        newest = newest.max(metadata.modified().ok()?);
        bytes += metadata.len();
    }
    Some((newest, bytes))
}
