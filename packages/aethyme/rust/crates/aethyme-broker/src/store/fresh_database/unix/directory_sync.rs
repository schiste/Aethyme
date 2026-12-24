//! Sync the parent and recheck its identity.

use super::*;

pub(super) fn sync_directory(path: &Path, expected: DirectoryIdentity) -> Result<(), BrokerError> {
    verify_parent_identity(path, expected)?;
    let (directory, _) = open_verified_parent(path, Some(expected))?;
    directory
        .sync_all()
        .map_err(|source| io_error(path, source))
}

fn verify_parent_identity(path: &Path, expected: DirectoryIdentity) -> Result<(), BrokerError> {
    let (directory, _) = open_verified_parent(path, Some(expected))?;
    drop(directory);
    Ok(())
}
