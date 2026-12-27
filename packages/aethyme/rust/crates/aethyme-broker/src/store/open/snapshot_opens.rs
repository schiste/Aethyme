//! Open read-only snapshots.

use super::*;

impl BrokerStore {
    /// Open only an existing schema-54 database for explicit worktree-root
    /// recovery. This path can inspect a fully validated UUID publication
    /// prefix but never settles it; ordinary and snapshot opens retain their
    /// strict marker refusal.
    pub(crate) fn open_for_explicit_root_recovery(repo_root: &Path) -> Result<Self, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let path = crate::broker_db_path(&repository_root)?;
        let mut store = super::super::fresh_database::open_existing_for_explicit_recovery(
            &repository_root,
            &path,
        )?;
        store.ensure_repository_binding_scope()?;
        Ok(store)
    }

    /// Open the current broker schema without creating, migrating, or
    /// reconciling any persisted state. Compatibility diagnostics use this
    /// path so an observational command cannot become the write that upgrades
    /// storage or refreshes a session.
    pub fn open_snapshot_in_repo(repo_root: &Path) -> Result<Self, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let path = crate::broker_db_path(&repository_root)?;
        let mut store = Self::open_snapshot_at(&path)?;
        store.binding_scope = Some(
            super::super::repository_identity::RepositoryBindingScope::capture(
                &repository_root,
                &path,
            )?,
        );
        Ok(store)
    }

    /// Open a read-only snapshot for one exact repository database path.
    /// Storage inventory uses this instead of the ambient broker DB override,
    /// then requires the selected binding row to carry the full captured owner
    /// identity before it can authorize root cleanup.
    pub(crate) fn open_snapshot_at_in_repo(
        repo_root: &Path,
        database_path: &Path,
    ) -> Result<Self, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let scope = super::super::repository_identity::RepositoryBindingScope::capture(
            &repository_root,
            database_path,
        )?;
        let mut store = Self::open_snapshot_at(database_path)?;
        store.binding_scope = Some(scope.clone());
        let binding = store.repository_worktree_binding()?;
        if binding.repository_root.as_deref() != Some(scope.repository_root.as_path())
            || binding.git_common_dir.as_deref() != Some(scope.git_common_dir.as_path())
            || binding.repository_key.as_deref() != Some(scope.repository_key.as_str())
            || binding.broker_db_path.as_deref() != Some(scope.broker_db_path.as_path())
            || binding.repository_uuid != scope.repository_uuid
        {
            return Err(BrokerError::InvalidRepositoryWorktreeBinding(
                "owner snapshot binding does not match the selected repository identity".into(),
            ));
        }
        Ok(store)
    }

    /// Open an exact broker database path read-only, without applying the
    /// process-wide repository-database override. Host storage inventory uses
    /// this when joining several repositories' ledgers: one test or embedding
    /// override must not make every owner appear to share the same database.
    pub fn open_snapshot_at(path: &Path) -> Result<Self, BrokerError> {
        let path = path.to_path_buf();
        if !path.is_file() {
            let conn = Connection::open_in_memory()?;
            schema::migrate(&conn)?;
            conn.pragma_update(None, "query_only", true)?;
            return Ok(Self {
                conn,
                path,
                _snapshot_dir: None,
                binding_scope: None,
            });
        }
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        crate::db_busy::install_handler(&conn, &path)?;
        let found = schema::current_version(&conn)?;
        if found > crate::SCHEMA_VERSION && schema::newer_schema_is_compatible(&conn, found)? {
            conn.pragma_update(None, "query_only", true)?;
            return Ok(Self {
                conn,
                path,
                _snapshot_dir: None,
                binding_scope: None,
            });
        }
        if found > crate::SCHEMA_VERSION {
            return Err(BrokerError::SchemaTooNew {
                found,
                supported: crate::SCHEMA_VERSION,
            });
        }
        if found < crate::BROKER_STORAGE_MINIMUM_SCHEMA {
            return Err(BrokerError::SnapshotSchemaMismatch {
                found,
                minimum: crate::BROKER_STORAGE_MINIMUM_SCHEMA,
                maximum: crate::SCHEMA_VERSION,
            });
        }
        if found == crate::SCHEMA_VERSION {
            conn.pragma_update(None, "query_only", true)?;
            return Ok(Self {
                conn,
                path,
                _snapshot_dir: None,
                binding_scope: None,
            });
        }

        // SQLite's VACUUM INTO reads a transactionally consistent image,
        // including WAL contents, into a separate file without altering the
        // source. Migrations then run only on that disposable copy.
        let snapshot_dir = tempfile::tempdir().map_err(|source| BrokerError::Io {
            path: std::env::temp_dir(),
            source,
        })?;
        let snapshot_path = snapshot_dir.path().join("broker-snapshot.db");
        conn.execute("VACUUM INTO ?1", [snapshot_path.to_string_lossy().as_ref()])?;
        drop(conn);
        let snapshot = Connection::open(&snapshot_path)?;
        crate::db_busy::install_handler(&snapshot, &path)?;
        schema::migrate(&snapshot)?;
        snapshot.pragma_update(None, "query_only", true)?;
        Ok(Self {
            conn: snapshot,
            path,
            _snapshot_dir: Some(snapshot_dir),
            binding_scope: None,
        })
    }
}
