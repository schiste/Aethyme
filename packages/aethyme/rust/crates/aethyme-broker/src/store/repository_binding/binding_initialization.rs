//! Establish the binding scope and a fresh binding.

use super::*;

impl BrokerStore {
    /// Attach this mutable store to one repository's unbound record. This is
    /// ordinary database bookkeeping only: it never creates a filesystem
    /// marker or grants a worktree-root binding.
    pub(crate) fn ensure_repository_binding_scope(&mut self) -> Result<(), BrokerError> {
        let Some(scope) = self.binding_scope.clone() else {
            return Ok(());
        };
        validate_absolute_path(&scope.repository_root, "repository root")?;
        validate_absolute_path(&scope.git_common_dir, "Git common directory")?;
        validate_absolute_path(&scope.broker_db_path, "broker database path")?;
        validate_repository_key(&scope.repository_key)?;
        if self
            .repository_worktree_binding_optional()?
            .is_some_and(|binding| binding.git_common_dir.is_some())
        {
            return Ok(());
        }
        with_durable_binding_transaction(&mut self.conn, |tx| {
            ensure_current_binding_schema(tx)?;
            let current = read_repository_worktree_binding_optional(tx, Some(&scope))?;
            match current {
                Some(current) if current.git_common_dir.is_some() => Ok(()),
                Some(current)
                    if current.state == RepositoryWorktreeBindingState::LegacyUnbound
                        && current.origin == Some(RepositoryWorktreeBindingOrigin::Legacy)
                        && current.repository_root.is_none()
                        && current.repository_uuid.is_none()
                        && scope.repository_uuid.is_none() =>
                {
                    let changed = tx.execute(
                        "UPDATE repository_worktree_binding
                         SET path_encoding = ?1, repository_root = ?2, git_common_dir = ?3,
                             repository_key = ?4, broker_db_path = ?5, updated_at_ms = ?6
                         WHERE binding_id = ?7 AND state = 'legacy_unbound'
                           AND origin = 'legacy' AND git_common_dir IS NULL
                           AND repository_root IS NULL AND repository_uuid IS NULL",
                        params![
                            current_path_encoding(),
                            encode_path(&scope.repository_root),
                            encode_path(&scope.git_common_dir),
                            scope.repository_key,
                            encode_path(&scope.broker_db_path),
                            super::super::now_ms(),
                            current.binding_id,
                        ],
                    )?;
                    if changed != 1 {
                        return Err(invalid_binding(
                            "repository scope registration lost its compare-and-set",
                        ));
                    }
                    Ok(())
                }
                Some(_) => Err(invalid_binding(
                    "only an unscoped legacy placeholder can be attached to a repository",
                )),
                None if scope.repository_uuid.is_some() => Err(invalid_binding(
                    "stable repository UUID exists without a matching database binding row",
                )),
                None => {
                    tx.execute(
                        "INSERT INTO repository_worktree_binding (
                             repository_uuid, record_schema_version, state, origin,
                             path_encoding, repository_root, git_common_dir, repository_key,
                             broker_db_path, updated_at_ms
                         ) VALUES (NULL, 1, 'legacy_unbound', 'legacy', ?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            current_path_encoding(),
                            encode_path(&scope.repository_root),
                            encode_path(&scope.git_common_dir),
                            scope.repository_key,
                            encode_path(&scope.broker_db_path),
                            super::super::now_ms(),
                        ],
                    )?;
                    Ok(())
                }
            }
        })?;
        self.repository_worktree_binding()?;
        Ok(())
    }

    /// Initialize a database that was created as a private, unpublished fresh
    /// stage. This must not be called for a path opened through the ordinary
    /// legacy migration route. The stage publisher is responsible for proving
    /// that restriction before invoking this transition. The permit can only
    /// be constructed by the fresh-stage implementation in `open.rs`.
    // Staged before the fresh database publisher is wired into `open`.
    #[allow(dead_code)]
    pub(in super::super) fn initialize_fresh_repository_worktree_binding(
        &mut self,
        _permit: &super::super::open::FreshDatabaseStagePermit,
        identity: &RepositoryRootIdentity,
    ) -> Result<RepositoryWorktreeBinding, BrokerError> {
        validate_repository_identity(identity)?;
        let binding_scope = self.binding_scope.clone();
        with_durable_binding_transaction(&mut self.conn, |tx| {
            ensure_current_binding_schema(tx)?;
            let current = read_repository_worktree_binding(tx, binding_scope.as_ref())?;
            ensure_state(
                current.state,
                RepositoryWorktreeBindingState::LegacyUnbound,
                RepositoryWorktreeBindingState::FreshUnbound,
            )?;
            if current.origin != Some(RepositoryWorktreeBindingOrigin::Legacy)
                || current.repository_root.is_some()
                || current.bootstrap_nonce.is_some()
                || current.worktree_root.is_some()
                || current.reservation_digest.is_some()
            {
                return Err(invalid_binding(
                    "legacy-unbound row contains unexpected binding data".to_owned(),
                ));
            }
            let now = super::super::now_ms();
            let changed = tx.execute(
                "UPDATE repository_worktree_binding
                 SET state = 'fresh_unbound', origin = 'fresh', path_encoding = ?1,
                     repository_root = ?2, git_common_dir = ?3, repository_key = ?4,
                     broker_db_path = ?5, bootstrap_nonce = ?6, updated_at_ms = ?7
                 WHERE binding_id = ?8 AND state = 'legacy_unbound' AND origin = 'legacy'",
                params![
                    current_path_encoding(),
                    encode_path(&identity.repository_root),
                    encode_path(&identity.git_common_dir),
                    identity.repository_key,
                    encode_path(&identity.broker_db_path),
                    identity.bootstrap_nonce,
                    now,
                    current.binding_id,
                ],
            )?;
            if changed != 1 {
                return Err(invalid_binding(
                    "fresh bootstrap lost its compare-and-set".to_owned(),
                ));
            }
            crate::schema::record_min_compatible_schema_floor(tx, 54)?;
            Ok(())
        })?;
        self.repository_worktree_binding()
    }
}
