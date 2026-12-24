//! Replaying the revision history.

use super::*;

pub(super) fn replay_history(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    selected_revision_ids: &[RecordId],
) -> Result<ReplayIndex, IdentityStoreError> {
    let mut budget = ReplayBudget::new();
    let history = load_history(store, binding, selected_revision_ids, &mut budget)?;
    let anchor_state = binding.descriptor.initial_file_identity_state()?;
    let anchor = binding.descriptor.anchor_snapshot().clone();
    let bootstrap_source = read_replay_snapshot(store, binding.bootstrap_snapshot(), &mut budget)?;
    let anchor_source =
        read_replay_snapshot(store, binding.descriptor.anchor_snapshot(), &mut budget)?;
    budget.admit_transition(
        anchor_state.files().count(),
        bootstrap_source.entries().len(),
    )?;
    let bootstrap_transition = advance_file_identities(
        binding.project_id(),
        &anchor_state,
        binding.descriptor_record_id().as_str(),
        &anchor_source,
        &bootstrap_source,
        &[],
    )
    .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    if bootstrap_transition_sha256(
        binding.project_id(),
        binding.descriptor_record_id(),
        binding.descriptor.anchor_snapshot(),
        binding.bootstrap_snapshot(),
        binding.committed_config_commit(),
        &bootstrap_transition,
    ) != binding.bootstrap_transition_sha256()
    {
        return Err(IdentityStoreError::Corrupt(
            "bootstrap transition changed after binding resolution".into(),
        ));
    }
    let bootstrap = binding.bootstrap_snapshot().clone();
    if bootstrap == anchor {
        return Err(IdentityStoreError::Corrupt(
            "binding bootstrap snapshot equals its descriptor anchor".into(),
        ));
    }
    let mut replay = ReplayIndex {
        states: BTreeMap::from([
            (
                anchor.clone(),
                SnapshotState {
                    state: anchor_state,
                    provenance: BTreeSet::new(),
                },
            ),
            (
                bootstrap.clone(),
                SnapshotState {
                    state: bootstrap_transition.result_identity_state(),
                    provenance: BTreeSet::new(),
                },
            ),
        ]),
        rows: history,
        ..ReplayIndex::default()
    };
    let mut processed = BTreeSet::new();
    let mut verified_transitions = BTreeSet::new();

    loop {
        let mut candidates = BTreeMap::<
            SourceSnapshotId,
            Vec<(RecordId, ProjectFileIdentityState, BTreeSet<RecordId>)>,
        >::new();
        let mut unresolved = BTreeSet::new();
        let mut progress = false;

        for (id, row) in &replay.rows {
            if processed.contains(id) {
                continue;
            }
            if replay.conflicts.contains(row.revision.base()) {
                if row.revision.result() != row.revision.base() {
                    replay.conflicts.insert(row.revision.result().clone());
                    replay.states.remove(row.revision.result());
                    if replay.blocked_by_unretained.contains(row.revision.base()) {
                        replay
                            .blocked_by_unretained
                            .insert(row.revision.result().clone());
                    }
                }
                processed.insert(id.clone());
                progress = true;
                continue;
            }
            let Some(base_state) = replay.states.get(row.revision.base()) else {
                continue;
            };
            if !row.source_retained {
                unresolved.insert(row.revision.result().clone());
                processed.insert(id.clone());
                progress = true;
                continue;
            }
            let base = read_replay_snapshot(store, row.revision.base(), &mut budget)?;
            let result = read_replay_snapshot(store, row.revision.result(), &mut budget)?;
            let anchor = binding.descriptor.anchor_snapshot();
            let bootstrap = binding.bootstrap_snapshot();
            if (row.revision.base() != anchor && row.revision.base() != bootstrap)
                && row.identity_base_revision_ids.is_empty()
            {
                return Err(IdentityStoreError::Corrupt(
                    "non-anchor revision has no persisted base identity proof edges".into(),
                ));
            }
            if !row
                .identity_base_revision_ids
                .is_subset(&base_state.provenance)
            {
                return Err(IdentityStoreError::Corrupt(
                    "persisted base identity proof edges differ from validated history".into(),
                ));
            }
            budget.admit_transition(base_state.state.files().count(), result.entries().len())?;
            let operations = explicit_operations(&row.revision, &base_state.state)?;
            let transition = advance_file_identities(
                binding.project_id(),
                &base_state.state,
                row.revision.contribution_id().as_str(),
                &base,
                &result,
                &operations,
            )
            .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
            let computed: Vec<_> = transition
                .changes()
                .iter()
                .map(|change| change.to_value())
                .collect();
            if computed.as_slice() != row.revision.source_changes() {
                return Err(IdentityStoreError::Corrupt(
                    "replayed source changes differ from the immutable revision".into(),
                ));
            }
            let mut provenance = base_state.provenance.clone();
            provenance.insert(id.clone());
            candidates
                .entry(row.revision.result().clone())
                .or_default()
                .push((id.clone(), transition.result_identity_state(), provenance));
            replay.transitions.insert(id.clone(), transition);
            verified_transitions.insert(id.clone());
            processed.insert(id.clone());
            progress = true;
        }

        if !progress {
            break;
        }
        replay
            .blocked_by_unretained
            .extend(unresolved.iter().cloned());
        let result_ids: BTreeSet<_> = candidates.keys().cloned().chain(unresolved).collect();
        for snapshot in result_ids {
            let values = candidates.remove(&snapshot).unwrap_or_default();
            let has_unresolved = replay.blocked_by_unretained.contains(&snapshot);
            let existing = replay.states.get(&snapshot);
            let first = values.first().map(|(_, state, _)| state);
            let conflict = replay.conflicts.contains(&snapshot)
                || has_unresolved
                || values
                    .iter()
                    .any(|(_, candidate, _)| first.is_some_and(|prior| prior != candidate))
                || existing
                    .zip(first)
                    .is_some_and(|(prior, candidate)| prior.state != *candidate);
            if conflict {
                if snapshot == anchor {
                    return Err(IdentityStoreError::Corrupt(
                        "revision history conflicts with the approved descriptor anchor".into(),
                    ));
                }
                replay.states.remove(&snapshot);
                replay.conflicts.insert(snapshot);
                continue;
            }
            if let Some((_, state, _)) = values.first() {
                let mut merged = BTreeSet::new();
                for (_, candidate, provenance) in &values {
                    if candidate == state {
                        merged.extend(provenance.iter().cloned());
                    }
                }
                if let Some(existing) = replay.states.get_mut(&snapshot) {
                    existing.provenance.extend(merged);
                } else {
                    replay.states.insert(
                        snapshot,
                        SnapshotState {
                            state: state.clone(),
                            provenance: merged,
                        },
                    );
                }
            }
        }
    }

    // A disconnected retained capture is not evidence of project membership.
    // If it can claim a snapshot that already has a verified map, quarantine
    // that map and every descendant that depended on the disputed snapshot.
    let unreachable: Vec<_> = replay
        .rows
        .iter()
        .filter(|(id, _)| !processed.contains(*id))
        .map(|(_, row)| {
            (
                row.revision.base().clone(),
                row.revision.result().clone(),
                row.source_retained,
            )
        })
        .collect();
    for (base, result, source_retained) in unreachable {
        if !source_retained || replay.blocked_by_unretained.contains(&base) {
            replay.blocked_by_unretained.insert(result.clone());
        }
        if replay.states.contains_key(&result) {
            if result == anchor {
                return Err(IdentityStoreError::Corrupt(
                    "unreachable revision history conflicts with the approved descriptor anchor"
                        .into(),
                ));
            }
            replay.states.remove(&result);
            replay.conflicts.insert(result);
        }
    }

    loop {
        let mut changed = false;
        for row in replay.rows.values() {
            let base = row.revision.base();
            let result = row.revision.result();
            if base != result && replay.conflicts.contains(base) {
                if result == &anchor {
                    return Err(IdentityStoreError::Corrupt(
                        "revision history conflicts with the approved descriptor anchor".into(),
                    ));
                }
                if replay.states.remove(result).is_some() {
                    changed = true;
                }
                if replay.conflicts.insert(result.clone()) {
                    changed = true;
                }
            }
            if replay.blocked_by_unretained.contains(base)
                && replay.blocked_by_unretained.insert(result.clone())
            {
                changed = true;
            }
            if replay.blocked_by_unretained.contains(result) && replay.states.contains_key(result) {
                if result == &anchor {
                    return Err(IdentityStoreError::Corrupt(
                        "unretained history conflicts with the approved descriptor anchor".into(),
                    ));
                }
                replay.states.remove(result);
                replay.conflicts.insert(result.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    replay.applied = verified_transitions
        .into_iter()
        .filter(|id| {
            replay.rows.get(id).is_some_and(|row| {
                !replay.conflicts.contains(row.revision.base())
                    && !replay.conflicts.contains(row.revision.result())
                    && replay.states.contains_key(row.revision.result())
                    && !replay.blocked_by_unretained.contains(row.revision.base())
                    && !replay.blocked_by_unretained.contains(row.revision.result())
            })
        })
        .collect();
    Ok(replay)
}
