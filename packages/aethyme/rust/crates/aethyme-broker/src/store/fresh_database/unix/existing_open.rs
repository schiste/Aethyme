//! Open an existing database under lock.

use super::*;

pub(super) fn open_existing(repo_root: &Path, paths: &DbPaths) -> Result<BrokerStore, BrokerError> {
    let header = {
        let _span = crate::phase_telemetry::span("store_header_probe");
        read_header(paths)?
    };
    if let Some(binding) = header.binding.as_ref()
        && binding.state != RepositoryWorktreeBindingState::LegacyUnbound
    {
        let _bootstrap_lock = {
            let _span = crate::phase_telemetry::span("store_bootstrap_lock");
            acquire_bootstrap_lock(paths)?
        };
        verify_parent(paths)?;
        if lstat_optional(&paths.final_path)?.is_none()
            || lstat_optional(&paths.stage_path)?.is_some()
        {
            return Err(refusal(
                "fresh database names changed while waiting for the bootstrap lock",
            ));
        }
        return open_existing_locked(repo_root, paths, true);
    }
    BrokerStore::open(&paths.logical_path)
}

/// Open an existing database while the caller holds the bootstrap lock.
/// For the fast path, `require_nonlegacy` records that a read-only probe
/// already found a v54 identity-bound row; if that row changed while the
/// lock was acquired, refuse instead of falling back to legacy migration.
pub(super) fn open_existing_locked(
    repo_root: &Path,
    paths: &DbPaths,
    require_nonlegacy: bool,
) -> Result<BrokerStore, BrokerError> {
    let header = {
        let _span = crate::phase_telemetry::span("store_header_probe");
        check_existing_sidecars(paths, &paths.final_path)?;
        read_header(paths)?
    };
    if let Some(binding) = header.binding.as_ref()
        && binding.state != RepositoryWorktreeBindingState::LegacyUnbound
    {
        let base = {
            let _span = crate::phase_telemetry::span("store_identity_base");
            capture_identity_base(repo_root, &paths.final_path)?
        };
        let identity = validate_binding_identity(binding, &base)?;
        if header.floor.unwrap_or_default() < 54 {
            return Err(refusal(
                "nonlegacy repository binding exists below compatibility floor 54",
            ));
        }
        let proof = match identity.origin {
            RepositoryWorktreeBindingOrigin::Fresh
                if binding.state == RepositoryWorktreeBindingState::FreshUnbound =>
            {
                DatabaseProof::PublishedUnbound { expected_links: 1 }
            }
            RepositoryWorktreeBindingOrigin::Fresh => {
                DatabaseProof::PublishedIdentityOnly { expected_links: 1 }
            }
            RepositoryWorktreeBindingOrigin::Legacy => {
                DatabaseProof::PublishedLegacyBound { expected_links: 1 }
            }
        };
        let verified = {
            let _span = crate::phase_telemetry::span("store_verify_database");
            verify_database(paths, &paths.final_path, &base, proof)?
        };
        if verified.identity != identity {
            return Err(refusal(
                "repository database identity changed between read-only checks",
            ));
        }
        check_existing_sidecars(paths, &paths.final_path)?;
        return open_verified_current(
            &paths.final_path,
            &paths.logical_path,
            &identity,
            &paths.binding_scope,
        );
    }
    if require_nonlegacy {
        return Err(refusal(
            "fresh database binding changed while waiting for the bootstrap lock",
        ));
    }
    BrokerStore::open(&paths.logical_path)
}
