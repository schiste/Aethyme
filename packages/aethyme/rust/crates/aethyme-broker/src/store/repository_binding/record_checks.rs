//! Check a binding record and its state.

use super::*;

pub(super) fn validate_binding_record(
    record: &RepositoryWorktreeBinding,
    encoding: Option<&str>,
) -> Result<(), BrokerError> {
    if record.updated_at_ms < 0 {
        return Err(invalid_binding("negative update timestamp".to_owned()));
    }
    let has_repository_identity = record.repository_root.is_some()
        && record.git_common_dir.is_some()
        && record.repository_key.is_some()
        && record.broker_db_path.is_some();
    let has_root_reservation = record.worktree_root.is_some()
        && record.root_layout.is_some()
        && record.root_source.is_some()
        && record.reservation_digest.is_some()
        && record.parent_identity_json.is_some();
    let expected_shape = match record.state {
        RepositoryWorktreeBindingState::LegacyUnbound => {
            record.origin == Some(RepositoryWorktreeBindingOrigin::Legacy)
                && (if has_repository_identity {
                    encoding == Some(current_path_encoding()) && record.repository_uuid.is_none()
                } else {
                    encoding.is_none()
                        && record.repository_root.is_none()
                        && record.git_common_dir.is_none()
                        && record.repository_key.is_none()
                        && record.broker_db_path.is_none()
                        && record.repository_uuid.is_none()
                })
                && record.bootstrap_nonce.is_none()
                && record.worktree_root.is_none()
                && record.root_layout.is_none()
                && record.root_source.is_none()
                && record.reservation_digest.is_none()
                && record.parent_identity_json.is_none()
                && record.worktree_identity_json.is_none()
        }
        RepositoryWorktreeBindingState::FreshUnbound => {
            record.repository_uuid.is_none()
                && record.origin == Some(RepositoryWorktreeBindingOrigin::Fresh)
                && encoding == Some(current_path_encoding())
                && has_repository_identity
                && record.bootstrap_nonce.is_some()
                && record.worktree_root.is_none()
                && record.root_layout.is_none()
                && record.root_source.is_none()
                && record.reservation_digest.is_none()
                && record.parent_identity_json.is_none()
                && record.worktree_identity_json.is_none()
        }
        RepositoryWorktreeBindingState::FreshReserved
        | RepositoryWorktreeBindingState::RecoveryRequired => {
            record.repository_uuid.is_none()
                && record.origin == Some(RepositoryWorktreeBindingOrigin::Fresh)
                && encoding == Some(current_path_encoding())
                && has_repository_identity
                && record.bootstrap_nonce.is_some()
                && has_root_reservation
                && record.worktree_identity_json.is_none()
        }
        RepositoryWorktreeBindingState::Bound => {
            record.repository_uuid.as_deref().is_some_and(|uuid| {
                super::super::repository_identity::validate_uuid_v4(uuid).is_ok()
            }) && record.origin.is_some()
                && encoding == Some(current_path_encoding())
                && has_repository_identity
                && match record.origin {
                    Some(RepositoryWorktreeBindingOrigin::Legacy) => {
                        record.bootstrap_nonce.is_none()
                    }
                    Some(RepositoryWorktreeBindingOrigin::Fresh) => {
                        record.bootstrap_nonce.is_some()
                    }
                    None => false,
                }
                && has_root_reservation
                && record.worktree_identity_json.is_some()
        }
    };
    if !expected_shape {
        return Err(invalid_binding(format!(
            "row fields do not match state {}",
            record.state.as_str()
        )));
    }
    if let Some(nonce) = &record.bootstrap_nonce {
        validate_bootstrap_nonce(nonce)?;
    }
    if let Some(digest) = &record.reservation_digest {
        validate_hex_digest(digest, "reservation digest")?;
    }
    if let Some(key) = &record.repository_key {
        validate_repository_key(key)?;
    }
    for (path, field) in [
        (record.repository_root.as_deref(), "repository root"),
        (record.git_common_dir.as_deref(), "Git common directory"),
        (record.broker_db_path.as_deref(), "broker database path"),
        (record.worktree_root.as_deref(), "worktree root"),
    ] {
        if let Some(path) = path {
            validate_absolute_path(path, field)?;
        }
    }
    if let Some(identity) = &record.parent_identity_json {
        validate_identity_json(identity, "parent identity")?;
    }
    if let Some(identity) = &record.worktree_identity_json {
        validate_identity_json(identity, "worktree identity")?;
    }
    Ok(())
}

pub(super) fn ensure_current_binding_schema(conn: &Connection) -> Result<(), BrokerError> {
    let found = crate::schema::current_version(conn)?;
    if found != crate::schema::SCHEMA_VERSION || found < REPOSITORY_BINDING_SCHEMA_VERSION {
        return Err(invalid_binding(format!(
            "transition requires current schema {} (repository bindings were introduced in schema {}), found {found}",
            crate::schema::SCHEMA_VERSION,
            REPOSITORY_BINDING_SCHEMA_VERSION,
        )));
    }
    Ok(())
}

pub(super) fn ensure_state(
    current: RepositoryWorktreeBindingState,
    expected: RepositoryWorktreeBindingState,
    requested: RepositoryWorktreeBindingState,
) -> Result<(), BrokerError> {
    if current != expected {
        return Err(transition_error(current, requested));
    }
    Ok(())
}

pub(super) fn transition_error(
    current: RepositoryWorktreeBindingState,
    requested: RepositoryWorktreeBindingState,
) -> BrokerError {
    BrokerError::RepositoryWorktreeBindingTransition {
        current: current.as_str().to_owned(),
        requested: requested.as_str().to_owned(),
    }
}
