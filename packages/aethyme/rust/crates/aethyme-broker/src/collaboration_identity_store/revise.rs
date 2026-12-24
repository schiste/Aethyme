//! Revising a contribution for an operation.

use super::*;

/// Append an immutable D10 revision for one exact retained capture operation.
/// The capture OperationId is the durable retry selector; its first revision
/// atomically persists the fresh ContributionId mapping with the revision and
/// current head. Content-derived capture lineage is never used to mint or
/// choose a logical ContributionId.
pub fn revise_contribution_for_operation(
    store: &mut CollaborationStore,
    binding: &ApprovedProjectBinding,
    request: ContributionRevisionRequest<'_>,
) -> Result<ResolvedContributionRevision, IdentityStoreError> {
    let archive_use = acquire_archive_use(store)?;
    revise_contribution_for_operation_with_archive_use(store, binding, request, &archive_use)
}

pub(crate) fn revise_contribution_for_operation_with_archive_use(
    store: &mut CollaborationStore,
    binding: &ApprovedProjectBinding,
    request: ContributionRevisionRequest<'_>,
    archive_use: &ArchiveUse,
) -> Result<ResolvedContributionRevision, IdentityStoreError> {
    validate_archive_use(store, archive_use)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    #[cfg(test)]
    report_revision_writer_stage(
        RevisionWriterStage::BeforeLock,
        request.operation_id.as_str(),
    );
    let _writer = acquire_revision_writer_lock(store)?;
    #[cfg(test)]
    report_revision_writer_stage(
        RevisionWriterStage::AfterLock,
        request.operation_id.as_str(),
    );
    revise_contribution_for_operation_locked(store, binding, request, archive_use)
}

fn acquire_revision_writer_lock(
    store: &CollaborationStore,
) -> Result<crate::file_lock::ExclusiveFileLock, IdentityStoreError> {
    let path = store
        .project_dir()
        .join("spool/contribution-revision-writer.lock");
    let file = crate::file_lock::open_lock_file(&path).map_err(|source| {
        IdentityStoreError::RevisionWriterLock {
            path: path.clone(),
            source,
        }
    })?;
    crate::file_lock::ExclusiveFileLock::acquire(file)
        .map_err(|source| IdentityStoreError::RevisionWriterLock { path, source })
}

pub(super) fn mint_contribution_id() -> Result<ContributionId, IdentityStoreError> {
    use std::io::Read;

    let mut bytes = [0_u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(IdentityStoreError::Randomness)?;
    let encoded = base32_lower(&bytes);
    ContributionId::parse(&format!("contrib:{encoded}"))
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))
}
