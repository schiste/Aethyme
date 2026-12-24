//! Resolving a mapping of an association.

use super::*;

/// Resolve one mapping only after rebuilding its local authorization from the
/// current repositories and stores. The temporary token never leaves this
/// call and cannot be deserialized or supplied by a caller.
pub(crate) fn resolve_associated_mapping(
    local_repository: &Path,
    peer_repository: &Path,
    association_record_id: &RecordId,
    profile: &RecordId,
    claim_bytes: &[u8],
    evidence_bytes: &[&[u8]],
) -> MappingResolution {
    use crate::collaboration_cli::project_association;
    use crate::collaboration_identity_store::{self as identity_store, IdentityStateResolution};

    let (local_root, local_main_root) =
        match project_association::repository_roots(local_repository) {
            Ok(roots) => roots,
            Err(_) => return MappingResolution::Unknown("local_repository_unavailable"),
        };
    let (peer_root, peer_main_root) = match project_association::repository_roots(peer_repository) {
        Ok(roots) => roots,
        Err(_) => return MappingResolution::Unknown("peer_repository_unavailable"),
    };
    if local_root == peer_root || local_main_root == peer_main_root {
        return MappingResolution::Unknown("same_repository_side");
    }
    let local = match project_association::inspect_project(&local_main_root, &local_root) {
        Ok(context) => context,
        Err(_) => return MappingResolution::Unknown("local_binding_unavailable"),
    };
    let peer = match project_association::inspect_project(&peer_main_root, &peer_root) {
        Ok(context) => context,
        Err(_) => return MappingResolution::Unknown("peer_binding_unavailable"),
    };
    if local.binding.project_id() == peer.binding.project_id() {
        return MappingResolution::Unknown("same_project_id");
    }

    let persisted = match identity_store::resolve_persisted_project_association_with_archive_use(
        &local._store,
        association_record_id,
        &local._archive,
    ) {
        Ok(Some(association)) => association,
        Ok(None) => return MappingResolution::Unknown("association_missing"),
        Err(_) => return MappingResolution::Unknown("association_unavailable_or_corrupt"),
    };
    if !persisted.is_confirmed() {
        return MappingResolution::Unknown("association_revoked");
    }
    let association = persisted.descriptor();
    if association.local_project_key() != local.key.as_str()
        || association.peer_project_key() != peer.key.as_str()
        || association.local_project_id() != local.binding.project_id()
        || association.peer_project_id() != peer.binding.project_id()
        || association.local_descriptor_record_id() != local.binding.descriptor_record_id()
        || association.peer_descriptor_record_id() != peer.binding.descriptor_record_id()
        || association.local_anchor_snapshot() != local.binding.descriptor().anchor_snapshot()
        || association.peer_anchor_snapshot() != peer.binding.descriptor().anchor_snapshot()
    {
        return MappingResolution::Unknown("association_side_or_binding_mismatch");
    }

    let local_source_id = local._source_snapshot.id();
    let peer_source_id = peer._source_snapshot.id();
    let local_identity = identity_store::resolve_project_file_identity_state_with_archive_use(
        &local._store,
        &local.binding,
        &local_source_id,
        &local._archive,
    );
    let peer_identity = identity_store::resolve_project_file_identity_state_with_archive_use(
        &peer._store,
        &peer.binding,
        &peer_source_id,
        &peer._archive,
    );
    if !matches!(
        local_identity,
        Ok(IdentityStateResolution::Anchor(_)
            | IdentityStateResolution::Bootstrap(_)
            | IdentityStateResolution::Replayed(_))
    ) || !matches!(
        peer_identity,
        Ok(IdentityStateResolution::Anchor(_)
            | IdentityStateResolution::Bootstrap(_)
            | IdentityStateResolution::Replayed(_))
    ) {
        return MappingResolution::Unknown("source_identity_unknown_or_unavailable");
    }
    if !local.head_is_current() || !peer.head_is_current() {
        return MappingResolution::Unknown("source_head_changed_during_resolution");
    }

    let Some(left_repo_component) = repo_component(&local.root) else {
        return MappingResolution::Unknown("local_repository_namespace_invalid");
    };
    let Some(right_repo_component) = repo_component(&peer.root) else {
        return MappingResolution::Unknown("peer_repository_namespace_invalid");
    };
    let binding = CloneSnapshotBinding {
        association_record_id: association_record_id.clone(),
        left_project_id: association.local_project_id().clone(),
        right_project_id: association.peer_project_id().clone(),
        // The confirmed descriptor IDs uniquely identify the two separately
        // enrolled clone identities and preserve the association's order.
        left_clone_id: association.local_descriptor_record_id().clone(),
        right_clone_id: association.peer_descriptor_record_id().clone(),
        left_source_snapshot: local_source_id,
        right_source_snapshot: peer_source_id,
        profile: profile.clone(),
        left_repo_component,
        right_repo_component,
    };
    resolve_within_binding(&binding, claim_bytes, evidence_bytes)
}
