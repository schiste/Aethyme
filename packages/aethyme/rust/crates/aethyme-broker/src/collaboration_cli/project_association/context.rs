//! The local project an association is made from.

use super::*;

pub(crate) struct ProjectContext {
    pub(crate) root: PathBuf,
    pub(crate) main_root: PathBuf,
    pub(crate) key: ProjectKey,
    pub(crate) head_commit: CommitOid,
    pub(crate) _source_snapshot: SourceSnapshot,
    pub(crate) descriptor: ProjectDescriptor,
    pub(crate) descriptor_record_id: RecordId,
    pub(crate) _store: CollaborationStore,
    pub(crate) binding: ApprovedProjectBinding,
    pub(crate) _archive: ArchiveUse,
    pub(super) _response: ResponseUse,
}

impl ProjectContext {
    pub(crate) fn head_is_current(&self) -> bool {
        matches!(archive::pin_commit(&self.root, "HEAD"), Ok(current) if current == self.head_commit)
    }
}

pub(crate) fn inspect_project(
    main_root: &Path,
    worktree: &Path,
) -> Result<ProjectContext, Failure> {
    let head = archive::pin_commit(worktree, "HEAD")
        .map_err(|error| Failure::domain("git", error.to_string()))?;
    let snapshot = archive::snapshot_of_commit(worktree, &head)
        .map_err(|error| Failure::domain("archive", error.to_string()))?;
    let config_text =
        super::super::project::committed_config_toml(worktree, &head, &snapshot, MAX_POLICY_BYTES)?;
    let (key, pointer) = committed_enrollment(&config_text)?;
    if pointer != PROJECT_DESCRIPTOR_PATH {
        return Err(Failure::refused(
            "descriptor_pointer_mismatch",
            format!(
                "committed [collaboration] descriptor must be exactly {PROJECT_DESCRIPTOR_PATH:?}"
            ),
            "commit the reviewed project descriptor pointer before associating clones",
        ));
    }
    let descriptor_bytes = committed_regular_file(
        worktree,
        &head,
        &snapshot,
        PROJECT_DESCRIPTOR_PATH,
        aethyme_contracts::experimental_v0::project_identity::MAX_DESCRIPTOR_BYTES,
    )?;
    let (descriptor, descriptor_record_id) = ProjectDescriptor::from_record(&descriptor_bytes)
        .map_err(|error| Failure::refused("invalid_descriptor", error.to_string(), CONFIRM_NEXT))?;
    let anchor_commit = CommitOid::parse(descriptor.anchor_commit())
        .map_err(|error| Failure::refused("invalid_descriptor", error.to_string(), CONFIRM_NEXT))?;
    if !is_ancestor(worktree, &anchor_commit, &head)? {
        return Err(Failure::refused(
            "anchor_not_committed",
            "the project descriptor anchor is not an ancestor of the current committed HEAD",
            "commit or fetch the exact project anchor before associating clones",
        ));
    }
    let anchor_snapshot = archive::snapshot_of_commit(worktree, &anchor_commit)
        .map_err(|error| Failure::domain("archive", error.to_string()))?;
    descriptor
        .validate_anchor(anchor_commit.as_str(), &anchor_snapshot)
        .map_err(|error| Failure::refused("anchor_mismatch", error.to_string(), CONFIRM_NEXT))?;

    let (_, _, exists) = locate_for_repository(main_root, &key)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    if !exists {
        return Err(Failure::refused(
            "binding_missing",
            format!("project store {} does not exist", key.as_str()),
            "initialize and bind both independently enrolled projects before associating them",
        ));
    }
    let store = inspect_store_for_repository(main_root, &key)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?
        .ok_or_else(|| {
            Failure::refused("binding_missing", "project store disappeared", CONFIRM_NEXT)
        })?;
    let archive_use = collaboration_gc::archive_use_read_only(&store)
        .map_err(|error| Failure::domain("archive_lock", error.to_string()))?;
    let response = collaboration_sensitive::response_use_read_only(&store)
        .map_err(|error| Failure::refused("sensitive_response", error.to_string(), CONFIRM_NEXT))?;
    let binding =
        identity_store::resolve_approved_project_binding_with_archive_use(&store, &archive_use)
            .map_err(identity_binding_failure)?
            .ok_or_else(|| {
                Failure::refused(
                    "binding_missing",
                    "approved project binding is missing",
                    CONFIRM_NEXT,
                )
            })?;
    let context = ProjectContext {
        root: worktree.to_path_buf(),
        main_root: main_root.to_path_buf(),
        key,
        head_commit: head,
        descriptor,
        descriptor_record_id,
        binding,
        _source_snapshot: snapshot,
        _store: store,
        _archive: archive_use,
        _response: response,
    };
    validate_binding_matches_context(&context.binding, &context)?;
    Ok(context)
}

pub(super) fn validate_binding_matches_context(
    binding: &ApprovedProjectBinding,
    context: &ProjectContext,
) -> Result<(), Failure> {
    if binding.project_id() != context.descriptor.project_id()
        || binding.descriptor_record_id() != &context.descriptor_record_id
        || binding.descriptor() != &context.descriptor
        || binding.anchor_commit().as_str() != context.descriptor.anchor_commit()
        || binding.descriptor().anchor_snapshot() != context.descriptor.anchor_snapshot()
    {
        return Err(Failure::refused(
            "binding_mismatch",
            "the approved local database binding differs from the exact committed project descriptor",
            "repair or rebind the exact committed project descriptor before associating clones",
        ));
    }
    Ok(())
}

pub(super) fn association_descriptor(
    local: &ProjectContext,
    peer: &ProjectContext,
) -> Result<ProjectAssociationDescriptor, Failure> {
    ProjectAssociationDescriptor::new(
        local.key.as_str(),
        peer.key.as_str(),
        local.binding.project_id().clone(),
        peer.binding.project_id().clone(),
        local.binding.descriptor_record_id().clone(),
        peer.binding.descriptor_record_id().clone(),
        local.binding.descriptor().anchor_snapshot().clone(),
        peer.binding.descriptor().anchor_snapshot().clone(),
        new_proposal_nonce()?,
    )
    .map_err(|error| Failure::refused("invalid_association", error.to_string(), CONFIRM_NEXT))
}
