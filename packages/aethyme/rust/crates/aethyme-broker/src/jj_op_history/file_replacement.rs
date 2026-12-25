//! Replacing store files safely.

use super::*;

/// Options that never follow a link at the final path component.
pub(super) fn no_follow(options: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options
}

/// Replace `path` with `bytes` atomically: a fresh, uniquely named sibling
/// (created exclusively, never through a link), synced, renamed over it,
/// and the directory synced.
pub(super) fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;

    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let name = path.file_name().map_or_else(
        || "file".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let temporary = path.with_file_name(format!(
        ".{name}.aethyme-replace.{}.{nanos}.tmp",
        std::process::id()
    ));
    let mut file =
        no_follow(std::fs::OpenOptions::new().write(true).create_new(true)).open(&temporary)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        crate::warn_unrecorded(
            "remove a partly written JJ operation file",
            std::fs::remove_file(&temporary),
        );
        return written;
    }
    sync_parent(path);
    Ok(())
}

/// Best effort: make a rename in `path`'s directory durable.
#[cfg_attr(not(unix), allow(unused_variables))]
fn sync_parent(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(directory) = std::fs::File::open(parent)
    {
        crate::warn_unrecorded("sync a JJ operation store directory", directory.sync_all());
    }
}
