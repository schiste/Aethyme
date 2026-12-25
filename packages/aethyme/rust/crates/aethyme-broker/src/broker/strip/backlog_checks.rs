//! Recognizing tombstones and listing directories for the backlog.

use super::*;

/// Whether a checkout folder the backlog found is a retired checkout's
/// tombstone: one `lstat` of the tombstone note, and the full check only for
/// a folder that holds one.
/// [`is_backlog_tombstone`], answered from the last census's memory when
/// the folder's identity (device, inode, modification time) is unchanged.
/// A tombstone found either way is recorded in `seen` with its identity.
pub(super) fn backlog_tombstone(
    folder: &str,
    remembered: &BTreeMap<String, (u64, u64, u64)>,
    seen: &mut BTreeMap<String, (u64, u64, u64)>,
) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let path = Path::new(folder);
    let identity = std::fs::symlink_metadata(path).ok().and_then(|metadata| {
        let modified = metadata.modified().ok()?;
        let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
        metadata.is_dir().then_some((
            metadata.dev(),
            metadata.ino(),
            u64::try_from(since.as_nanos()).unwrap_or(u64::MAX),
        ))
    });
    let Some(identity) = identity else {
        return false;
    };
    if remembered.get(folder) == Some(&identity) {
        crate::phase_telemetry::add(
            "checkout_strip_backlog_tombstone_remembered",
            Duration::ZERO,
        );
        seen.insert(folder.to_string(), identity);
        return true;
    }
    if is_backlog_tombstone(path) {
        seen.insert(folder.to_string(), identity);
        return true;
    }
    false
}

pub(super) fn is_backlog_tombstone(folder: &Path) -> bool {
    std::fs::symlink_metadata(folder.join(super::super::tombstone::TOMBSTONE_FILE))
        .is_ok_and(|metadata| metadata.is_file())
        && super::super::tombstone::is_checkout_tombstone(folder)
}

/// The names of the real directories (not symlinks) in `directory`, from
/// the listing's entry types, or `None` when it cannot be listed completely
/// within [`POOL_LISTING_MAX`] entries before `deadline`. A pool directory
/// that does not exist holds no folder (an empty set: 7 of the busiest
/// repository's 12 recorded pool directories are gone, and 0.8.123 read each
/// as unknown and checked its folders one by one). An entry that vanishes
/// while it is listed (the deleter and the reclaim-plan files churn at the
/// pool root) is skipped, not a reason to drop the whole listing: a folder
/// it hides is only judged a pass later.
pub(super) fn list_directory_names(
    directory: &Path,
    deadline: Instant,
) -> Option<BTreeSet<std::ffi::OsString>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            crate::phase_telemetry::add("checkout_strip_pool_directory_absent", Duration::ZERO);
            return Some(BTreeSet::new());
        }
        Err(_) => return None,
    };
    let mut names = BTreeSet::new();
    for (count, entry) in entries.enumerate() {
        if count >= POOL_LISTING_MAX || Instant::now() >= deadline {
            return None;
        }
        let Ok(entry) = entry else {
            continue;
        };
        if entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
            names.insert(entry.file_name());
        }
    }
    Some(names)
}

#[cfg(test)]
pub(crate) fn set_before_backlog_hook(hook: Option<Box<dyn FnMut()>>) {
    BEFORE_BACKLOG.with(|cell| *cell.borrow_mut() = hook);
}
