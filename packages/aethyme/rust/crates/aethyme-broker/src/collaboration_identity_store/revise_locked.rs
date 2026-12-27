//! The revision written under the writer lock.

use super::*;

pub(super) fn revise_contribution_for_operation_locked(
    store: &mut CollaborationStore,
    binding: &ApprovedProjectBinding,
    request: ContributionRevisionRequest<'_>,
    archive_use: &ArchiveUse,
) -> Result<ResolvedContributionRevision, IdentityStoreError> {
    #[cfg(test)]
    report_revision_writer_stage(
        RevisionWriterStage::PreflightStarted,
        request.operation_id.as_str(),
    );
    validate_binding_store(store, binding)?;
    require_schema(store)?;

    let operation_id = request.operation_id.as_str();
    let capture: Option<(String, String, String, String)> = store
        .read_connection()
        .query_row(
            "SELECT r.lineage_record_id,r.base_snapshot,r.result_snapshot,o.state
             FROM capture_receipts r
             JOIN capture_operations o ON o.operation_id=r.operation_id
             WHERE r.operation_id=?1",
            [operation_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((lineage_text, base_text, result_text, operation_state)) = capture else {
        return Err(IdentityStoreError::UnknownCaptureOperation(
            operation_id.to_string(),
        ));
    };
    if !matches!(operation_state.as_str(), "committed" | "acknowledged") {
        return Err(IdentityStoreError::UnknownCaptureOperation(
            operation_id.to_string(),
        ));
    }
    let lineage_record_id = RecordId::parse(&lineage_text)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let base_snapshot = SourceSnapshotId::parse(&base_text)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let result_snapshot = SourceSnapshotId::parse(&result_text)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let retained = archive::retained_contribution(store, &lineage_record_id)?
        .ok_or_else(|| IdentityStoreError::UnknownCaptureOperation(operation_id.to_string()))?;
    if retained.base.snapshot_id != base_snapshot || retained.result.snapshot_id != result_snapshot
    {
        return Err(IdentityStoreError::Corrupt(
            "capture receipt and retained lineage snapshots disagree".into(),
        ));
    }

    let base_state = match resolve_project_file_identity_state_with_archive_use(
        store,
        binding,
        &base_snapshot,
        archive_use,
    )? {
        IdentityStateResolution::Anchor(state)
        | IdentityStateResolution::Bootstrap(state)
        | IdentityStateResolution::Replayed(state) => state,
        IdentityStateResolution::Unknown { snapshot, reason } => {
            return Err(IdentityStoreError::UnknownSnapshot {
                snapshot: snapshot.as_str().to_string(),
                reason,
            });
        }
    };
    let base_source = read_retained_snapshot(store, &base_snapshot)?;
    let result_source = read_retained_snapshot(store, &result_snapshot)?;

    let existing_mapping: Option<(String, String, String)> = store
        .read_connection()
        .query_row(
            "SELECT contribution_id,lineage_record_id,project_id
             FROM local_logical_contributions WHERE operation_id=?1",
            [operation_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let contribution_id = if let Some((text, mapped_lineage, mapped_project)) = &existing_mapping {
        let parsed = ContributionId::parse(text)
            .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
        if mapped_lineage != lineage_record_id.as_str()
            || mapped_project != binding.project_id().as_str()
        {
            return Err(IdentityStoreError::Corrupt(
                "capture operation is already bound to a different logical contribution".into(),
            ));
        }
        parsed
    } else {
        mint_contribution_id()?
    };

    let current_head: Option<(String, String)> = store
        .read_connection()
        .query_row(
            "SELECT h.revision_record_id,r.record_sha256
             FROM contribution_revision_heads h
             JOIN contribution_revisions r
               ON r.contribution_id=h.contribution_id
              AND r.revision_record_id=h.revision_record_id
             WHERE h.contribution_id=?1",
            [contribution_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let previous = if let Some((head_text, digest_text)) = &current_head {
        if existing_mapping.is_none() {
            return Err(IdentityStoreError::Corrupt(
                "new ContributionId unexpectedly has a revision head".into(),
            ));
        }
        let head = RecordId::parse(head_text)
            .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
        let digest = archive::parse_digest(digest_text)
            .ok_or_else(|| IdentityStoreError::Corrupt("invalid current revision digest".into()))?;
        let resolved = resolve_bound_contribution_revision_with_archive_use(
            store,
            binding,
            &head,
            digest,
            &contribution_id,
            archive_use,
        )?;
        Some(resolved.revision().clone())
    } else {
        None
    };

    let operations = request.file_operations.unwrap_or(&[]);
    let source_changes = if request.file_operations.is_none()
        && let Some(previous) = &previous
        && previous.base() == &base_snapshot
        && previous.result() == &result_snapshot
    {
        previous.source_changes().to_vec()
    } else {
        let transition = advance_file_identities(
            binding.project_id(),
            base_state.state(),
            contribution_id.as_str(),
            &base_source,
            &result_source,
            operations,
        )
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
        transition
            .changes()
            .iter()
            .map(|change| change.to_value())
            .collect()
    };
    let depends_on = request
        .depends_on
        .map(<[RecordId]>::to_vec)
        .or_else(|| {
            previous
                .as_ref()
                .map(|revision| revision.depends_on().to_vec())
        })
        .unwrap_or_default();

    let mut brief_value = None;
    let mut brief_digest = None;
    let mut brief_record_id = None;
    if let Some(brief) = request.brief {
        let errors = brief.validate();
        if !errors.is_empty() {
            return Err(IdentityStoreError::Brief(
                aethyme_contracts::experimental_v0::brief::BriefErrors(errors),
            ));
        }
        let (bytes, id) = brief.to_record();
        let digest = archive::put_object(store, &bytes)?;
        brief_value = Some(BriefReference::new(id.clone(), digest.hex())?);
        brief_digest = Some(digest);
        brief_record_id = Some(id);
    }
    let revision = ContributionRevision::new(
        binding.project_id().clone(),
        contribution_id.clone(),
        lineage_record_id.clone(),
        base_snapshot.clone(),
        result_snapshot.clone(),
        source_changes,
        brief_value,
        depends_on,
    )?;
    let (revision_bytes, revision_record_id) = revision.to_record();
    let revision_digest = archive::put_object(store, &revision_bytes)?;
    let transition = advance_file_identities(
        binding.project_id(),
        base_state.state(),
        contribution_id.as_str(),
        &base_source,
        &result_source,
        &explicit_operations(&revision, base_state.state())?,
    )
    .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let computed: Vec<_> = transition
        .changes()
        .iter()
        .map(|change| change.to_value())
        .collect();
    if computed.as_slice() != revision.source_changes() {
        return Err(IdentityStoreError::Corrupt(
            "prepared revision changes do not match its validated identity transition".into(),
        ));
    }

    #[cfg(test)]
    report_revision_writer_stage(
        RevisionWriterStage::AfterPreflight,
        request.operation_id.as_str(),
    );
    let now = crate::clock::epoch_ms();
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current_mapping: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT contribution_id,lineage_record_id,project_id
             FROM local_logical_contributions WHERE operation_id=?1",
            [operation_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if current_mapping != existing_mapping {
        return Err(IdentityStoreError::ConcurrentRevision);
    }
    let transaction_head: Option<(String, String)> = transaction
        .query_row(
            "SELECT h.revision_record_id,r.record_sha256
             FROM contribution_revision_heads h
             JOIN contribution_revisions r
               ON r.contribution_id=h.contribution_id
              AND r.revision_record_id=h.revision_record_id
             WHERE h.contribution_id=?1",
            [contribution_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if transaction_head != current_head {
        return Err(IdentityStoreError::ConcurrentRevision);
    }
    if existing_mapping.is_none() {
        transaction.execute(
            "INSERT INTO local_logical_contributions
                 (operation_id,contribution_id,lineage_record_id,project_id,created_ms)
             VALUES (?1,?2,?3,?4,?5)",
            rusqlite::params![
                operation_id,
                contribution_id.as_str(),
                lineage_record_id.as_str(),
                binding.project_id().as_str(),
                now
            ],
        )?;
    }
    let brief_id_text = brief_record_id.as_ref().map(RecordId::as_str);
    let brief_digest_text = brief_digest.as_ref().map(ObjectDigest::hex);
    let changed = transaction.execute(
        "INSERT INTO contribution_revisions
             (revision_record_id,operation_id,contribution_id,lineage_record_id,
              record_sha256,brief_record_id,brief_object_sha256,created_ms)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(revision_record_id) DO NOTHING",
        rusqlite::params![
            revision_record_id.as_str(),
            operation_id,
            contribution_id.as_str(),
            lineage_record_id.as_str(),
            revision_digest.hex(),
            brief_id_text,
            brief_digest_text,
            now
        ],
    )?;
    if changed == 0 {
        type StoredRevisionRow = (String, String, String, Option<String>, Option<String>);
        let stored: Option<StoredRevisionRow> = transaction
            .query_row(
                "SELECT operation_id,contribution_id,lineage_record_id,brief_record_id,
                        brief_object_sha256
                 FROM contribution_revisions WHERE revision_record_id=?1",
                [revision_record_id.as_str()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        if stored
            != Some((
                operation_id.to_string(),
                contribution_id.as_str().to_string(),
                lineage_record_id.as_str().to_string(),
                brief_id_text.map(str::to_string),
                brief_digest_text,
            ))
        {
            return Err(IdentityStoreError::Corrupt(
                "revision RecordId is already indexed with different logical-operation data".into(),
            ));
        }
    }
    let identity_base_revision_ids = provenance_ids(base_state.provenance());
    if changed > 0 {
        for base_revision_id in &identity_base_revision_ids {
            transaction.execute(
                "INSERT INTO contribution_revision_identity_bases
                     (revision_record_id,base_revision_record_id)
                 VALUES (?1,?2)",
                rusqlite::params![revision_record_id.as_str(), base_revision_id.as_str()],
            )?;
        }
        transaction.execute(
            "INSERT INTO contribution_revision_heads (contribution_id,revision_record_id)
             VALUES (?1,?2)
             ON CONFLICT(contribution_id) DO UPDATE
             SET revision_record_id=excluded.revision_record_id",
            rusqlite::params![contribution_id.as_str(), revision_record_id.as_str()],
        )?;
    } else {
        let stored_base_ids =
            read_identity_base_ids_for_revision(&transaction, &revision_record_id)?;
        if !stored_base_ids.is_subset(&identity_base_revision_ids) {
            return Err(IdentityStoreError::Corrupt(
                "idempotent revision retry no longer validates its persisted base identity proofs"
                    .into(),
            ));
        }
    }

    if changed > 0 {
        let logical_count: i64 = transaction.query_row(
            "SELECT count(*) FROM local_logical_contributions WHERE lineage_record_id=?1",
            [lineage_record_id.as_str()],
            |row| row.get(0),
        )?;
        if logical_count == 1 {
            if let (Some(brief_record_id), Some(brief_digest)) = (&brief_record_id, &brief_digest) {
                transaction.execute(
                    "INSERT INTO contribution_briefs
                         (lineage_record_id,brief_record_id,brief_sha256,attached_ms,revision_record_id)
                     VALUES (?1,?2,?3,?4,?5)
                     ON CONFLICT(lineage_record_id) DO UPDATE SET
                         brief_record_id=excluded.brief_record_id,
                         brief_sha256=excluded.brief_sha256,
                         attached_ms=excluded.attached_ms,
                         revision_record_id=excluded.revision_record_id",
                    rusqlite::params![
                        lineage_record_id.as_str(),
                        brief_record_id.as_str(),
                        brief_digest.hex(),
                        now,
                        revision_record_id.as_str()
                    ],
                )?;
            } else {
                transaction.execute(
                    "DELETE FROM contribution_briefs
                     WHERE lineage_record_id=?1 AND revision_record_id IS NOT NULL",
                    [lineage_record_id.as_str()],
                )?;
            }
            crate::collaboration_context::forget(&transaction, lineage_record_id.as_str())?;
        } else {
            let removed = transaction.execute(
                "DELETE FROM contribution_briefs
                 WHERE lineage_record_id=?1 AND revision_record_id IS NOT NULL",
                [lineage_record_id.as_str()],
            )?;
            if removed > 0 {
                crate::collaboration_context::forget(&transaction, lineage_record_id.as_str())?;
            }
        }
    }
    transaction.commit()?;

    resolve_bound_contribution_revision_with_archive_use(
        store,
        binding,
        &revision_record_id,
        revision_digest,
        &contribution_id,
        archive_use,
    )
}
