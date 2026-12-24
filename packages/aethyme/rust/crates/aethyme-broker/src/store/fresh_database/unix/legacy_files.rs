//! Verify a legacy database file.

use super::*;

pub(in super::super) fn verify_legacy_database_file_for_binding(
    path: &Path,
) -> Result<(), BrokerError> {
    let (file, identity) = open_legacy_regular(path, 1, "legacy repository database")?;
    drop(file);
    verify_named_legacy_file(path, identity, 1, "legacy repository database")?;
    Ok(())
}

fn checked_legacy_file(
    metadata: &impl GuardMetadata,
    expected_links: u64,
    label: &str,
) -> Result<FileIdentity, BrokerError> {
    if !metadata.is_regular_file()
        || metadata.owner_uid() != effective_uid()
        || metadata.permission_mode() & 0o022 != 0
        || metadata.link_count() != expected_links
    {
        return Err(refusal(format!(
            "{label} must be an owned, non-group/world-writable regular file with {expected_links} link(s)"
        )));
    }
    Ok(file_identity(metadata))
}

pub(super) fn verify_named_legacy_file(
    path: &Path,
    expected: FileIdentity,
    expected_links: u64,
    label: &str,
) -> Result<Metadata, BrokerError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    let actual = checked_legacy_file(&metadata, expected_links, label)?;
    if actual != expected {
        return Err(refusal(format!("{label} identity changed")));
    }
    Ok(metadata)
}

pub(super) fn open_legacy_regular(
    path: &Path,
    expected_links: u64,
    label: &str,
) -> Result<(SqliteProbeFile, FileIdentity), BrokerError> {
    let before = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    let expected = checked_legacy_file(&before, expected_links, label)?;
    let (file, opened) = SqliteProbeFile::open(path, SQLITE_PROBE_MAIN_DATABASE, label)?;
    if checked_legacy_file(&opened, expected_links, label)? != expected {
        return Err(refusal(format!("{label} changed while opening")));
    }
    verify_named_legacy_file(path, expected, expected_links, label)?;
    Ok((file, expected))
}
