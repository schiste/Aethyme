//! Reserve, complete or flag a fresh worktree root.

use super::*;

impl BrokerStore {
    /// Reserve exactly one fresh root after external preflight has selected it.
    /// The identity fields must still match the fresh database's bootstrap
    /// record; retries cannot switch roots after this point.
    // Runtime callers are added with the reviewed bootstrap transition.
    #[allow(dead_code)]
    pub(crate) fn reserve_fresh_repository_worktree_root(
        &mut self,
        reservation: &FreshRepositoryRootReservation,
    ) -> Result<RepositoryWorktreeBinding, BrokerError> {
        validate_repository_identity(&reservation.identity)?;
        validate_reservation(reservation)?;
        let binding_scope = self.binding_scope.clone();
        with_durable_binding_transaction(&mut self.conn, |tx| {
            ensure_current_binding_schema(tx)?;
            let current = read_repository_worktree_binding(tx, binding_scope.as_ref())?;
            ensure_state(
                current.state,
                RepositoryWorktreeBindingState::FreshUnbound,
                RepositoryWorktreeBindingState::FreshReserved,
            )?;
            ensure_fresh_identity_matches(&current, &reservation.identity)?;
            let now = super::super::now_ms();
            let changed = tx.execute(
                "UPDATE repository_worktree_binding
                 SET state = 'fresh_reserved', worktree_root = ?1, root_layout = ?2,
                     root_source = ?3, reservation_digest = ?4,
                     parent_identity_json = ?5, updated_at_ms = ?6
                 WHERE binding_id = ?8 AND state = 'fresh_unbound' AND origin = 'fresh'
                   AND bootstrap_nonce = ?7",
                params![
                    encode_path(&reservation.worktree_root),
                    reservation.layout.as_str(),
                    root_source_db_value(reservation.source),
                    reservation.reservation_digest,
                    reservation.parent_identity_json,
                    now,
                    reservation.identity.bootstrap_nonce,
                    current.binding_id,
                ],
            )?;
            if changed != 1 {
                return Err(invalid_binding(
                    "fresh root reservation lost its compare-and-set".to_owned(),
                ));
            }
            crate::schema::record_min_compatible_schema_floor(tx, 54)?;
            Ok(())
        })?;
        self.repository_worktree_binding()
    }

    /// Record that the reserved fresh path needs a future reviewed recovery.
    /// No automated recovery command currently exists for this state; retain
    /// the database and filesystem evidence rather than editing either one.
    /// This state is deliberately not a fallback: only the same reservation
    /// can later be completed.
    // Runtime callers are added with the reviewed bootstrap transition.
    #[allow(dead_code)]
    pub(crate) fn mark_repository_worktree_recovery_required(
        &mut self,
        bootstrap_nonce: &str,
        reservation_digest: &str,
    ) -> Result<RepositoryWorktreeBinding, BrokerError> {
        validate_hex_digest(reservation_digest, "reservation digest")?;
        let binding_scope = self.binding_scope.clone();
        with_durable_binding_transaction(&mut self.conn, |tx| {
            ensure_current_binding_schema(tx)?;
            let current = read_repository_worktree_binding(tx, binding_scope.as_ref())?;
            ensure_state(
                current.state,
                RepositoryWorktreeBindingState::FreshReserved,
                RepositoryWorktreeBindingState::RecoveryRequired,
            )?;
            if current.bootstrap_nonce.as_deref() != Some(bootstrap_nonce)
                || current.reservation_digest.as_deref() != Some(reservation_digest)
            {
                return Err(invalid_binding(
                    "recovery identity does not match the reserved root".to_owned(),
                ));
            }
            let changed = tx.execute(
                "UPDATE repository_worktree_binding
                 SET state = 'recovery_required', updated_at_ms = ?1
                 WHERE binding_id = ?4 AND state = 'fresh_reserved'
                   AND bootstrap_nonce = ?2 AND reservation_digest = ?3",
                params![
                    super::super::now_ms(),
                    bootstrap_nonce,
                    reservation_digest,
                    current.binding_id
                ],
            )?;
            if changed != 1 {
                return Err(invalid_binding(
                    "recovery transition lost its compare-and-set".to_owned(),
                ));
            }
            Ok(())
        })?;
        self.repository_worktree_binding()
    }

    /// Complete only the root already reserved by a fresh bootstrap. The
    /// caller must verify the marker and observed root identity before passing
    /// the evidence here.
    // Runtime callers are added with the reviewed bootstrap transition.
    #[allow(dead_code)]
    pub(crate) fn complete_fresh_repository_worktree_binding(
        &mut self,
        identity: &RepositoryRootIdentity,
        reservation_digest: &str,
        worktree_identity_json: &str,
    ) -> Result<RepositoryWorktreeBinding, BrokerError> {
        validate_repository_identity(identity)?;
        validate_hex_digest(reservation_digest, "reservation digest")?;
        validate_identity_json(worktree_identity_json, "worktree identity")?;
        let prior = self.repository_worktree_binding()?;
        if !matches!(
            prior.state,
            RepositoryWorktreeBindingState::FreshReserved
                | RepositoryWorktreeBindingState::RecoveryRequired
        ) {
            return Err(transition_error(
                prior.state,
                RepositoryWorktreeBindingState::Bound,
            ));
        }
        ensure_fresh_identity_matches(&prior, identity)?;
        if prior.reservation_digest.as_deref() != Some(reservation_digest)
            || prior.worktree_root.is_none()
            || prior.root_layout.is_none()
            || prior.root_source.is_none()
            || prior.parent_identity_json.is_none()
        {
            return Err(invalid_binding(
                "completion does not match a complete root reservation",
            ));
        }
        let mut binding_scope = self.binding_scope.clone().ok_or_else(|| {
            invalid_binding("fresh completion requires a captured repository scope")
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
            if !matches!(
                current.state,
                RepositoryWorktreeBindingState::FreshReserved
                    | RepositoryWorktreeBindingState::RecoveryRequired
            ) {
                return Err(transition_error(
                    current.state,
                    RepositoryWorktreeBindingState::Bound,
                ));
            }
            ensure_fresh_identity_matches(&current, identity)?;
            if current.reservation_digest.as_deref() != Some(reservation_digest)
                || current.worktree_root.is_none()
                || current.root_layout.is_none()
                || current.root_source.is_none()
                || current.parent_identity_json.is_none()
            {
                return Err(invalid_binding(
                    "completion does not match a complete root reservation".to_owned(),
                ));
            }
            let changed = tx.execute(
                "UPDATE repository_worktree_binding
                 SET state = 'bound', worktree_identity_json = ?1, updated_at_ms = ?2,
                     repository_uuid = ?5
                 WHERE binding_id = ?6 AND origin = 'fresh'
                   AND state IN ('fresh_reserved', 'recovery_required')
                   AND bootstrap_nonce = ?3 AND reservation_digest = ?4",
                params![
                    worktree_identity_json,
                    super::super::now_ms(),
                    identity.bootstrap_nonce,
                    reservation_digest,
                    uuid,
                    current.binding_id,
                ],
            )?;
            if changed != 1 {
                return Err(invalid_binding(
                    "fresh root completion lost its compare-and-set".to_owned(),
                ));
            }
            crate::schema::record_min_compatible_schema_floor(tx, 54)?;
            Ok(())
        })?;
        self.repository_worktree_binding()
    }
}
