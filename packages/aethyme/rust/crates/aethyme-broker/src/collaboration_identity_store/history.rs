//! Loading the revision history.

use super::*;

pub(super) fn load_history(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    selected_revision_ids: &[RecordId],
    budget: &mut ReplayBudget,
) -> Result<BTreeMap<RecordId, RevisionRow>, IdentityStoreError> {
    if selected_revision_ids.len() > MAX_REPLAY_REVISIONS {
        return Err(IdentityStoreError::ReplayLimit);
    }
    let live_revision_ids = collaboration_gc::live_identity_revision_roots(
        store,
        collaboration_gc::now_ms(),
    )
    .map_err(|error| match error {
        collaboration_gc::GcError::IdentityReplayLimit => IdentityStoreError::ReplayLimit,
        collaboration_gc::GcError::IdentityRootLimit => IdentityStoreError::ReplayLimit,
        collaboration_gc::GcError::IdentityManifestLimit => IdentityStoreError::ReplayByteLimit,
        other => IdentityStoreError::Corrupt(format!(
            "could not enumerate retained identity history: {other}"
        )),
    })?;
    let selected: BTreeSet<_> = selected_revision_ids.iter().cloned().collect();
    let mut revision_ids = live_revision_ids;
    let mut pending = Vec::new();
    for revision_id in selected_revision_ids {
        let id = revision_id.as_str();
        let retired: bool = store.read_connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM reclaimed_contribution_revisions WHERE revision_record_id=?1)",
            [id],
            |row| row.get(0),
        )?;
        if retired {
            return Err(IdentityStoreError::UnknownRevision(id.to_string()));
        }
        let exists: bool = store.read_connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM contribution_revisions WHERE revision_record_id=?1)",
            [id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(IdentityStoreError::UnknownRevision(id.to_string()));
        }
        if revision_ids.insert(revision_id.clone()) {
            pending.push(revision_id.clone());
        }
    }
    // Live roots are already closed by GC. Selected exact pins may be in the
    // source-retention grace window instead, so walk their persisted proof
    // edges here under the same replay limits.
    pending = revision_ids.iter().cloned().collect();
    let mut base_ids_by_revision = BTreeMap::<RecordId, BTreeSet<RecordId>>::new();
    let mut edge_count = 0_usize;
    while let Some(revision_id) = pending.pop() {
        if base_ids_by_revision.contains_key(&revision_id) {
            continue;
        }
        let edge_read_limit = MAX_REPLAY_IDENTITY_EDGES
            .saturating_sub(edge_count)
            .saturating_add(1);
        let edge_read_limit = i64::try_from(edge_read_limit).unwrap_or(i64::MAX);
        let mut statement = store.read_connection().prepare(
            "SELECT base_revision_record_id
             FROM contribution_revision_identity_bases
             WHERE revision_record_id=?1
             ORDER BY base_revision_record_id
             LIMIT ?2",
        )?;
        let raw_dependencies = statement
            .query_map(
                rusqlite::params![revision_id.as_str(), edge_read_limit],
                |row| row.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        edge_count = edge_count.saturating_add(raw_dependencies.len());
        if edge_count > MAX_REPLAY_IDENTITY_EDGES {
            return Err(IdentityStoreError::ReplayLimit);
        }
        let mut dependencies = BTreeSet::new();
        for raw in raw_dependencies {
            let dependency = RecordId::parse(&raw)
                .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
            let retired: bool = store.read_connection().query_row(
                "SELECT EXISTS(SELECT 1 FROM reclaimed_contribution_revisions WHERE revision_record_id=?1)",
                [dependency.as_str()],
                |row| row.get(0),
            )?;
            if retired {
                if selected.contains(&dependency) {
                    return Err(IdentityStoreError::UnknownRevision(
                        dependency.as_str().into(),
                    ));
                }
                return Err(IdentityStoreError::Corrupt(
                    "identity proof edge points to a retired revision".into(),
                ));
            }
            if dependencies.insert(dependency.clone()) && revision_ids.insert(dependency.clone()) {
                pending.push(dependency);
                if revision_ids.len() > MAX_REPLAY_REVISIONS {
                    return Err(IdentityStoreError::ReplayLimit);
                }
            }
        }
        base_ids_by_revision.insert(revision_id, dependencies);
    }
    if revision_ids.len() > MAX_REPLAY_REVISIONS {
        return Err(IdentityStoreError::ReplayLimit);
    }
    if revision_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let live_id_text: Vec<String> = revision_ids
        .iter()
        .map(|record_id| record_id.as_str().to_string())
        .collect();
    let placeholders = (1..=live_id_text.len())
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT r.revision_record_id,r.operation_id,r.contribution_id,
                r.lineage_record_id,r.record_sha256,r.brief_record_id,
                r.brief_object_sha256,l.project_id
         FROM contribution_revisions r
         JOIN local_logical_contributions l
           ON l.operation_id=r.operation_id
          AND l.contribution_id=r.contribution_id
          AND l.lineage_record_id=r.lineage_record_id
         WHERE r.revision_record_id IN ({placeholders})
           AND NOT EXISTS (
               SELECT 1 FROM reclaimed_contribution_revisions retired
               WHERE retired.revision_record_id=r.revision_record_id
           )
         ORDER BY r.created_ms,r.revision_record_id"
    );
    let raw_rows = {
        let mut statement = store.read_connection().prepare(&sql)?;
        let rows = statement.query_map(rusqlite::params_from_iter(live_id_text.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, String>(7)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if raw_rows.len() != revision_ids.len() {
        return Err(IdentityStoreError::Corrupt(
            "a retained identity proof has no exact persisted logical-operation binding".into(),
        ));
    }
    let mut history = BTreeMap::new();
    let mut contribution_owners = BTreeMap::<ContributionId, (String, RecordId)>::new();

    for (
        record_text,
        operation_id,
        contribution_text,
        lineage_text,
        object_hex,
        brief_record_text,
        brief_object_hex,
        owner_project_text,
    ) in raw_rows
    {
        let record_id = RecordId::parse(&record_text)
            .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
        let contribution_id = ContributionId::parse(&contribution_text)
            .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
        let lineage_record_id = RecordId::parse(&lineage_text)
            .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
        let owner_project_id = ProjectId::parse(&owner_project_text)
            .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
        if owner_project_id != *binding.project_id() {
            return Err(IdentityStoreError::Corrupt(
                "logical capture operation belongs to a different approved project".into(),
            ));
        }
        let object_digest = archive::parse_digest(&object_hex)
            .ok_or_else(|| IdentityStoreError::Corrupt("invalid revision object digest".into()))?;
        let bytes = read_replay_object(
            store,
            &object_digest,
            MAX_CONTRIBUTION_REVISION_BYTES,
            &mut budget.archive_bytes_remaining,
        )?;
        let (revision, observed_id) = ContributionRevision::from_record(&bytes)?;
        if observed_id != record_id
            || revision.project_id() != binding.project_id()
            || revision.contribution_id() != &contribution_id
            || revision.capture_record_id() != &lineage_record_id
        {
            return Err(IdentityStoreError::Corrupt(
                "revision record identity, project, contribution, or capture lineage differs from its row".into(),
            ));
        }
        let (brief_object_digest, brief, brief_record_bytes) =
            match (revision.brief(), brief_record_text, brief_object_hex) {
                (None, None, None) => (None, None, None),
                (
                    Some(BriefReference {
                        record_id: expected_id,
                        object_sha256,
                    }),
                    Some(row_id),
                    Some(row_digest),
                ) if row_id.as_str() == expected_id.as_str()
                    && row_digest.as_str() == object_sha256.as_str() =>
                {
                    let digest = archive::parse_digest(object_sha256).ok_or_else(|| {
                        IdentityStoreError::Corrupt("invalid brief object digest".into())
                    })?;
                    let brief_bytes = read_replay_object(
                        store,
                        &digest,
                        aethyme_contracts::experimental_v0::brief::MAX_BRIEF_RECORD_BYTES,
                        &mut budget.archive_bytes_remaining,
                    )?;
                    let (brief, observed_brief_id) = Brief::from_record(&brief_bytes)?;
                    if &observed_brief_id != expected_id {
                        return Err(IdentityStoreError::Corrupt(
                            "brief object does not match its revision RecordId".into(),
                        ));
                    }
                    (Some(digest), Some(brief), Some(brief_bytes))
                }
                _ => {
                    return Err(IdentityStoreError::Corrupt(
                        "brief row differs from the immutable revision reference".into(),
                    ));
                }
            };
        let owner = (operation_id.clone(), lineage_record_id.clone());
        if let Some(previous) = contribution_owners.insert(contribution_id.clone(), owner.clone())
            && previous != owner
        {
            return Err(IdentityStoreError::Corrupt(
                "one ContributionId is reused by distinct logical capture operations".into(),
            ));
        }

        let retained = archive::retained_contribution(store, &lineage_record_id)?;
        let source_retained = if let Some(retained) = retained {
            if revision.base() != &retained.base.snapshot_id
                || revision.result() != &retained.result.snapshot_id
            {
                return Err(IdentityStoreError::Corrupt(
                    "revision snapshots differ from the retained capture lineage".into(),
                ));
            }
            true
        } else {
            false
        };
        let row = RevisionRow {
            record_id: record_id.clone(),
            operation_id,
            object_digest,
            lineage_record_id,
            revision,
            brief_object_digest,
            brief,
            brief_record_bytes,
            identity_base_revision_ids: base_ids_by_revision.remove(&record_id).unwrap_or_default(),
            source_retained,
        };
        if history.insert(record_id, row).is_some() {
            return Err(IdentityStoreError::Corrupt(
                "duplicate revision RecordId rows".into(),
            ));
        }
    }
    Ok(history)
}
