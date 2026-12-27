//! Verify a legacy database file before binding it.

use super::*;

#[cfg(unix)]
pub(in super::super) fn verify_legacy_database_file_for_binding(
    path: &Path,
) -> Result<(), BrokerError> {
    unix::verify_legacy_database_file_for_binding(path)
}

#[cfg(not(unix))]
pub(in super::super) fn verify_legacy_database_file_for_binding(
    _path: &Path,
) -> Result<(), BrokerError> {
    Err(BrokerError::InvalidRepositoryWorktreeBinding(
        "legacy repository binding writes require Unix no-follow file checks".to_owned(),
    ))
}
