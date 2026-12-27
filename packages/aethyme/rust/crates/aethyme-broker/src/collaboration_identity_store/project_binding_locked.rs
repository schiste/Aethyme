//! Resolving the binding under the archive guard.

use super::*;

pub(super) fn resolve_approved_project_binding_locked(
    store: &CollaborationStore,
) -> Result<Option<ApprovedProjectBinding>, IdentityStoreError> {
    require_schema(store)?;
    type BindingRow = (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
    );
    let row: Option<BindingRow> = store
        .read_connection()
        .query_row(
            "SELECT project_id,descriptor_record_id,descriptor_object_sha256,anchor_commit,
                    anchor_snapshot,confirmed_descriptor_record_id,committed_config_commit,
                    bootstrap_snapshot,bootstrap_transition_sha256
             FROM local_project_bindings WHERE singleton=1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ))
            },
        )
        .optional()?;
    let Some((
        project_text,
        descriptor_text,
        descriptor_hex,
        anchor_commit_text,
        anchor_snapshot_text,
        confirmed_text,
        config_commit_text,
        bootstrap_snapshot_text,
        bootstrap_transition_text,
    )) = row
    else {
        return Ok(None);
    };

    let project_id = ProjectId::parse(&project_text)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let descriptor_record_id = RecordId::parse(&descriptor_text)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    if confirmed_text != descriptor_text {
        return Err(IdentityStoreError::Corrupt(
            "descriptor confirmation does not match the stored descriptor RecordId".into(),
        ));
    }
    let descriptor_object = archive::parse_digest(&descriptor_hex)
        .ok_or_else(|| IdentityStoreError::Corrupt("invalid descriptor object digest".into()))?;
    let anchor_commit = CommitOid::parse(&anchor_commit_text)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let committed_config_commit = CommitOid::parse(&config_commit_text)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let bootstrap_snapshot = SourceSnapshotId::parse(&bootstrap_snapshot_text)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    if bootstrap_transition_text.len() != 64
        || !bootstrap_transition_text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(IdentityStoreError::Corrupt(
            "invalid bootstrap transition digest".into(),
        ));
    }
    let descriptor_bytes =
        archive::read_object_bounded(store, &descriptor_object, MAX_DESCRIPTOR_BYTES)?;
    let (descriptor, observed_id) = ProjectDescriptor::from_record(&descriptor_bytes)?;
    if observed_id != descriptor_record_id
        || descriptor.project_id() != &project_id
        || descriptor.anchor_commit() != anchor_commit.as_str()
        || descriptor.anchor_snapshot().as_str() != anchor_snapshot_text
    {
        return Err(IdentityStoreError::Corrupt(
            "archived descriptor differs from the confirmed local binding row".into(),
        ));
    }

    let retained_anchor = archive::retained(store, descriptor.anchor_snapshot())?
        .ok_or_else(|| IdentityStoreError::Corrupt("descriptor anchor is not retained".into()))?;
    if retained_anchor.commit != anchor_commit {
        return Err(IdentityStoreError::Corrupt(
            "retained anchor commit differs from the descriptor".into(),
        ));
    }
    let anchor_source = read_retained_snapshot(store, descriptor.anchor_snapshot())?;
    if anchor_source != descriptor.anchor_source()? {
        return Err(IdentityStoreError::Corrupt(
            "retained anchor manifest differs from the descriptor file inventory".into(),
        ));
    }
    validate_identity_file_rows(
        store,
        descriptor.anchor_snapshot(),
        &descriptor.initial_file_identity_state()?,
    )?;

    let retained_bootstrap = archive::retained(store, &bootstrap_snapshot)?.ok_or_else(|| {
        IdentityStoreError::Corrupt("binding bootstrap snapshot is not retained".into())
    })?;
    if retained_bootstrap.commit != committed_config_commit {
        return Err(IdentityStoreError::Corrupt(
            "committed config commit differs from the retained bootstrap snapshot".into(),
        ));
    }
    if bootstrap_snapshot == *descriptor.anchor_snapshot() {
        return Err(IdentityStoreError::Corrupt(
            "binding bootstrap must be a distinct committed snapshot after the anchor".into(),
        ));
    }
    let bootstrap_source = read_retained_snapshot(store, &bootstrap_snapshot)?;
    validate_committed_binding_files(
        store,
        &bootstrap_source,
        &descriptor_bytes,
        &descriptor_record_id,
    )?;
    let anchor_source = read_retained_snapshot(store, descriptor.anchor_snapshot())?;
    let bootstrap_transition = advance_file_identities(
        &project_id,
        &descriptor.initial_file_identity_state()?,
        descriptor_record_id.as_str(),
        &anchor_source,
        &bootstrap_source,
        &[],
    )
    .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let expected_bootstrap_digest = bootstrap_transition_sha256(
        &project_id,
        &descriptor_record_id,
        descriptor.anchor_snapshot(),
        &bootstrap_snapshot,
        &committed_config_commit,
        &bootstrap_transition,
    );
    if expected_bootstrap_digest != bootstrap_transition_text {
        return Err(IdentityStoreError::Corrupt(
            "stored bootstrap transition differs from its committed source snapshots".into(),
        ));
    }
    let bootstrap_state = bootstrap_transition.result_identity_state();
    validate_identity_file_rows(store, &bootstrap_snapshot, &bootstrap_state)?;

    Ok(Some(ApprovedProjectBinding {
        store_project: store.project().clone(),
        store_dir: store.project_dir().to_path_buf(),
        project_id,
        descriptor,
        descriptor_record_id,
        descriptor_object,
        anchor_commit,
        committed_config_commit,
        bootstrap_snapshot,
        bootstrap_transition_sha256: bootstrap_transition_text,
    }))
}
