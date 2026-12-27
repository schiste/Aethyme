//! Bounded reads of regular files in a view.

use super::*;

#[cfg(unix)]
pub(super) fn read_bounded_regular_file(path: &Path, maximum: usize) -> Result<Vec<u8>, ()> {
    let before = fs::symlink_metadata(path).map_err(|_| ())?;
    if !before.file_type().is_file() || before.len() > maximum as u64 {
        return Err(());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| ())?;
    let opened = file.metadata().map_err(|_| ())?;
    if !opened.is_file() || opened.len() != before.len() || opened.len() > maximum as u64 {
        return Err(());
    }
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != before.dev() || opened.ino() != before.ino() {
            return Err(());
        }
    }
    let mut bytes = Vec::with_capacity(maximum);
    let mut limited = file.take(maximum as u64 + 1);
    limited.read_to_end(&mut bytes).map_err(|_| ())?;
    if bytes.len() > maximum || bytes.len() as u64 != opened.len() {
        return Err(());
    }
    let after = fs::symlink_metadata(path).map_err(|_| ())?;
    {
        use std::os::unix::fs::MetadataExt;
        if !after.file_type().is_file()
            || after.dev() != opened.dev()
            || after.ino() != opened.ino()
            || after.len() != opened.len()
        {
            return Err(());
        }
    }
    Ok(bytes)
}

#[cfg(not(unix))]
pub(super) fn read_bounded_regular_file(_path: &Path, _maximum: usize) -> Result<Vec<u8>, ()> {
    Err(())
}
