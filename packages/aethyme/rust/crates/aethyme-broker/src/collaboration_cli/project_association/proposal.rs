//! Proposal nonces and checking both sides.

use super::*;

pub(super) fn new_proposal_nonce() -> Result<ProjectAssociationNonce, Failure> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Failure::domain("clock", error.to_string()))?
        .as_nanos();
    let sequence = ASSOCIATION_PROPOSAL_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mut digest = Sha256::new();
    digest.update(ASSOCIATION_NONCE_DOMAIN);
    digest.update(timestamp.to_be_bytes());
    digest.update(std::process::id().to_be_bytes());
    digest.update(sequence.to_be_bytes());
    ProjectAssociationNonce::parse(format!("sha256:{:x}", digest.finalize()))
        .map_err(|error| Failure::domain("invalid_proposal_nonce", error.to_string()))
}

pub(super) fn validate_association_sides(
    association: &ProjectAssociationDescriptor,
    local: &ProjectContext,
    peer: &ProjectContext,
) -> Result<(), Failure> {
    if local.root == peer.root || local.main_root == peer.main_root {
        return Err(Failure::refused(
            "same_repository",
            "an association needs two distinct repository clones",
            "choose an independently enrolled clone of the peer project",
        ));
    }
    if local.key.as_str() != association.local_project_key()
        || peer.key.as_str() != association.peer_project_key()
        || local.binding.project_id() != association.local_project_id()
        || peer.binding.project_id() != association.peer_project_id()
        || local.binding.descriptor_record_id() != association.local_descriptor_record_id()
        || peer.binding.descriptor_record_id() != association.peer_descriptor_record_id()
        || local.binding.descriptor().anchor_snapshot() != association.local_anchor_snapshot()
        || peer.binding.descriptor().anchor_snapshot() != association.peer_anchor_snapshot()
        || local.binding.project_id() == peer.binding.project_id()
    {
        return Err(Failure::refused(
            "association_binding_mismatch",
            "the proposal does not match the exact independently approved bindings on both sides",
            "propose a new association from the current committed descriptors and approved bindings",
        ));
    }
    Ok(())
}

pub(super) struct StoredAssociation {
    pub(super) descriptor: ProjectAssociationDescriptor,
    pub(super) status: String,
}

pub(super) fn persisted_revocation_matches_local_project(
    main_root: &Path,
    worktree: &Path,
    record_id: &RecordId,
) -> Result<bool, Failure> {
    let Ok(local) = inspect_project(main_root, worktree) else {
        return Ok(false);
    };
    let stored = match load_association_row(&local._store, record_id) {
        Ok(stored) => stored,
        Err(error)
            if matches!(
                error.code.as_str(),
                "association_missing" | "association_schema_unavailable"
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    Ok(stored.status == "revoked"
        && stored.descriptor.local_project_key() == local.key.as_str()
        && stored.descriptor.local_project_id() == local.binding.project_id())
}
