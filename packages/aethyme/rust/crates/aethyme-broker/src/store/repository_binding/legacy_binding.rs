//! Bind a legacy worktree root.

use super::*;

impl BrokerStore {
    /// Bind an existing migrated database only after the plan/apply layer has
    /// rechecked every filesystem and registry fact under its admission lock.
    /// The store enforces the explicit digest and the legacy-only transition;
    /// it does not discover or adopt a path itself.
    // Runtime callers are added with the reviewed legacy-adoption route.
    #[allow(dead_code)]
    pub(crate) fn bind_legacy_repository_worktree(
        &mut self,
        confirmation: &LegacyRepositoryRootConfirmation,
    ) -> Result<RepositoryWorktreeBinding, BrokerError> {
        validate_hex_digest(&confirmation.plan_digest, "plan digest")?;
        validate_hex_digest(&confirmation.confirmed_digest, "confirmation digest")?;
        if confirmation.plan_digest != confirmation.confirmed_digest {
            return Err(BrokerError::RepositoryWorktreeBindingConfirmationMismatch);
        }
        validate_legacy_binding(confirmation)?;
        let prior = self.repository_worktree_binding()?;
        ensure_state(
            prior.state,
            RepositoryWorktreeBindingState::LegacyUnbound,
            RepositoryWorktreeBindingState::Bound,
        )?;
        if prior.origin != Some(RepositoryWorktreeBindingOrigin::Legacy)
            || prior.repository_root.as_deref() != Some(confirmation.repository_root.as_path())
            || prior.git_common_dir.as_deref() != Some(confirmation.git_common_dir.as_path())
            || prior.repository_key.as_deref() != Some(confirmation.repository_key.as_str())
            || prior.broker_db_path.as_deref() != Some(confirmation.broker_db_path.as_path())
        {
            return Err(invalid_binding(
                "legacy confirmation differs from the opened repository scope",
            ));
        }
        let database_path = self.path.clone();
        let mut binding_scope = self.binding_scope.clone().ok_or_else(|| {
            invalid_binding("explicit repository binding requires a captured repository scope")
        })?;
        let uuid = super::super::repository_identity::ensure_repository_uuid_marker(
            &binding_scope.git_common_dir,
            binding_scope.repository_uuid.as_deref(),
        )?;
        binding_scope.repository_uuid = Some(uuid.clone());
        self.binding_scope = Some(binding_scope.clone());
        with_durable_binding_transaction(&mut self.conn, |tx| {
            ensure_current_binding_schema(tx)?;
            let current = read_repository_worktree_binding(tx, Some(&binding_scope))?;
            ensure_state(
                current.state,
                RepositoryWorktreeBindingState::LegacyUnbound,
                RepositoryWorktreeBindingState::Bound,
            )?;
            if current.origin != Some(RepositoryWorktreeBindingOrigin::Legacy)
                || current.repository_root.as_deref()
                    != Some(confirmation.repository_root.as_path())
                || current.git_common_dir.as_deref() != Some(confirmation.git_common_dir.as_path())
                || current.repository_key.as_deref() != Some(confirmation.repository_key.as_str())
                || current.broker_db_path.as_deref() != Some(confirmation.broker_db_path.as_path())
                || current.worktree_root.is_some()
            {
                return Err(invalid_binding(
                    "legacy-unbound row contains unexpected binding data".to_owned(),
                ));
            }
            super::super::fresh_database::verify_legacy_database_file_for_binding(&database_path)?;
            let changed = tx.execute(
                "UPDATE repository_worktree_binding
                 SET state = 'bound', repository_uuid = ?13, origin = 'legacy', path_encoding = ?1,
                     repository_root = ?2, git_common_dir = ?3, repository_key = ?4,
                     broker_db_path = ?5, worktree_root = ?6, root_layout = ?7,
                     root_source = ?8, reservation_digest = ?9,
                     parent_identity_json = ?10, worktree_identity_json = ?11,
                     updated_at_ms = ?12
                 WHERE binding_id = ?14 AND state = 'legacy_unbound' AND origin = 'legacy'",
                params![
                    current_path_encoding(),
                    encode_path(&confirmation.repository_root),
                    encode_path(&confirmation.git_common_dir),
                    confirmation.repository_key,
                    encode_path(&confirmation.broker_db_path),
                    encode_path(&confirmation.worktree_root),
                    confirmation.layout.as_str(),
                    root_source_db_value(confirmation.source),
                    confirmation.plan_digest,
                    confirmation.parent_identity_json,
                    confirmation.worktree_identity_json,
                    super::super::now_ms(),
                    uuid,
                    current.binding_id,
                ],
            )?;
            if changed != 1 {
                return Err(invalid_binding(
                    "legacy binding lost its compare-and-set".to_owned(),
                ));
            }
            crate::schema::record_min_compatible_schema_floor(tx, 54)?;
            Ok(())
        })?;
        self.repository_worktree_binding()
    }
}

pub(super) fn resolve_repository_binding_id(
    conn: &Connection,
    scope: Option<&super::super::repository_identity::RepositoryBindingScope>,
) -> Result<Option<i64>, BrokerError> {
    let Some(scope) = scope else {
        let (count, binding_id): (i64, Option<i64>) = conn.query_row(
            "SELECT COUNT(*), MIN(binding_id) FROM repository_worktree_binding",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        return match (count, binding_id) {
            (0, _) => Ok(None),
            (1, Some(binding_id)) => Ok(Some(binding_id)),
            _ => Err(invalid_binding(
                "database has multiple repository bindings; open it with a repository scope",
            )),
        };
    };

    let encoded_common_dir = encode_path(&scope.git_common_dir);
    let row: Option<(i64, Option<String>, String)> = conn
        .query_row(
            "SELECT binding_id, repository_uuid, state
             FROM repository_worktree_binding WHERE git_common_dir = ?1",
            [&encoded_common_dir],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if let Some((binding_id, stored_uuid, state)) = row {
        match (scope.repository_uuid.as_deref(), stored_uuid.as_deref()) {
            (None, Some(_)) => {
                return Err(invalid_binding(
                    "repository UUID marker is missing for an already-bound repository",
                ));
            }
            (Some(expected), Some(actual)) if expected != actual => {
                return Err(invalid_binding(
                    "repository UUID marker differs from the stored binding",
                ));
            }
            (Some(_), None)
                if !matches!(
                    state.as_str(),
                    "legacy_unbound" | "fresh_unbound" | "fresh_reserved" | "recovery_required"
                ) =>
            {
                return Err(invalid_binding(
                    "bound repository record has no stable UUID",
                ));
            }
            _ => {}
        }
        return Ok(Some(binding_id));
    }

    if let Some(uuid) = scope.repository_uuid.as_deref() {
        let other_repository: Option<(i64, Vec<u8>)> = conn
            .query_row(
                "SELECT binding_id, git_common_dir FROM repository_worktree_binding
                 WHERE repository_uuid = ?1",
                [uuid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if other_repository.is_some() {
            return Err(invalid_binding(
                "repository UUID marker is attached to a different Git common directory",
            ));
        }
        // A marker can be durably published just before the matching database
        // transaction. No row means there is nothing safe to adopt implicitly.
        return Ok(None);
    }

    // Before any repository has been explicitly bound, migration leaves one
    // unscoped legacy placeholder. It may be read without authority and is
    // claimed by the first mutable open; all later repositories get their own
    // unbound row.
    let placeholders: Vec<i64> = conn
        .prepare(
            "SELECT binding_id FROM repository_worktree_binding
             WHERE state = 'legacy_unbound' AND git_common_dir IS NULL
               AND repository_root IS NULL ORDER BY binding_id LIMIT 2",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    match placeholders.as_slice() {
        [binding_id] => Ok(Some(*binding_id)),
        [] => Ok(None),
        _ => Err(invalid_binding(
            "database has multiple unscoped legacy placeholders",
        )),
    }
}
