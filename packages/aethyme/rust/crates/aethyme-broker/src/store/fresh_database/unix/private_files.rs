//! Verify private files by identity.

use super::*;

pub(super) fn checked_private_file(
    metadata: &impl GuardMetadata,
    expected_links: u64,
    label: &str,
) -> Result<FileIdentity, BrokerError> {
    if !metadata.is_regular_file()
        || metadata.owner_uid() != effective_uid()
        || metadata.permission_mode() & 0o077 != 0
        || metadata.link_count() != expected_links
    {
        return Err(refusal(format!(
            "{label} must be an owned private regular file with {expected_links} link(s)"
        )));
    }
    Ok(file_identity(metadata))
}

pub(super) fn file_identity(metadata: &impl GuardMetadata) -> FileIdentity {
    FileIdentity {
        device: metadata.device_number(),
        inode: metadata.inode_number(),
        uid: metadata.owner_uid(),
        mode: metadata.permission_mode() & 0o7777,
    }
}

pub(super) fn verify_named_file(
    path: &Path,
    expected: FileIdentity,
    expected_links: u64,
    label: &str,
) -> Result<Metadata, BrokerError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    let actual = checked_private_file(&metadata, expected_links, label)?;
    if actual != expected {
        return Err(refusal(format!("{label} identity changed")));
    }
    Ok(metadata)
}

pub(super) fn open_private_regular(
    path: &Path,
    expected_links: u64,
    label: &str,
) -> Result<(SqliteProbeFile, FileIdentity), BrokerError> {
    let before = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    let expected = checked_private_file(&before, expected_links, label)?;
    let (file, opened) = SqliteProbeFile::open(path, SQLITE_PROBE_MAIN_DATABASE, label)?;
    if checked_private_file(&opened, expected_links, label)? != expected {
        return Err(refusal(format!("{label} changed while opening")));
    }
    verify_named_file(path, expected, expected_links, label)?;
    Ok((file, expected))
}
