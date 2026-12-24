//! Attaching a brief to a bound revision.

use super::*;

/// Keep the legacy public brief command coherent after a capture has acquired
/// a D10 logical identity. A lineage shared by operations is not a selector.
pub(in super::super) fn attach_bound_brief(
    store: &mut CollaborationStore,
    contribution: &RecordId,
    brief: &Brief,
    archive_use: &crate::collaboration_gc::ArchiveUse,
) -> Result<Option<RecordId>, ContextError> {
    if store.schema_version() < 26 {
        return Ok(None);
    }
    let operations: Vec<String> = store
        .read_connection()
        .prepare(
            "SELECT operation_id FROM local_logical_contributions WHERE lineage_record_id=?1
         ORDER BY operation_id LIMIT 2",
        )?
        .query_map([contribution.as_str()], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if operations.is_empty() {
        return Ok(None);
    }
    if operations.len() != 1 {
        return Err(ContextError::RevisionIdentity(
            "capture lineage belongs to multiple logical contributions; use `aethyme collab brief attach --operation <id> <decision-file>`"
                .into(),
        ));
    }
    let operation = crate::collaboration_capture::OperationId::parse(&operations[0])
        .map_err(|error| ContextError::RevisionIdentity(error.to_string()))?;
    let binding = resolve_approved_project_binding_with_archive_use(store, archive_use)
        .map_err(ContextError::ImmutableRevision)?
        .ok_or_else(|| ContextError::RevisionIdentity("project binding is missing".into()))?;
    let resolved =
        crate::collaboration_identity_store::revise_contribution_for_operation_with_archive_use(
            store,
            &binding,
            crate::collaboration_identity_store::ContributionRevisionRequest {
                operation_id: &operation,
                file_operations: None,
                brief: Some(brief),
                depends_on: None,
            },
            archive_use,
        )
        .map_err(ContextError::ImmutableRevision)?;
    resolved
        .revision()
        .brief()
        .map(|reference| Some(reference.record_id.clone()))
        .ok_or_else(|| {
            ContextError::RevisionIdentity("committed revision has no requested brief".into())
        })
}
