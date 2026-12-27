//! The identities and digests of a fresh-root reservation.

use super::*;

pub(super) fn fresh_root_identity(
    binding: &crate::store::repository_binding::RepositoryWorktreeBinding,
    main_root: &Path,
    repo: &GitRepo,
    database_path: &Path,
) -> Result<crate::store::repository_binding::RepositoryRootIdentity, BrokerOpError> {
    use crate::store::repository_binding::{
        RepositoryRootIdentity, RepositoryWorktreeBindingOrigin, RepositoryWorktreeBindingState,
    };

    let refusal = |reason: String| BrokerOpError::WorktreeRootUnavailable {
        path: main_root.to_path_buf(),
        reason,
    };
    if binding.state != RepositoryWorktreeBindingState::FreshUnbound
        || binding.origin != Some(RepositoryWorktreeBindingOrigin::Fresh)
    {
        return Err(refusal(
            "only a fresh-unbound database may reserve its first root".into(),
        ));
    }
    let repository_root = binding
        .repository_root
        .clone()
        .ok_or_else(|| refusal("fresh binding has no repository root".into()))?;
    let git_common_dir = binding
        .git_common_dir
        .clone()
        .ok_or_else(|| refusal("fresh binding has no Git common directory".into()))?;
    let repository_key = binding
        .repository_key
        .clone()
        .ok_or_else(|| refusal("fresh binding has no repository key".into()))?;
    let broker_db_path = binding
        .broker_db_path
        .clone()
        .ok_or_else(|| refusal("fresh binding has no broker database path".into()))?;
    let bootstrap_nonce = binding
        .bootstrap_nonce
        .clone()
        .ok_or_else(|| refusal("fresh binding has no bootstrap nonce".into()))?;
    let current_repository_root = main_root
        .canonicalize()
        .map_err(|error| refusal(format!("cannot verify repository root: {error}")))?;
    let current_git_common_dir = repo
        .git_common_dir()?
        .canonicalize()
        .map_err(|error| refusal(format!("cannot verify Git common directory: {error}")))?;
    let current_repository_key =
        crate::host_state::repository_key(&current_repository_root, Some(&current_git_common_dir));
    let current_database_path = database_path
        .canonicalize()
        .map_err(|error| refusal(format!("cannot verify broker database path: {error}")))?;
    if repository_root != current_repository_root
        || git_common_dir != current_git_common_dir
        || repository_key != current_repository_key
        || broker_db_path != current_database_path
    {
        return Err(refusal(
            "fresh database identity differs from this repository or database path".into(),
        ));
    }
    Ok(RepositoryRootIdentity {
        repository_root,
        git_common_dir,
        repository_key,
        broker_db_path,
        bootstrap_nonce,
    })
}

pub(super) fn fresh_root_recovery_identity(
    binding: &crate::store::repository_binding::RepositoryWorktreeBinding,
    main_root: &Path,
    repo: &GitRepo,
    database_path: &Path,
) -> Result<
    (
        crate::store::repository_binding::RepositoryRootIdentity,
        PathBuf,
        crate::store::repository_binding::RepositoryWorktreeRootLayout,
        WorktreeRootSource,
        BoundDirectoryIdentity,
    ),
    BrokerOpError,
> {
    use crate::store::repository_binding::{
        RepositoryRootIdentity, RepositoryWorktreeBindingOrigin, RepositoryWorktreeBindingState,
    };

    let refuse = |reason: String| BrokerOpError::WorktreeRootUnavailable {
        path: binding
            .worktree_root
            .clone()
            .unwrap_or_else(|| main_root.to_path_buf()),
        reason,
    };
    if !matches!(
        binding.state,
        RepositoryWorktreeBindingState::FreshReserved
            | RepositoryWorktreeBindingState::RecoveryRequired
    ) || binding.origin != Some(RepositoryWorktreeBindingOrigin::Fresh)
    {
        return Err(refuse(
            "fresh-root recovery requires a fresh_reserved or recovery_required binding".into(),
        ));
    }
    let repository_root = binding
        .repository_root
        .clone()
        .ok_or_else(|| refuse("fresh reservation has no repository root".into()))?;
    let git_common_dir = binding
        .git_common_dir
        .clone()
        .ok_or_else(|| refuse("fresh reservation has no Git common directory".into()))?;
    let repository_key = binding
        .repository_key
        .clone()
        .ok_or_else(|| refuse("fresh reservation has no repository key".into()))?;
    let broker_db_path = binding
        .broker_db_path
        .clone()
        .ok_or_else(|| refuse("fresh reservation has no broker database path".into()))?;
    let bootstrap_nonce = binding
        .bootstrap_nonce
        .clone()
        .ok_or_else(|| refuse("fresh reservation has no bootstrap nonce".into()))?;
    let root = binding
        .worktree_root
        .clone()
        .ok_or_else(|| refuse("fresh reservation has no exact worktree root".into()))?;
    let layout = binding
        .root_layout
        .ok_or_else(|| refuse("fresh reservation has no root layout".into()))?;
    let source = binding
        .root_source
        .ok_or_else(|| refuse("fresh reservation has no root source".into()))?;
    let reservation_digest = binding
        .reservation_digest
        .as_deref()
        .ok_or_else(|| refuse("fresh reservation has no reservation digest".into()))?;
    let parent_json = binding
        .parent_identity_json
        .as_deref()
        .ok_or_else(|| refuse("fresh reservation has no parent identity".into()))?;
    if binding.worktree_identity_json.is_some() {
        return Err(refuse(
            "incomplete fresh reservation unexpectedly contains a bound root identity".into(),
        ));
    }
    let expected_parent: BoundDirectoryIdentity = serde_json::from_str(parent_json)
        .map_err(|error| refuse(format!("reserved parent identity is invalid: {error}")))?;
    let parent = root
        .parent()
        .ok_or_else(|| refuse("reserved root has no parent".into()))?;
    if !root.is_absolute() || expected_parent.canonical_path != parent {
        return Err(refuse(
            "reserved root or parent path differs from the persisted exact path".into(),
        ));
    }
    let current_repository_root = main_root
        .canonicalize()
        .map_err(|error| refuse(format!("cannot verify repository root: {error}")))?;
    let current_git_common_dir = repo
        .git_common_dir()?
        .canonicalize()
        .map_err(|error| refuse(format!("cannot verify Git common directory: {error}")))?;
    let current_repository_key =
        crate::host_state::repository_key(&current_repository_root, Some(&current_git_common_dir));
    let current_database_path = database_path
        .canonicalize()
        .map_err(|error| refuse(format!("cannot verify broker database path: {error}")))?;
    if repository_root != current_repository_root
        || git_common_dir != current_git_common_dir
        || repository_key != current_repository_key
        || broker_db_path != current_database_path
    {
        return Err(refuse(
            "fresh reservation identity differs from this repository or broker database".into(),
        ));
    }
    let identity = RepositoryRootIdentity {
        repository_root,
        git_common_dir,
        repository_key,
        broker_db_path,
        bootstrap_nonce,
    };
    let recomputed_reservation =
        fresh_root_reservation_digest(&identity, &root, layout, source, parent_json)?;
    if recomputed_reservation != reservation_digest {
        return Err(refuse(
            "fresh reservation digest does not match its stored root, layout, source, or parent identity".into(),
        ));
    }
    if canonical_prefix(&root)
        .map_err(|reason| refuse(format!("cannot resolve reserved root: {reason}")))?
        != root
    {
        return Err(refuse(
            "reserved root path is not its canonical unresolved name".into(),
        ));
    }
    let actual_parent = bound_directory_identity(parent)
        .map_err(|reason| refuse(format!("cannot verify reserved root parent: {reason}")))?;
    if actual_parent != expected_parent {
        return Err(refuse("reserved root parent identity changed".into()));
    }
    Ok((identity, root, layout, source, expected_parent))
}

pub(super) fn fresh_root_reservation_digest(
    identity: &crate::store::repository_binding::RepositoryRootIdentity,
    root: &Path,
    layout: crate::store::repository_binding::RepositoryWorktreeRootLayout,
    source: WorktreeRootSource,
    parent_identity_json: &str,
) -> Result<String, BrokerOpError> {
    #[derive(serde::Serialize)]
    struct FreshRootReservationDigestInput<'a> {
        repository_root: &'a Path,
        git_common_dir: &'a Path,
        repository_key: &'a str,
        broker_db_path: &'a Path,
        bootstrap_nonce: &'a str,
        worktree_root: &'a Path,
        layout: String,
        source: WorktreeRootSource,
        parent_identity: &'a str,
    }

    let payload = FreshRootReservationDigestInput {
        repository_root: &identity.repository_root,
        git_common_dir: &identity.git_common_dir,
        repository_key: &identity.repository_key,
        broker_db_path: &identity.broker_db_path,
        bootstrap_nonce: &identity.bootstrap_nonce,
        worktree_root: root,
        layout: format!("{layout:?}"),
        source,
        parent_identity: parent_identity_json,
    };
    let bytes = canonical_json_value_bytes(payload).map_err(|error| {
        BrokerOpError::WorktreeRootUnavailable {
            path: root.to_path_buf(),
            reason: format!("cannot encode root reservation identity: {error}"),
        }
    })?;
    Ok(hex_digest(&bytes))
}

/// Serialize a typed digest payload through a JSON value so object keys keep
/// serde_json's canonical map ordering. Unlike `json!`, this reports invalid
/// path encodings instead of panicking while converting a `PathBuf`.
pub(super) fn canonical_json_value_bytes<T: serde::Serialize>(
    payload: T,
) -> Result<Vec<u8>, serde_json::Error> {
    let value = serde_json::to_value(payload)?;
    serde_json::to_vec(&value)
}
