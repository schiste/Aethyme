//! Binding the committed enrollment to the store.

use super::*;

pub(super) fn bind_with_root(
    main_root: &Path,
    worktree: &Path,
    rest: &[&str],
    explicit_root: Option<&CollaborationRoot>,
) -> Result<Output, Failure> {
    if rest.len() != 2 || rest[0] != "--confirm" {
        return Err(Failure::usage(
            "project bind requires exactly --confirm <descriptor-record-id>",
        ));
    }
    let confirmed = RecordId::parse(rest[1]).map_err(|error| Failure::usage(error.to_string()))?;
    let head = archive::pin_commit(worktree, "HEAD")
        .map_err(|error| Failure::domain("git", error.to_string()))?;
    // The initial parse only locates this clone's existing local store. All
    // validation of the pinned commit is repeated under the archive barrier.
    let preliminary_snapshot = archive::snapshot_of_commit(worktree, &head)
        .map_err(|error| Failure::domain("archive", error.to_string()))?;
    let preliminary_config = committed_regular_file(
        worktree,
        &head,
        &preliminary_snapshot,
        CONFIG_PATH,
        MAX_POLICY_BYTES,
    )?;
    let preliminary_config = std::str::from_utf8(&preliminary_config).map_err(|_| {
        Failure::refused(
            "config_unreadable",
            "committed config is not UTF-8",
            CONFIRM_NEXT,
        )
    })?;
    let (project_key, _) = committed_enrollment(preliminary_config)?;
    let mut store = if let Some(root) = explicit_root {
        CollaborationStore::open(root, &project_key, &[])
            .map_err(|error| Failure::domain(error.code(), error.to_string()))?
    } else {
        let (_, _, exists) = locate_for_repository(main_root, &project_key)
            .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
        if !exists {
            return Err(Failure::refused(
                "not_initialized",
                format!(
                    "local store {} does not exist; project bind never creates collaboration state",
                    project_key.as_str()
                ),
                "initialize this local store through an explicit collaboration capture, then bind",
            ));
        }
        open_for_repository(main_root, &project_key)
            .map_err(|error| Failure::domain(error.code(), error.to_string()))?
    };
    let archive_use = collaboration_gc::archive_use(&store).map_err(|source| {
        Failure::domain(
            "archive_lock",
            format!(
                "{}: {source}",
                collaboration_gc::lock_path(&store).display()
            ),
        )
    })?;
    let _response = crate::collaboration_sensitive::response_use(&store).map_err(|error| {
        Failure::refused(
            "sensitive_response",
            error.to_string(),
            "resolve the sensitive-content condition before binding a project",
        )
    })?;

    // Re-read only the exact pinned commit and verify every authority-bearing
    // file while reclamation is excluded. Dirty worktree files are irrelevant.
    let snapshot = archive::snapshot_of_commit(worktree, &head)
        .map_err(|error| Failure::domain("archive", error.to_string()))?;
    let config_bytes =
        committed_regular_file(worktree, &head, &snapshot, CONFIG_PATH, MAX_POLICY_BYTES)?;
    let config_text = std::str::from_utf8(&config_bytes).map_err(|_| {
        Failure::refused(
            "config_unreadable",
            "committed config is not UTF-8",
            CONFIRM_NEXT,
        )
    })?;
    let (validated_project_key, pointer) = committed_enrollment(config_text)?;
    if validated_project_key != project_key {
        return Err(Failure::domain(
            "git",
            "pinned config changed while resolving the local store".into(),
        ));
    }
    if pointer != PROJECT_DESCRIPTOR_PATH {
        return Err(Failure::refused(
            "descriptor_pointer_mismatch",
            format!(
                "committed [collaboration] {DESCRIPTOR_SETTING} must be exactly {PROJECT_DESCRIPTOR_PATH:?}"
            ),
            "commit the reviewed descriptor pointer at the bounded local descriptor path",
        ));
    }
    let descriptor_bytes = committed_regular_file(
        worktree,
        &head,
        &snapshot,
        PROJECT_DESCRIPTOR_PATH,
        aethyme_contracts::experimental_v0::project_identity::MAX_DESCRIPTOR_BYTES,
    )?;
    let (descriptor, actual_record_id) = ProjectDescriptor::from_record(&descriptor_bytes)
        .map_err(|error| Failure::refused("invalid_descriptor", error.to_string(), CONFIRM_NEXT))?;
    if actual_record_id != confirmed {
        return Err(Failure::refused(
            "descriptor_confirmation_mismatch",
            format!(
                "confirmed {}, but the committed descriptor is {}",
                confirmed, actual_record_id
            ),
            "review the committed descriptor and confirm its exact RecordId",
        ));
    }
    let anchor_commit = CommitOid::parse(descriptor.anchor_commit())
        .map_err(|error| Failure::refused("invalid_descriptor", error.to_string(), CONFIRM_NEXT))?;
    if !is_ancestor(worktree, &anchor_commit, &head)? {
        return Err(Failure::refused(
            "anchor_not_committed",
            "descriptor anchor is not an ancestor of the committed HEAD containing its pointer",
            "commit or fetch the exact anchor before binding this descriptor",
        ));
    }
    let anchor_snapshot = archive::snapshot_of_commit(worktree, &anchor_commit)
        .map_err(|error| Failure::domain("archive", error.to_string()))?;
    descriptor
        .validate_anchor(anchor_commit.as_str(), &anchor_snapshot)
        .map_err(|error| Failure::refused("anchor_mismatch", error.to_string(), CONFIRM_NEXT))?;
    if snapshot.id() == *descriptor.anchor_snapshot() {
        return Err(Failure::refused(
            "bootstrap_not_committed",
            "the descriptor and its committed config pointer must be committed after the anchor",
            CONFIRM_NEXT,
        ));
    }
    if let Some(existing) =
        identity_store::resolve_approved_project_binding_with_archive_use(&store, &archive_use)
            .map_err(identity_binding_failure)?
    {
        if existing.project_id() != descriptor.project_id()
            || existing.descriptor_record_id() != &actual_record_id
        {
            return Err(Failure::refused(
                "project_binding_conflict",
                "this local store is already bound to a different committed descriptor",
                "inspect the existing descriptor binding; a project mapping is never replaced implicitly",
            ));
        }
        return Ok(binding_output(&project_key, &existing, "already_bound"));
    }

    retain_anchor(&store, &descriptor, &anchor_snapshot)?;
    let retained_bootstrap =
        archive::retain_snapshot_for_binding(&mut store, worktree, &head, &archive_use)
            .map_err(|error| Failure::domain("archive", error.to_string()))?;
    if retained_bootstrap.snapshot_id != snapshot.id() || retained_bootstrap.commit != head {
        return Err(Failure::domain(
            "archive",
            "retained project bootstrap differs from the pinned committed HEAD snapshot".into(),
        ));
    }
    let descriptor_digest = archive::put_object(&store, &descriptor_bytes)
        .map_err(|error| Failure::domain("archive", error.to_string()))?;
    let initial_state = descriptor
        .initial_file_identity_state()
        .map_err(|error| Failure::refused("invalid_descriptor", error.to_string(), CONFIRM_NEXT))?;
    let transition = advance_file_identities(
        descriptor.project_id(),
        &initial_state,
        actual_record_id.as_str(),
        &anchor_snapshot,
        &snapshot,
        &[],
    )
    .map_err(|error| {
        Failure::refused(
            "bootstrap_identity_unknown",
            error.to_string(),
            CONFIRM_NEXT,
        )
    })?;
    let bootstrap_digest = identity_store::bootstrap_transition_sha256(
        descriptor.project_id(),
        &actual_record_id,
        descriptor.anchor_snapshot(),
        &retained_bootstrap.snapshot_id,
        &head,
        &transition,
    );
    let result = persist_binding(
        &mut store,
        BindingPersistRequest {
            descriptor: &descriptor,
            record_id: &actual_record_id,
            object_digest: descriptor_digest,
            head: &head,
            bootstrap_snapshot: &retained_bootstrap.snapshot_id,
            bootstrap_transition_sha256: &bootstrap_digest,
            bootstrap_transition: &transition,
        },
    )?;
    let binding =
        identity_store::resolve_approved_project_binding_with_archive_use(&store, &archive_use)
            .map_err(identity_binding_failure)?
            .ok_or_else(|| {
                Failure::domain("identity_store", "binding row was not committed".into())
            })?;
    Ok(binding_output(&project_key, &binding, result))
}

fn identity_binding_failure(error: identity_store::IdentityStoreError) -> Failure {
    let code = error.code();
    let message = error.to_string();
    if matches!(error, identity_store::IdentityStoreError::Corrupt(_)) {
        Failure::refused(
            code,
            message,
            "repair or restore the local project identity record before binding",
        )
    } else {
        Failure::domain(code, message)
    }
}

fn binding_output(
    project_key: &ProjectKey,
    binding: &ApprovedProjectBinding,
    status: &str,
) -> Output {
    (
        json!({
            "schema":"aethyme.collab-project-bind/experimental-v0",
            "project_id":binding.project_id().as_str(),
            "project_key":project_key.as_str(),
            "descriptor_record_id":binding.descriptor_record_id().as_str(),
            "descriptor_object_sha256":binding.descriptor_object().hex(),
            "anchor_commit":binding.anchor_commit().as_str(),
            "anchor_snapshot":binding.descriptor().anchor_snapshot().as_str(),
            "committed_config_commit":binding.committed_config_commit().as_str(),
            "bootstrap_snapshot":binding.bootstrap_snapshot().as_str(),
            "bootstrap_transition_sha256":binding.bootstrap_transition_sha256(),
            "status":status,
            "grants_execution_authority":false,
            "grants_acceptance_authority":false,
        }),
        format!(
            "local project {} is {} as logical project {} (descriptor {})\nfile identities are local mappings only; no execution or acceptance authority was granted\n",
            project_key.as_str(),
            status,
            binding.project_id(),
            binding.descriptor_record_id()
        ),
    )
}
