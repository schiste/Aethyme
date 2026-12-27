//! Snapshotting and reading source files.

use super::*;

#[cfg(unix)]
pub(super) fn physical_snapshot(root: &Path) -> Result<SourceSnapshot, NativeGateError> {
    physical_snapshot_with_limits(root, crate::execution_snapshot::RECONSTRUCTION_LIMITS)
}

#[cfg(unix)]
pub(super) fn read_source_bytes(
    reader: impl std::io::Read,
    limit: usize,
) -> Result<Vec<u8>, NativeGateError> {
    use std::io::Read;
    let read_limit = limit
        .checked_add(1)
        .and_then(|value| u64::try_from(value).ok())
        .ok_or_else(|| NativeGateError::Unsupported("source byte bound".into()))?;
    let mut bytes = Vec::new();
    reader.take(read_limit).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(NativeGateError::Unsupported("source byte bound".into()));
    }
    Ok(bytes)
}

#[cfg(unix)]
pub(super) fn read_source_file(
    path: &Path,
    limit: usize,
) -> Result<(EntryKind, Vec<u8>), NativeGateError> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() {
        return Err(NativeGateError::Mismatch);
    }
    if opened.len() > u64::try_from(limit).unwrap_or(u64::MAX) {
        return Err(NativeGateError::Unsupported("source byte bound".into()));
    }
    let kind = if opened.permissions().mode() & 0o111 != 0 {
        EntryKind::Executable
    } else {
        EntryKind::Regular
    };
    Ok((kind, read_source_bytes(file, limit)?))
}
