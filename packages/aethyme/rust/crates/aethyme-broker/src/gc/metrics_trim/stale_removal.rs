//! Removing temporaries no trim will resume.

use super::*;

/// Remove temporaries an interrupted trim left beside the log: regular files
/// in that directory whose name is exactly the trim's temporary pattern,
/// except `keep` (the calling trim's own staged temporary, or an unattended
/// trim's resumable one whose record still matches), and any modified
/// within [`STALE_TEMPORARY_MIN_AGE`] (an unattended trim may be staging it
/// without the lock; a modification time in the future counts as recent).
pub(super) fn remove_stale_temporaries(path: &Path, keep: Option<&Path>) -> usize {
    let Some(directory) = path.parent() else {
        return 0;
    };
    let Ok(entries) = std::fs::read_dir(directory) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_temporary_name(&name)
            || !entry.file_type().is_ok_and(|kind| kind.is_file())
            || keep.is_some_and(|keep| keep == entry.path().as_path())
            || !temporary_is_stale(&entry)
        {
            continue;
        }
        if std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Whether `name` is exactly a trim temporary's: the prefix and
/// [`TEMPORARY_RANDOM_LEN`] alphanumeric characters.
pub(super) fn is_temporary_name(name: &str) -> bool {
    name.strip_prefix(TEMPORARY_PREFIX).is_some_and(|random| {
        random.len() == TEMPORARY_RANDOM_LEN
            && random.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// Whether a trim temporary was last modified at least
/// [`STALE_TEMPORARY_MIN_AGE`] ago. An unreadable time is not stale.
pub(super) fn temporary_is_stale(entry: &std::fs::DirEntry) -> bool {
    entry
        .metadata()
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| std::time::SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age >= STALE_TEMPORARY_MIN_AGE)
}
