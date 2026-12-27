//! Writing a synced temporary file and publishing it.

use super::*;

/// Write and sync a private temporary file, then publish it through publish.
///
/// The temporary is created in the target's directory so publication remains
/// a same-filesystem operation. NamedTempFile removes it on every ordinary
/// return path, including write, sync, and publication errors; its random name
/// also means an interrupted process cannot wedge a later writer by reusing a
/// PID-and-clock filename.
pub(crate) fn with_synced_temporary<T, F>(target: &Path, bytes: &[u8], publish: F) -> io::Result<T>
where
    F: FnOnce(&Path) -> io::Result<T>,
{
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let prefix = format!(".{file_name}-");
    with_synced_temporary_named(target, &prefix, "", bytes, publish)
}

/// [`with_synced_temporary`] with a temporary named `<prefix>XXXXXX<suffix>`,
/// for a directory whose readers recognise a writer's files by name, so that
/// a temporary an interrupted process leaves behind is recognised as well.
pub(crate) fn with_synced_temporary_named<T, F>(
    target: &Path,
    prefix: &str,
    suffix: &str,
    bytes: &[u8],
    publish: F,
) -> io::Result<T>
where
    F: FnOnce(&Path) -> io::Result<T>,
{
    let parent = target.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("path has no parent: {}", target.display()),
        )
    })?;
    fs::create_dir_all(parent)?;

    let mut temporary = tempfile::Builder::new()
        .prefix(prefix)
        .suffix(suffix)
        .tempfile_in(parent)?;
    crate::host_state::protect_host_state_path(temporary.path(), false)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    publish(temporary.path())
}
