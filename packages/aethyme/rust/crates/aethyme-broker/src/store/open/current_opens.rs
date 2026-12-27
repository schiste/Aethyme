//! Open the current database without migrating.

use super::*;

impl BrokerStore {
    /// Open the repository database only when its persisted schema is already
    /// current. Unlike [`Self::open_snapshot_in_repo`], this path never creates
    /// an in-memory database or a migrated temporary copy. Readiness uses it to
    /// keep the absence and age of broker state observable facts.
    pub(crate) fn open_current_read_only_in_repo(repo_root: &Path) -> Result<Self, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let path = crate::broker_db_path(&repository_root)?;
        Self::open_current_read_only(path, |path| {
            super::super::repository_identity::RepositoryBindingScope::capture(
                &repository_root,
                path,
            )
        })
    }

    /// For the hook's advisory path only. The caller supplies a conventional
    /// main checkout and Git common directory proven by the linked checkout's
    /// bidirectional registration. An unbound or different database falls
    /// back to ordinary Git discovery.
    pub(crate) fn open_hook_snapshot(main_root: &Path, common: &Path) -> Result<Self, BrokerError> {
        let path = crate::broker_db_path(main_root)?;
        let scope = super::super::repository_identity::RepositoryBindingScope::from_resolved(
            main_root.to_path_buf(),
            common.to_path_buf(),
            &path,
            false,
        )?;
        let store = Self::open_current_read_only(path, |_| Ok(scope.clone()))?;
        let binding = store.repository_worktree_binding()?;
        if binding.repository_root.as_deref() != Some(main_root)
            || binding.git_common_dir.as_deref() != Some(common)
            || binding.broker_db_path.as_deref() != Some(scope.broker_db_path.as_path())
            || binding.repository_key.as_deref() != Some(scope.repository_key.as_str())
            || scope.repository_uuid.is_none()
            || binding.repository_uuid != scope.repository_uuid
        {
            return Err(BrokerError::InvalidRepositoryWorktreeBinding(
                "hook snapshot does not match a bound repository".into(),
            ));
        }
        Ok(store)
    }

    fn open_current_read_only(
        path: PathBuf,
        scope: impl FnOnce(
            &Path,
        ) -> Result<
            super::super::repository_identity::RepositoryBindingScope,
            BrokerError,
        >,
    ) -> Result<Self, BrokerError> {
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        crate::db_busy::install_handler(&conn, &path)?;
        let found = schema::current_version(&conn)?;
        if found != crate::SCHEMA_VERSION {
            return Err(BrokerError::SnapshotSchemaMismatch {
                found,
                minimum: crate::SCHEMA_VERSION,
                maximum: crate::SCHEMA_VERSION,
            });
        }
        conn.pragma_update(None, "query_only", true)?;
        Ok(Self {
            conn,
            binding_scope: Some(scope(&path)?),
            path,
            _snapshot_dir: None,
        })
    }

    /// Open a repository's broker database for a best-effort write, or decline.
    ///
    /// `Ok(None)` means there is nothing this binary may safely write to: no
    /// database exists yet, or the one that does is at a different schema
    /// version. Neither is an error. The caller is telemetry, and telemetry
    /// must never be the write that brings a repository's broker state into
    /// existence or moves it forward.
    ///
    /// #163: a test binary's working directory is its crate directory inside a
    /// real checkout, so the post-command metric hook resolved the developer's
    /// live database through `main_root()` and called `migrate` on it. On a
    /// branch that added a migration, `cargo test --workspace` moved the shared
    /// database ahead of every installed binary on the machine -- silently, and
    /// before the branch merged. Declining is the fix rather than redirecting,
    /// because the redirect ([`crate::BROKER_DB_ENV`]) only helps a harness that
    /// remembers to set it, and the developer in the bug report had not.
    pub fn open_current_in_repo(repo_root: &Path) -> Result<Option<Self>, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let path = crate::broker_db_path(&repository_root)?;
        Self::open_current_repository_path(&repository_root, &path)
    }
}
