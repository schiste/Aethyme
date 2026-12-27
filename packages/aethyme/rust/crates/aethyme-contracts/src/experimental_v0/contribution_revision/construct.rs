//! Bounded, validated construction of a revision.

use super::*;

impl ContributionRevision {
    // This constructor names each fixed canonical record field explicitly.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        project_id: ProjectId,
        contribution_id: ContributionId,
        capture_record_id: RecordId,
        base: SourceSnapshotId,
        result: SourceSnapshotId,
        source_changes: Vec<Value>,
        brief: Option<BriefReference>,
        depends_on: Vec<RecordId>,
    ) -> Result<Self, ContributionRevisionError> {
        if source_changes.len() > MAX_REVISION_CHANGES {
            return Err(ContributionRevisionError::TooManyChanges(
                source_changes.len(),
            ));
        }
        if depends_on.len() > MAX_REVISION_ARRAY_ENTRIES {
            return Err(ContributionRevisionError::TooManyDependencies(
                depends_on.len(),
            ));
        }
        if let Some(count) = oversized_reference_count(&source_changes) {
            return Err(ContributionRevisionError::TooManyReferences(count));
        }
        if let Some(brief) = &brief {
            // `BriefReference` fields are public for compatibility, so a
            // literal can bypass `BriefReference::new`. Validate the borrowed
            // digest before it is copied into a canonical Value or accepted
            // by `to_record`.
            validate_brief_digest(&brief.object_sha256)?;
        }
        // Measure the complete record envelope before semantic validation or
        // copying the dependency set. The template contains empty arrays for
        // both variable-size fields; their exact borrowed sizes replace those
        // two `[]` values below.
        let size_template = Self {
            project_id: project_id.clone(),
            contribution_id: contribution_id.clone(),
            capture_record_id: capture_record_id.clone(),
            base: base.clone(),
            result: result.clone(),
            source_changes: Vec::new(),
            brief: brief.clone(),
            depends_on: Vec::new(),
        }
        .canonical_record_value(Value::Array(Vec::new()));
        let fixed_size =
            canonical_json::bounded_canonical_size(&size_template, MAX_CONTRIBUTION_REVISION_BYTES)
                .ok_or(ContributionRevisionError::TooLarge(
                    MAX_CONTRIBUTION_REVISION_BYTES + 1,
                ))?;
        let source_changes_bytes = canonical_json::bounded_canonical_array_size(
            &source_changes,
            MAX_CONTRIBUTION_REVISION_BYTES,
        )
        .ok_or(ContributionRevisionError::TooLarge(
            MAX_CONTRIBUTION_REVISION_BYTES + 1,
        ))?;
        let depends_on_bytes =
            bounded_record_id_array_size(&depends_on, MAX_CONTRIBUTION_REVISION_BYTES).ok_or(
                ContributionRevisionError::TooLarge(MAX_CONTRIBUTION_REVISION_BYTES + 1),
            )?;
        let measured_size = fixed_size
            .checked_sub(4)
            .and_then(|size| size.checked_add(source_changes_bytes))
            .and_then(|size| size.checked_add(depends_on_bytes))
            .ok_or(ContributionRevisionError::TooLarge(
                MAX_CONTRIBUTION_REVISION_BYTES + 1,
            ))?;
        if measured_size > MAX_CONTRIBUTION_REVISION_BYTES {
            return Err(ContributionRevisionError::TooLarge(measured_size));
        }

        validate_changes(&source_changes)?;
        let mut dependency_ids: Vec<String> = depends_on
            .iter()
            .map(|id| id.as_str().to_string())
            .collect();
        dependency_ids.sort();
        if dependency_ids.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(ContributionRevisionError::DuplicateDependency);
        }
        let depends_on = dependency_ids
            .iter()
            .map(|id| RecordId::parse(id).expect("input dependency IDs were RecordIds"))
            .collect();
        let revision = Self {
            project_id,
            contribution_id,
            capture_record_id,
            base,
            result,
            source_changes,
            brief,
            depends_on,
        };
        Ok(revision)
    }
}

/// Return an oversized file-reference array before bounded canonical sizing.
/// This checks only borrowed cardinalities; full source-change validation and
/// its allocations remain behind the document-size admission check.
fn oversized_reference_count(changes: &[Value]) -> Option<usize> {
    for change in changes {
        let Value::Object(object) = change else {
            continue;
        };
        for field in ["derived_from", "possible_sources"] {
            if let Some(Value::Array(references)) = object.get(field)
                && references.len() > MAX_REVISION_ARRAY_ENTRIES
            {
                return Some(references.len());
            }
        }
    }
    None
}

/// Measure the canonical array of record IDs without allocating strings.
/// `RecordId` admits only `sha256:` plus lowercase hexadecimal, so its JSON
/// string representation adds exactly two quote bytes and requires no escapes.
pub(super) fn bounded_record_id_array_size(ids: &[RecordId], limit: usize) -> Option<usize> {
    if ids.len() > MAX_REVISION_ARRAY_ENTRIES {
        return None;
    }
    let mut size = 2usize;
    for (index, id) in ids.iter().enumerate() {
        if index > 0 {
            size = size.checked_add(1)?;
        }
        size = size.checked_add(id.as_str().len().checked_add(2)?)?;
        if size > limit {
            return None;
        }
    }
    Some(size)
}
