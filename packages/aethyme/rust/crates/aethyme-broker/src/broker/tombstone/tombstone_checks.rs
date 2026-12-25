//! Recognizing and reading a checkout tombstone.

use super::*;

/// Whether `path` is a tombstone (see [`read_checkout_tombstone`]). What
/// cannot be read is not one: a caller that loses something by that asks
/// [`read_checkout_tombstone`] instead.
pub(crate) fn is_checkout_tombstone(path: &Path) -> bool {
    matches!(read_checkout_tombstone(path), Ok(Some(_)))
}

/// Whether `start --reuse` should ask for `path` to be restored: nothing is
/// there, a tombstone is, or it cannot be told.
pub(crate) fn may_be_retired_checkout(path: &Path) -> bool {
    !path.exists()
        || !matches!(read_checkout_tombstone(path), Ok(None))
        || is_tombstone_leftover(path)
}

/// Whether `path` is what is left of a tombstone whose removal or writing was
/// cut short: a real directory holding nothing, or only an empty note.
pub(crate) fn is_tombstone_leftover(path: &Path) -> bool {
    let empty_note = |entry: std::fs::DirEntry| {
        entry.file_name() == TOMBSTONE_FILE
            && std::fs::symlink_metadata(entry.path())
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() == 0)
    };
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
        && std::fs::read_dir(path).is_ok_and(|mut entries| match entries.next() {
            None => true,
            Some(only) => only.is_ok_and(empty_note) && entries.next().is_none(),
        })
}

/// The note of the tombstone at `path`: a real directory holding exactly one
/// entry, [`TOMBSTONE_FILE`], a small regular file starting with
/// [`TOMBSTONE_HEADER`]. Anything else is not one (a live checkout, or a
/// folder with content); an error when that cannot be read.
pub(crate) fn read_checkout_tombstone(path: &Path) -> std::io::Result<Option<String>> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_dir() {
        return Ok(None);
    }
    let mut entries = std::fs::read_dir(path)?;
    let Some(only) = entries.next().transpose()? else {
        return Ok(None);
    };
    if only.file_name() != TOMBSTONE_FILE || entries.next().transpose()?.is_some() {
        return Ok(None);
    }
    let file = only.path();
    let metadata = std::fs::symlink_metadata(&file)?;
    if !metadata.is_file() || metadata.len() > TOMBSTONE_MAX_BYTES {
        return Ok(None);
    }
    Ok(String::from_utf8(std::fs::read(&file)?)
        .ok()
        .filter(|note| note.starts_with(TOMBSTONE_HEADER)))
}
