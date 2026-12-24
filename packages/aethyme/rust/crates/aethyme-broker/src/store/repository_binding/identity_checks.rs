//! Check identities and reservations.

use super::*;

pub(super) fn ensure_fresh_identity_matches(
    record: &RepositoryWorktreeBinding,
    identity: &RepositoryRootIdentity,
) -> Result<(), BrokerError> {
    if record.origin != Some(RepositoryWorktreeBindingOrigin::Fresh)
        || record.repository_root.as_deref() != Some(identity.repository_root.as_path())
        || record.git_common_dir.as_deref() != Some(identity.git_common_dir.as_path())
        || record.repository_key.as_deref() != Some(identity.repository_key.as_str())
        || record.broker_db_path.as_deref() != Some(identity.broker_db_path.as_path())
        || record.bootstrap_nonce.as_deref() != Some(identity.bootstrap_nonce.as_str())
    {
        return Err(invalid_binding(
            "repository identity differs from the fresh bootstrap".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_repository_identity(
    identity: &RepositoryRootIdentity,
) -> Result<(), BrokerError> {
    validate_absolute_path(&identity.repository_root, "repository root")?;
    validate_absolute_path(&identity.git_common_dir, "Git common directory")?;
    validate_absolute_path(&identity.broker_db_path, "broker database path")?;
    validate_repository_key(&identity.repository_key)?;
    validate_bootstrap_nonce(&identity.bootstrap_nonce)?;
    Ok(())
}

pub(super) fn validate_reservation(
    reservation: &FreshRepositoryRootReservation,
) -> Result<(), BrokerError> {
    validate_absolute_path(&reservation.worktree_root, "worktree root")?;
    validate_hex_digest(&reservation.reservation_digest, "reservation digest")?;
    validate_identity_json(&reservation.parent_identity_json, "parent identity")
}

pub(super) fn validate_legacy_binding(
    confirmation: &LegacyRepositoryRootConfirmation,
) -> Result<(), BrokerError> {
    validate_absolute_path(&confirmation.repository_root, "repository root")?;
    validate_absolute_path(&confirmation.git_common_dir, "Git common directory")?;
    validate_absolute_path(&confirmation.broker_db_path, "broker database path")?;
    validate_absolute_path(&confirmation.worktree_root, "worktree root")?;
    validate_repository_key(&confirmation.repository_key)?;
    validate_identity_json(&confirmation.parent_identity_json, "parent identity")?;
    validate_identity_json(&confirmation.worktree_identity_json, "worktree identity")
}
