//! Reading a GC state file without trusting its path.

use super::*;

#[cfg(unix)]
pub(in super::super) fn read_gc_state_file(
    path: &Path,
    parent: &Path,
    parent_identity: GcStateDirectoryIdentity,
) -> Result<Option<GcStateFileSnapshot>, BrokerOpError> {
    read_gc_state_file_with_link_limit(path, parent, parent_identity, 1)
}

#[cfg(not(unix))]
pub(in super::super) fn read_gc_state_file(
    _path: &Path,
    _parent: &Path,
    _parent_identity: GcStateDirectoryIdentity,
) -> Result<Option<GcStateFileSnapshot>, BrokerOpError> {
    Err(gc_archive_refusal(
        "safe no-follow journal archival is supported only on Unix",
    ))
}

#[cfg(unix)]
pub(in super::super) fn read_gc_state_file_with_link_limit(
    path: &Path,
    parent: &Path,
    parent_identity: GcStateDirectoryIdentity,
    max_links: u64,
) -> Result<Option<GcStateFileSnapshot>, BrokerOpError> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    if gc_state_directory_identity(parent)? != parent_identity {
        return Err(gc_archive_refusal(
            "state directory identity changed during journal archival",
        ));
    }
    let before = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(gc_io(path, source)),
    };
    let before_identity = gc_state_file_identity_with_link_limit(&before, path, max_links)?;
    if before.len() > GC_JOURNAL_ARCHIVE_MAX_BYTES {
        return Err(gc_archive_refusal(format!(
            "journal file exceeds the {} byte archive limit: {}",
            GC_JOURNAL_ARCHIVE_MAX_BYTES,
            path.display()
        )));
    }
    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let mut file = options.open(path).map_err(|source| gc_io(path, source))?;
    let opened = file.metadata().map_err(|source| gc_io(path, source))?;
    let opened_identity = gc_state_file_identity_with_link_limit(&opened, path, max_links)?;
    if opened_identity != before_identity {
        return Err(gc_archive_refusal(format!(
            "journal file identity changed while opening: {}",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    {
        let mut bounded =
            std::io::Read::by_ref(&mut file).take(GC_JOURNAL_ARCHIVE_MAX_BYTES.saturating_add(1));
        bounded
            .read_to_end(&mut bytes)
            .map_err(|source| gc_io(path, source))?;
    }
    if bytes.len() as u64 > GC_JOURNAL_ARCHIVE_MAX_BYTES {
        return Err(gc_archive_refusal(format!(
            "journal file grew beyond the {} byte archive limit while reading: {}",
            GC_JOURNAL_ARCHIVE_MAX_BYTES,
            path.display()
        )));
    }
    let after = std::fs::symlink_metadata(path).map_err(|source| gc_io(path, source))?;
    let after_identity = gc_state_file_identity_with_link_limit(&after, path, max_links)?;
    let opened_after_read = file.metadata().map_err(|source| gc_io(path, source))?;
    if after_identity != opened_identity
        || after.len() != bytes.len() as u64
        || opened_after_read.len() != bytes.len() as u64
    {
        return Err(gc_archive_refusal(format!(
            "journal file changed while reading: {}",
            path.display()
        )));
    }
    if gc_state_directory_identity(parent)? != parent_identity {
        return Err(gc_archive_refusal(
            "state directory identity changed while reading the journal",
        ));
    }
    Ok(Some(GcStateFileSnapshot {
        bytes,
        identity: opened_identity,
        file,
    }))
}

#[cfg(not(unix))]
pub(in super::super) fn read_gc_state_file_with_link_limit(
    _path: &Path,
    _parent: &Path,
    _parent_identity: GcStateDirectoryIdentity,
    _max_links: u64,
) -> Result<Option<GcStateFileSnapshot>, BrokerOpError> {
    Err(gc_archive_refusal(
        "safe no-follow journal archival is supported only on Unix",
    ))
}
