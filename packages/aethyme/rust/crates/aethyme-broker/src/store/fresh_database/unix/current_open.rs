//! Open a verified current database.

use super::*;

pub(super) fn open_verified_current(
    db_path: &Path,
    logical_path: &Path,
    identity: &VerifiedRepositoryIdentity,
    binding_scope: &super::super::repository_identity::RepositoryBindingScope,
) -> Result<BrokerStore, BrokerError> {
    let connect = crate::phase_telemetry::span("store_connect");
    let mut connection = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    crate::db_busy::configure_writer(&mut connection, logical_path)?;
    connection.pragma_update(None, "journal_mode", "wal")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    drop(connect);
    {
        let _span = crate::phase_telemetry::span("store_schema_check");
        schema::migrate(&connection)?;
    }
    let store = BrokerStore {
        conn: connection,
        path: logical_path.to_path_buf(),
        _snapshot_dir: None,
        binding_scope: Some(binding_scope.clone()),
    };
    let binding = store.repository_worktree_binding()?;
    if binding.origin != Some(identity.origin)
        || binding.state != identity.state
        || binding.repository_root.as_deref() != Some(identity.repository_root.as_path())
        || binding.git_common_dir.as_deref() != Some(identity.git_common_dir.as_path())
        || binding.repository_key.as_deref() != Some(identity.repository_key.as_str())
        || binding.broker_db_path.as_deref() != Some(identity.broker_db_path.as_path())
        || binding.bootstrap_nonce.as_deref() != identity.bootstrap_nonce.as_deref()
    {
        return Err(refusal(
            "repository identity changed while opening the published database",
        ));
    }
    Ok(store)
}

pub(super) fn same_inode(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}
