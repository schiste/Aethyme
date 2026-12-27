//! Creating and finding the archive directory.

use super::*;

#[cfg(unix)]
pub(in super::super) fn ensure_gc_journal_archive_directory(
    state_directory: &Path,
    state_identity: GcStateDirectoryIdentity,
) -> Result<(PathBuf, GcStateDirectoryIdentity), BrokerOpError> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};

    if gc_state_directory_identity(state_directory)? != state_identity {
        return Err(gc_archive_refusal(
            "state directory identity changed before archive setup",
        ));
    }
    let archive_directory = state_directory.join(GC_JOURNAL_ARCHIVE_DIRECTORY);
    match std::fs::symlink_metadata(&archive_directory) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.mode(0o700);
            match builder.create(&archive_directory) {
                Ok(()) => {
                    crate::host_state::protect_host_state_path(&archive_directory, true)
                        .map_err(|source| gc_io(&archive_directory, source))?;
                    sync_gc_state_directory(state_directory, state_identity)?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(source) => return Err(gc_io(&archive_directory, source)),
            }
        }
        Err(source) => return Err(gc_io(&archive_directory, source)),
    }
    let identity = gc_state_directory_identity(&archive_directory)?;
    let metadata = std::fs::symlink_metadata(&archive_directory)
        .map_err(|source| gc_io(&archive_directory, source))?;
    if metadata.mode() & 0o077 != 0 {
        return Err(gc_archive_refusal(format!(
            "journal archive directory is not private: {}",
            archive_directory.display()
        )));
    }
    if gc_state_directory_identity(state_directory)? != state_identity
        || gc_state_directory_identity(&archive_directory)? != identity
    {
        return Err(gc_archive_refusal(
            "journal archive directory identity changed during setup",
        ));
    }
    Ok((archive_directory, identity))
}

#[cfg(not(unix))]
pub(in super::super) fn ensure_gc_journal_archive_directory(
    _state_directory: &Path,
    _state_identity: GcStateDirectoryIdentity,
) -> Result<(PathBuf, GcStateDirectoryIdentity), BrokerOpError> {
    Err(gc_archive_refusal(
        "safe no-follow journal archival is supported only on Unix",
    ))
}

#[cfg(unix)]
pub(in super::super) fn existing_gc_journal_archive_directory(
    state_directory: &Path,
    state_identity: GcStateDirectoryIdentity,
) -> Result<Option<(PathBuf, GcStateDirectoryIdentity)>, BrokerOpError> {
    use std::os::unix::fs::MetadataExt;

    if gc_state_directory_identity(state_directory)? != state_identity {
        return Err(gc_archive_refusal(
            "state directory identity changed before archive inspection",
        ));
    }
    let archive_directory = state_directory.join(GC_JOURNAL_ARCHIVE_DIRECTORY);
    let metadata = match std::fs::symlink_metadata(&archive_directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(gc_io(&archive_directory, source)),
    };
    let identity = gc_state_directory_identity(&archive_directory)?;
    if metadata.mode() & 0o077 != 0
        || gc_state_directory_identity(state_directory)? != state_identity
        || gc_state_directory_identity(&archive_directory)? != identity
    {
        return Err(gc_archive_refusal(format!(
            "journal archive directory is not private or changed during inspection: {}",
            archive_directory.display()
        )));
    }
    Ok(Some((archive_directory, identity)))
}

#[cfg(not(unix))]
pub(in super::super) fn existing_gc_journal_archive_directory(
    _state_directory: &Path,
    _state_identity: GcStateDirectoryIdentity,
) -> Result<Option<(PathBuf, GcStateDirectoryIdentity)>, BrokerOpError> {
    Err(gc_archive_refusal(
        "safe no-follow journal archival is supported only on Unix",
    ))
}
