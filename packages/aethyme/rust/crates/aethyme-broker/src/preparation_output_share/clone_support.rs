//! Unsupported clones and restored metadata.

use super::*;

/// Whether a clone failure means the volume cannot clone at all, so further
/// attempts are pointless.
pub(super) fn clone_unsupported(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    #[cfg(unix)]
    {
        matches!(
            error.raw_os_error(),
            Some(code) if code == libc::ENOTSUP || code == libc::EXDEV || code == libc::EOPNOTSUPP
        )
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Give the clone the original file's mode and timestamps. Owner-writable
/// first, so the timestamps can be set on a clone of a read-only entry.
pub(super) fn restore_metadata(path: &Path, original: &fs::Metadata) -> io::Result<()> {
    set_mode(path, 0o600)?;
    let mut times = fs::FileTimes::new().set_modified(original.modified()?);
    if let Ok(accessed) = original.accessed() {
        times = times.set_accessed(accessed);
    }
    fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .set_times(times)?;
    fs::set_permissions(path, original.permissions())
}
