//! The size of one directory.

use super::*;

/// Directory size, following no symlinks.
///
/// A symlink into someone else's tree must contribute nothing to a total that
/// is about to justify a deletion.
pub fn directory_bytes(path: &Path) -> u64 {
    directory_bytes_within(path, &mut || false).unwrap_or(0)
}

/// [`directory_bytes`], abandoned as soon as `expired` says the budget is
/// spent. `None` means "not measured", never "empty": a partial count of a
/// tree is not its size, so it is discarded rather than reported.
///
/// `expired` is consulted before each directory and each entry, so a single
/// enormous `node_modules` cannot hold a plan past its budget. Tests pass a
/// counting closure instead of a clock.
pub fn directory_bytes_within(path: &Path, expired: &mut dyn FnMut() -> bool) -> Option<u64> {
    if expired() {
        return None;
    }
    let mut total: u64 = 0;
    let Ok(entries) = read_dir(path) else {
        return Some(0);
    };
    for entry in entries.flatten() {
        if expired() {
            return None;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            total = total.saturating_add(directory_bytes_within(&entry.path(), expired)?);
        } else if let Ok(meta) = entry.metadata() {
            total = total.saturating_add(meta.len());
        }
    }
    Some(total)
}
