//! Provenance, resolved state and cached maps.

use super::*;

pub(super) fn provenance_ids(provenance: &IdentityStateProvenance) -> BTreeSet<RecordId> {
    match provenance {
        IdentityStateProvenance::DescriptorAnchor { .. }
        | IdentityStateProvenance::ProjectBindingBootstrap { .. } => BTreeSet::new(),
        IdentityStateProvenance::Replayed {
            revision_record_ids,
        } => revision_record_ids.iter().cloned().collect(),
        IdentityStateProvenance::RevisionTransition {
            revision_record_id,
            base_revision_record_ids,
        } => base_revision_record_ids
            .iter()
            .cloned()
            .chain(std::iter::once(revision_record_id.clone()))
            .collect(),
    }
}

pub(super) fn resolved_state(
    binding: &ApprovedProjectBinding,
    snapshot: &SourceSnapshotId,
    state: &SnapshotState,
) -> ResolvedProjectFileIdentityState {
    let provenance = if snapshot == binding.descriptor.anchor_snapshot() {
        IdentityStateProvenance::DescriptorAnchor {
            descriptor_record_id: binding.descriptor_record_id.clone(),
            anchor_commit: binding.anchor_commit.clone(),
            committed_config_commit: binding.committed_config_commit.clone(),
        }
    } else if snapshot == binding.bootstrap_snapshot() {
        IdentityStateProvenance::ProjectBindingBootstrap {
            descriptor_record_id: binding.descriptor_record_id.clone(),
            bootstrap_snapshot: binding.bootstrap_snapshot.clone(),
            committed_config_commit: binding.committed_config_commit.clone(),
            transition_sha256: binding.bootstrap_transition_sha256.clone(),
        }
    } else {
        IdentityStateProvenance::Replayed {
            revision_record_ids: state.provenance.iter().cloned().collect(),
        }
    };
    ResolvedProjectFileIdentityState {
        store_project: binding.store_project.clone(),
        store_dir: binding.store_dir.clone(),
        descriptor_record_id: binding.descriptor_record_id.clone(),
        snapshot: snapshot.clone(),
        state: state.state.clone(),
        provenance,
    }
}

pub(super) fn validate_cached_maps(
    store: &CollaborationStore,
    replay: &ReplayIndex,
) -> Result<(), IdentityStoreError> {
    let rows = {
        let mut statement = store.read_connection().prepare(
            "SELECT snapshot_id,path,file_id,mode,content_sha256
             FROM local_project_file_ids ORDER BY snapshot_id,path",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut by_snapshot = BTreeMap::<String, Vec<(Vec<u8>, String, String, String)>>::new();
    for (snapshot, path, file_id, mode, content) in rows {
        by_snapshot
            .entry(snapshot)
            .or_default()
            .push((path, file_id, mode, content));
    }
    for (snapshot_text, actual) in by_snapshot {
        let snapshot = SourceSnapshotId::parse(&snapshot_text)
            .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
        if replay.conflicts.contains(&snapshot) {
            return Err(IdentityStoreError::Corrupt(
                "cached FileId map belongs to an ambiguous snapshot history".into(),
            ));
        }
        let Some(expected_state) = replay.states.get(&snapshot) else {
            return Err(IdentityStoreError::Corrupt(
                "cached FileId map has no replay-verified history".into(),
            ));
        };
        let expected: Vec<_> = expected_state
            .state
            .files()
            .map(|file| {
                (
                    file.path.clone(),
                    file.file_id.as_str().to_string(),
                    file.kind.git_mode().to_string(),
                    ObjectDigest::from_bytes(file.content_sha256).hex(),
                )
            })
            .collect();
        if actual != expected {
            return Err(IdentityStoreError::Corrupt(
                "cached FileId map differs from replay-verified history".into(),
            ));
        }
    }
    Ok(())
}
