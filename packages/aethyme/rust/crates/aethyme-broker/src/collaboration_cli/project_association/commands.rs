//! Proposing, confirming and revoking an association.

use super::*;

pub(in super::super) fn command(
    main_root: &Path,
    worktree: &Path,
    rest: &[&str],
) -> Result<Output, Failure> {
    match rest {
        ["propose", flags @ ..] => propose(main_root, worktree, flags),
        ["confirm", flags @ ..] => confirm(main_root, worktree, flags),
        ["revoke", flags @ ..] => revoke(main_root, worktree, flags),
        _ => Err(Failure::usage(
            "project association requires `propose --peer-repo <path> [--write]`, `confirm --peer-repo <path> --confirm <record-id>`, or `revoke --confirm <record-id>`",
        )),
    }
}

fn propose(main_root: &Path, worktree: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let (peer_path, write) = parse_peer_flags(rest)?;
    let local = inspect_project(main_root, worktree)?;
    let (peer_worktree, peer_main_root) = repository_roots(&peer_path)?;
    let peer = inspect_project(&peer_main_root, &peer_worktree)?;
    if local.root == peer.root || local.main_root == peer.main_root {
        return Err(Failure::refused(
            "same_repository",
            "an association needs two distinct repository clones",
            "choose an independently enrolled clone of the peer project",
        ));
    }
    let descriptor = association_descriptor(&local, &peer)?;
    if !local.head_is_current() || !peer.head_is_current() {
        return Err(Failure::refused(
            "association_repository_changed",
            "a repository HEAD changed while the association proposal was being prepared",
            "rerun propose against the current committed descriptors",
        ));
    }
    let (bytes, record_id) = descriptor.to_record();
    let written = if write {
        Some(write_association_descriptor(worktree, &bytes)?)
    } else {
        None
    };
    let parsed: Value = serde_json::from_slice(&bytes)
        .map_err(|error| Failure::domain("invalid_association", error.to_string()))?;
    Ok((
        json!({
            "schema":"aethyme.collab-project-association-propose/experimental-v0",
            "association_record_id":record_id.as_str(),
            "association":parsed,
            "local_project_id":local.binding.project_id().as_str(),
            "local_project_key":local.key.as_str(),
            "peer_project_id":peer.binding.project_id().as_str(),
            "peer_project_key":peer.key.as_str(),
            "written":written.is_some(),
            "path":written,
            "next_action":CONFIRM_NEXT,
            "grants_authority":false,
        }),
        format!(
            "proposed association {} between {} and {}\n{}\n{}\n",
            record_id,
            local.binding.project_id(),
            peer.binding.project_id(),
            written
                .as_ref()
                .map(|path| format!("written to {}", path.display()))
                .unwrap_or_else(|| format!("descriptor not written; rerun with --write to create {PROJECT_ASSOCIATION_PATH}")),
            CONFIRM_NEXT,
        ),
    ))
}

fn confirm(main_root: &Path, worktree: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let (peer_path, confirmed) = parse_confirm_flags(rest)?;
    let bytes = read_working_association(worktree)?;
    let (association, actual_record_id) = ProjectAssociationDescriptor::from_record(&bytes)
        .map_err(|error| {
            Failure::refused("invalid_association", error.to_string(), CONFIRM_NEXT)
        })?;
    if actual_record_id != confirmed {
        if persisted_revocation_matches_local_project(main_root, worktree, &confirmed)? {
            return Err(Failure::refused(
                "association_revoked",
                "this exact association proposal was already revoked and cannot be reactivated",
                REPROPOSE_NEXT,
            ));
        }
        return Err(Failure::refused(
            "association_confirmation_mismatch",
            format!("confirmed {confirmed}, but the descriptor is {actual_record_id}"),
            "review the exact local proposal and confirm its RecordId",
        ));
    }

    let local_read = inspect_project(main_root, worktree)?;
    let (peer_worktree, peer_main_root) = repository_roots(&peer_path)?;
    let peer = inspect_project(&peer_main_root, &peer_worktree)?;
    validate_association_sides(&association, &local_read, &peer)?;

    // Reopen only the invoking project's existing database for the one local
    // identity/object-store write. The peer remains read-only through commit.
    let (_, _, exists) = locate_for_repository(main_root, &local_read.key)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    if !exists {
        return Err(Failure::refused(
            "not_initialized",
            "the invoking project's collaboration store does not exist; association never creates it",
            "initialize and bind the local project before confirming an association",
        ));
    }
    let mut local_store = open_for_repository(main_root, &local_read.key)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    let local_archive = collaboration_gc::archive_use(&local_store).map_err(|error| {
        Failure::domain(
            "archive_lock",
            format!(
                "{}: {error}",
                collaboration_gc::lock_path(&local_store).display()
            ),
        )
    })?;
    let _local_response = collaboration_sensitive::response_use(&local_store)
        .map_err(|error| Failure::refused("sensitive_response", error.to_string(), CONFIRM_NEXT))?;
    let local_binding = identity_store::resolve_approved_project_binding_with_archive_use(
        &local_store,
        &local_archive,
    )
    .map_err(identity_binding_failure)?
    .ok_or_else(|| {
        Failure::refused(
            "local_binding_missing",
            "the invoking project's approved descriptor binding is missing",
            "bind the exact committed local descriptor before confirming an association",
        )
    })?;
    validate_binding_matches_context(&local_binding, &local_read)?;
    validate_association_sides(&association, &local_read, &peer)?;
    if !local_read.head_is_current() || !peer.head_is_current() {
        return Err(Failure::refused(
            "association_repository_changed",
            "a repository HEAD changed while the association was being confirmed",
            "reload both committed descriptors and confirm the exact current proposal",
        ));
    }

    let object_digest = archive::put_object(&local_store, &bytes)
        .map_err(|error| Failure::domain("archive", error.to_string()))?;
    let status = persist_confirmed_association(
        &mut local_store,
        &association,
        &actual_record_id,
        object_digest,
    )?;
    drop(local_archive);
    Ok((
        json!({
            "schema":"aethyme.collab-project-association-confirm/experimental-v0",
            "association_record_id":actual_record_id.as_str(),
            "local_project_id":association.local_project_id().as_str(),
            "peer_project_id":association.peer_project_id().as_str(),
            "status":status,
            "peer_store_written":false,
            "grants_execution_authority":false,
            "grants_acceptance_authority":false,
        }),
        format!(
            "association {} is {} from local project {} to peer project {}\npeer store was read only; no execution or acceptance authority was granted\n",
            actual_record_id,
            status,
            association.local_project_id(),
            association.peer_project_id(),
        ),
    ))
}

fn revoke(main_root: &Path, worktree: &Path, rest: &[&str]) -> Result<Output, Failure> {
    if rest.len() != 2 || rest[0] != "--confirm" {
        return Err(Failure::usage(
            "project association revoke requires exactly --confirm <association-record-id>",
        ));
    }
    let confirmed = RecordId::parse(rest[1]).map_err(|error| Failure::usage(error.to_string()))?;
    let local = inspect_project(main_root, worktree)?;
    let (_, _, exists) = locate_for_repository(main_root, &local.key)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    if !exists {
        return Err(Failure::refused(
            "not_initialized",
            "the invoking project's collaboration store does not exist",
            "initialize and bind the local project before revoking an association",
        ));
    }
    let mut store = open_for_repository(main_root, &local.key)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    let archive_use = collaboration_gc::archive_use(&store)
        .map_err(|error| Failure::domain("archive_lock", error.to_string()))?;
    let _response = collaboration_sensitive::response_use(&store)
        .map_err(|error| Failure::refused("sensitive_response", error.to_string(), CONFIRM_NEXT))?;
    let binding =
        identity_store::resolve_approved_project_binding_with_archive_use(&store, &archive_use)
            .map_err(identity_binding_failure)?
            .ok_or_else(|| {
                Failure::refused(
                    "local_binding_missing",
                    "the invoking project's approved descriptor binding is missing",
                    "restore or bind the exact local descriptor before revoking its association",
                )
            })?;
    validate_binding_matches_context(&binding, &local)?;
    let association = load_association_row(&store, &confirmed)?;
    if association.descriptor.local_project_key() != local.key.as_str()
        || association.descriptor.local_project_id() != binding.project_id()
        || association.descriptor.local_descriptor_record_id() != binding.descriptor_record_id()
    {
        return Err(Failure::refused(
            "wrong_association_side",
            "the confirmed association does not belong to this invoking project's local side",
            "revoke the association from the project that confirmed it",
        ));
    }
    if !local.head_is_current() {
        return Err(Failure::refused(
            "association_repository_changed",
            "the invoking repository HEAD changed while the association was being revoked",
            "reload the current local descriptor before revoking its association",
        ));
    }
    let status = if association.status == "revoked" {
        "already_revoked"
    } else {
        let revoked_ms = now_ms()?;
        let transaction = store
            .connection()
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(sqlite)?;
        let changed = transaction
            .execute(
                "UPDATE local_project_associations
                 SET status='revoked',revoked_ms=?2
                 WHERE association_record_id=?1 AND status='confirmed'",
                rusqlite::params![confirmed.as_str(), revoked_ms],
            )
            .map_err(sqlite)?;
        if changed != 1 {
            return Err(Failure::refused(
                "association_state_changed",
                "the association changed while it was being revoked",
                "reload the exact local association and retry with its current status",
            ));
        }
        transaction.commit().map_err(sqlite)?;
        "revoked"
    };
    Ok((
        json!({
            "schema":"aethyme.collab-project-association-revoke/experimental-v0",
            "association_record_id":confirmed.as_str(),
            "status":status,
            "peer_store_written":false,
            "grants_execution_authority":false,
            "grants_acceptance_authority":false,
        }),
        format!(
            "association {} is {} locally\npeer store was not accessed\n",
            confirmed, status
        ),
    ))
}
