//! Advancing file identities from an exact base.

use super::*;

/// Advance file identities from an exact, previously known base. Unspecified
/// delete/add pairs are never treated as renames; exact-content matches are
/// surfaced as uncertain candidates until an explicit operation is supplied.
pub fn advance_file_identities(
    project_id: &ProjectId,
    base_state: &ProjectFileIdentityState,
    proposal_id: &str,
    base: &SourceSnapshot,
    result: &SourceSnapshot,
    operations: &[FileOperation],
) -> Result<FileIdentityTransition, ProjectIdentityError> {
    validate_proposal_id(proposal_id)?;
    if &base_state.project_id != project_id {
        return Err(ProjectIdentityError::ForeignProjectState);
    }
    if base_state.snapshot != base.id() {
        return Err(ProjectIdentityError::BaseIdentitySnapshotMismatch);
    }
    let base_entries: BTreeMap<Vec<u8>, &SourceEntry> = base
        .entries()
        .iter()
        .map(|entry| (entry.path().to_vec(), entry))
        .collect();
    if base_state.files.len() != base_entries.len()
        || base_entries.iter().any(|(path, entry)| {
            base_state.files.get(path).is_none_or(|state| {
                state.path != *path
                    || state.kind != entry.kind()
                    || state.content_sha256 != *entry.content_sha256()
            })
        })
    {
        return Err(ProjectIdentityError::BaseIdentitySnapshotMismatch);
    }
    let base_ids: BTreeMap<Vec<u8>, FileId> = base_state
        .files
        .iter()
        .map(|(path, state)| (path.clone(), state.file_id.clone()))
        .collect();
    let result_entries: BTreeMap<Vec<u8>, &SourceEntry> = result
        .entries()
        .iter()
        .map(|entry| (entry.path().to_vec(), entry))
        .collect();
    let unique_base_ids: BTreeSet<FileId> = base_ids.values().cloned().collect();
    if unique_base_ids.len() != base_ids.len() {
        return Err(ProjectIdentityError::DuplicateBaseFileId);
    }

    let mut operation_by_destination: BTreeMap<Vec<u8>, (IdentityRelation, FileId, Vec<FileId>)> =
        BTreeMap::new();
    let mut operation_by_source: BTreeMap<Vec<u8>, (IdentityRelation, Vec<Vec<u8>>)> =
        BTreeMap::new();
    let mut used_paths = BTreeSet::new();
    for operation in operations {
        match operation {
            FileOperation::Rename { from, to } => {
                let before = base_entries.get(from).ok_or_else(|| {
                    ProjectIdentityError::InvalidOperation(
                        "rename source is absent from the exact base snapshot".into(),
                    )
                })?;
                let after = result_entries.get(to).ok_or_else(|| {
                    ProjectIdentityError::InvalidOperation(
                        "rename destination is absent from the exact result snapshot".into(),
                    )
                })?;
                if base_entries.contains_key(to)
                    || result_entries.contains_key(from)
                    || !same_content(before, after)
                    || !used_paths.insert(from.clone())
                    || !used_paths.insert(to.clone())
                {
                    return Err(ProjectIdentityError::InvalidOperation(
                        "rename needs one removed source and one new destination with identical mode and content".into(),
                    ));
                }
                operation_by_destination.insert(
                    to.clone(),
                    (
                        IdentityRelation::ExplicitRename,
                        base_ids[from].clone(),
                        Vec::new(),
                    ),
                );
                operation_by_source.insert(
                    from.clone(),
                    (IdentityRelation::ExplicitRename, vec![to.clone()]),
                );
            }
            FileOperation::Copy { from, to } => {
                let before = base_entries.get(from).ok_or_else(|| {
                    ProjectIdentityError::InvalidOperation(
                        "copy source is absent from the exact base snapshot".into(),
                    )
                })?;
                let source_after = result_entries.get(from).ok_or_else(|| {
                    ProjectIdentityError::InvalidOperation(
                        "copy source is absent from the result snapshot".into(),
                    )
                })?;
                let copied = result_entries.get(to).ok_or_else(|| {
                    ProjectIdentityError::InvalidOperation(
                        "copy destination is absent from the exact result snapshot".into(),
                    )
                })?;
                if base_entries.contains_key(to)
                    || !same_content(before, source_after)
                    || !same_content(before, copied)
                    || !used_paths.insert(to.clone())
                {
                    return Err(ProjectIdentityError::InvalidOperation(
                        "copy needs an unchanged source and a new destination with identical mode and content".into(),
                    ));
                }
                operation_by_destination.insert(
                    to.clone(),
                    (
                        IdentityRelation::ExplicitCopy,
                        FileId::proposed(project_id, proposal_id, &result.id(), 0, to),
                        vec![base_ids[from].clone()],
                    ),
                );
            }
            FileOperation::Split { from, to } => {
                let _before = base_entries.get(from).ok_or_else(|| {
                    ProjectIdentityError::InvalidOperation(
                        "split source is absent from the exact base snapshot".into(),
                    )
                })?;
                if result_entries.contains_key(from)
                    || to.len() < 2
                    || !used_paths.insert(from.clone())
                {
                    return Err(ProjectIdentityError::InvalidOperation(
                        "split needs a removed source and at least two new result paths".into(),
                    ));
                }
                let mut destinations = to.clone();
                destinations.sort();
                destinations.dedup();
                if destinations.len() != to.len() {
                    return Err(ProjectIdentityError::InvalidOperation(
                        "split destinations repeat".into(),
                    ));
                }
                for (ordinal, path) in destinations.iter().enumerate() {
                    if base_entries.contains_key(path)
                        || !result_entries.contains_key(path)
                        || !used_paths.insert(path.clone())
                    {
                        return Err(ProjectIdentityError::InvalidOperation(
                            "split destinations must be new, unique paths in the result snapshot"
                                .into(),
                        ));
                    }
                    operation_by_destination.insert(
                        path.clone(),
                        (
                            IdentityRelation::ExplicitSplit,
                            FileId::proposed(
                                project_id,
                                proposal_id,
                                &result.id(),
                                ordinal as u64,
                                path,
                            ),
                            vec![base_ids[from].clone()],
                        ),
                    );
                }
                operation_by_source.insert(
                    from.clone(),
                    (IdentityRelation::ExplicitSplit, destinations),
                );
            }
        }
    }

    let mut ordinals = BTreeMap::new();
    for (ordinal, path) in result_entries
        .keys()
        .filter(|path| !base_entries.contains_key(*path))
        .enumerate()
    {
        ordinals.insert(path.clone(), ordinal as u64);
    }
    let mut result_files = Vec::with_capacity(result_entries.len());
    for (path, entry) in &result_entries {
        let identity = if let Some(existing) = base_ids.get(path) {
            existing.clone()
        } else if let Some((_, id, _)) = operation_by_destination.get(path) {
            id.clone()
        } else {
            FileId::proposed(project_id, proposal_id, &result.id(), ordinals[path], path)
        };
        result_files.push(FileState {
            path: path.clone(),
            kind: entry.kind(),
            content_sha256: *entry.content_sha256(),
            file_id: identity,
        });
    }
    let result_by_path: BTreeMap<Vec<u8>, FileState> = result_files
        .iter()
        .cloned()
        .map(|state| (state.path.clone(), state))
        .collect();

    let mut changes = Vec::new();
    let mut explicitly_renamed_sources = BTreeSet::new();
    for (path, before_entry) in &base_entries {
        let before_state = FileState {
            path: path.clone(),
            kind: before_entry.kind(),
            content_sha256: *before_entry.content_sha256(),
            file_id: base_ids[path].clone(),
        };
        if let Some((relation, destinations)) = operation_by_source.get(path) {
            explicitly_renamed_sources.insert(path.clone());
            if *relation == IdentityRelation::ExplicitRename {
                let after = result_by_path[&destinations[0]].clone();
                changes.push(FileChange {
                    before: Some(before_state),
                    after: Some(after),
                    relation: *relation,
                    derived_from: Vec::new(),
                    possible_sources: Vec::new(),
                });
            } else {
                changes.push(FileChange {
                    before: Some(before_state),
                    after: None,
                    relation: IdentityRelation::Removed,
                    derived_from: Vec::new(),
                    possible_sources: Vec::new(),
                });
            }
            continue;
        }
        match result_by_path.get(path) {
            Some(after)
                if before_state.kind == after.kind
                    && before_state.content_sha256 == after.content_sha256 => {}
            Some(after) => changes.push(FileChange {
                before: Some(before_state),
                after: Some(after.clone()),
                relation: IdentityRelation::SamePath,
                derived_from: Vec::new(),
                possible_sources: Vec::new(),
            }),
            None => changes.push(FileChange {
                before: Some(before_state),
                after: None,
                relation: IdentityRelation::Removed,
                derived_from: Vec::new(),
                possible_sources: Vec::new(),
            }),
        }
    }
    for (path, after) in &result_by_path {
        if base_entries.contains_key(path) {
            continue;
        }
        if let Some((relation, _, derived_from)) = operation_by_destination.get(path) {
            if *relation == IdentityRelation::ExplicitRename {
                // The paired move was emitted from its source path.
                continue;
            }
            changes.push(FileChange {
                before: None,
                after: Some(after.clone()),
                relation: *relation,
                derived_from: derived_from.clone(),
                possible_sources: Vec::new(),
            });
        } else {
            let possible_sources: Vec<FileId> = base_entries
                .iter()
                .filter(|(source, entry)| {
                    !result_entries.contains_key(*source)
                        && same_content(entry, result_entries[path])
                })
                .map(|(source, _)| base_ids[source].clone())
                .collect();
            changes.push(FileChange {
                before: None,
                after: Some(after.clone()),
                relation: if possible_sources.is_empty() {
                    IdentityRelation::New
                } else {
                    IdentityRelation::UncertainRename
                },
                derived_from: Vec::new(),
                possible_sources,
            });
        }
    }
    changes.sort_by(|left, right| {
        change_sort_path(left)
            .cmp(change_sort_path(right))
            .then_with(|| left.relation.as_str().cmp(right.relation.as_str()))
    });
    Ok(FileIdentityTransition {
        project_id: project_id.clone(),
        proposal_id: proposal_id.to_string(),
        base: base.id(),
        result: result.id(),
        result_files,
        changes,
    })
}

pub(super) fn validate_proposal_id(value: &str) -> Result<(), ProjectIdentityError> {
    let valid = !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(ProjectIdentityError::InvalidProposalId)
    }
}

fn same_content(left: &SourceEntry, right: &SourceEntry) -> bool {
    left.kind() == right.kind() && left.content_sha256() == right.content_sha256()
}
