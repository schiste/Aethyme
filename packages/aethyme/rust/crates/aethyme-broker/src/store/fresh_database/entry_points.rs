//! Open a repository database, creating it when absent.

use super::*;

#[cfg(unix)]
pub(in super::super) fn open_in_repo(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<BrokerStore, BrokerError> {
    unix::open_in_repo(repo_root, requested_db_path)
}

#[cfg(unix)]
pub(in super::super) fn open_existing_for_explicit_recovery(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<BrokerStore, BrokerError> {
    unix::open_existing_for_explicit_recovery(repo_root, requested_db_path)
}

#[cfg(not(unix))]
pub(in super::super) fn open_existing_for_explicit_recovery(
    _repo_root: &Path,
    _requested_db_path: &Path,
) -> Result<BrokerStore, BrokerError> {
    Err(BrokerError::InvalidRepositoryWorktreeBinding(
        "explicit repository binding recovery requires Unix no-follow filesystem checks".to_owned(),
    ))
}

#[cfg(not(unix))]
pub(in super::super) fn open_in_repo(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<BrokerStore, BrokerError> {
    let metadata = match std::fs::symlink_metadata(requested_db_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(BrokerError::InvalidRepositoryWorktreeBinding(
                "safe fresh repository database publication is currently supported only on Unix"
                    .to_owned(),
            ));
        }
        Err(source) => {
            return Err(BrokerError::Io {
                path: requested_db_path.to_path_buf(),
                source,
            });
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(BrokerError::InvalidRepositoryWorktreeBinding(
            "existing broker database is not a regular non-symlink file".to_owned(),
        ));
    }
    let binding_scope = super::super::repository_identity::RepositoryBindingScope::capture(
        repo_root,
        requested_db_path,
    )?;
    let connection = Connection::open_with_flags(
        requested_db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    crate::db_busy::install_handler(&connection, requested_db_path)?;
    let version = schema::current_version(&connection)?;
    if version > crate::SCHEMA_VERSION {
        return Err(BrokerError::SchemaTooNew {
            found: version,
            supported: crate::SCHEMA_VERSION,
        });
    }
    if version == crate::SCHEMA_VERSION {
        let store = BrokerStore {
            conn: connection,
            path: requested_db_path.to_path_buf(),
            _snapshot_dir: None,
            binding_scope: Some(binding_scope),
        };
        if let Some(binding) = store.repository_worktree_binding_optional()?
            && binding.state != RepositoryWorktreeBindingState::LegacyUnbound
        {
            return Err(BrokerError::InvalidRepositoryWorktreeBinding(
                "identity-bound repository databases require safe Unix no-follow verification"
                    .to_owned(),
            ));
        }
    } else {
        drop(connection);
    }
    BrokerStore::open(requested_db_path)
}
