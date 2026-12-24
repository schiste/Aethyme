//! Reading back retained snapshots and bindings.

use super::*;

/// The archive's entry for `id`, if it is fully retained.
pub fn retained(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
) -> Result<Option<RetainedSnapshot>, ArchiveError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let row = store
        .read_connection()
        .query_row(
            "SELECT record_id, commit_oid, entry_count, content_bytes
             FROM retained_snapshots WHERE snapshot_id = ?1
               AND snapshot_id NOT IN (SELECT snapshot_id FROM reclaimed_snapshots)",
            [id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((record_id, commit, entry_count, content_bytes)) = row else {
        return Ok(None);
    };
    Ok(Some(RetainedSnapshot {
        snapshot_id: id.clone(),
        record_id: RecordId::parse(&record_id).map_err(|_| ArchiveError::CorruptObject {
            digest: record_id.clone(),
        })?,
        commit: CommitOid::parse(&commit)?,
        entry_count: entry_count.try_into().unwrap_or(0),
        content_bytes: content_bytes.try_into().unwrap_or(0),
    }))
}

/// Read the commit binding only when both the row and its content-addressed
/// retained-snapshot record agree. The row is an index, never the authority
/// for a reconstructed snapshot's Git revision or object format.
pub(super) fn retained_snapshot_binding(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
) -> Result<Option<RetainedSnapshotBinding>, ArchiveError> {
    let row = store
        .read_connection()
        .query_row(
            "SELECT record_id, record_sha256, commit_oid, entry_count, content_bytes
             FROM retained_snapshots WHERE snapshot_id = ?1
               AND snapshot_id NOT IN (SELECT snapshot_id FROM reclaimed_snapshots)",
            [id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((record_id, record_sha256, row_commit, row_entries, row_bytes)) = row else {
        return Ok(None);
    };
    let corrupt = || ArchiveError::CorruptObject {
        digest: record_sha256.clone(),
    };
    let record_id = RecordId::parse(&record_id).map_err(|_| corrupt())?;
    let record_digest = parse_digest(&record_sha256).ok_or_else(corrupt)?;
    let bytes = read_object_unlocked(store, &record_digest, Some(64 * 1024))?;
    let record = Record::decode(&bytes, &[&RETAINED_SNAPSHOT_SCHEMA]).map_err(|_| corrupt())?;
    if record.id() != record_id {
        return Err(corrupt());
    }

    let field_text = |name: &str| match record.get(name) {
        Some(Value::String(value)) => Some(value.as_str()),
        _ => None,
    };
    let snapshot = field_text("snapshot").ok_or_else(corrupt)?;
    let record_entries = match record.get("entry_count") {
        Some(Value::Integer(value)) => u64::try_from(*value).ok(),
        _ => None,
    }
    .ok_or_else(corrupt)?;
    let record_bytes_text = field_text("content_bytes").ok_or_else(corrupt)?;
    let record_bytes = record_bytes_text
        .parse::<u64>()
        .ok()
        .filter(|value| value.to_string() == record_bytes_text)
        .ok_or_else(corrupt)?;
    let source = match record.get("source") {
        Some(Value::Object(source)) if source.len() == 3 => source,
        _ => return Err(corrupt()),
    };
    let source_text = |name: &str| match source.get(name) {
        Some(Value::String(value)) => Some(value.as_str()),
        _ => None,
    };
    if source_text("kind") != Some("git_commit") {
        return Err(corrupt());
    }
    let source_commit = source_text("commit").ok_or_else(corrupt)?;
    let revision = CommitOid::parse(source_commit).map_err(|_| corrupt())?;
    if row_commit != source_commit || snapshot != id.as_str() {
        return Err(corrupt());
    }
    let format = match source_text("object_format") {
        Some("sha1") if revision.as_str().len() == 40 => ObjectFormat::Sha1,
        Some("sha256") if revision.as_str().len() == 64 => ObjectFormat::Sha256,
        _ => return Err(corrupt()),
    };
    let entry_count = u64::try_from(row_entries).map_err(|_| corrupt())?;
    let content_bytes = u64::try_from(row_bytes).map_err(|_| corrupt())?;
    if record_entries != entry_count || record_bytes != content_bytes {
        return Err(corrupt());
    }

    Ok(Some(RetainedSnapshotBinding {
        revision,
        format,
        entry_count,
        content_bytes,
    }))
}

/// The archive's entry for the contribution whose lineage record is
/// `lineage`, if its record and both snapshots are still retained. The
/// lineage record is re-read and must hash to its row, decode to
/// `lineage`, and name the row's base and result snapshots, so a damaged
/// index cannot substitute another contribution or its source.
pub fn retained_contribution(
    store: &CollaborationStore,
    lineage: &RecordId,
) -> Result<Option<RetainedContribution>, ArchiveError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let row = store
        .read_connection()
        .query_row(
            "SELECT record_sha256, base_snapshot, result_snapshot
             FROM retained_contributions WHERE lineage_record_id = ?1
               AND lineage_record_id NOT IN
                   (SELECT lineage_record_id FROM reclaimed_contributions)",
            [lineage.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((record_sha256, base, result)) = row else {
        return Ok(None);
    };
    let corrupt = || ArchiveError::CorruptObject {
        digest: record_sha256.clone(),
    };
    let digest = parse_digest(&record_sha256).ok_or_else(corrupt)?;
    let bytes = read_object(store, &digest)?;
    let record = Record::decode(&bytes, &[&CONTRIBUTION_LINEAGE_SCHEMA]).map_err(|_| corrupt())?;
    if record.id() != *lineage {
        return Err(corrupt());
    }
    // The row is an index, not the record: its snapshot columns must say
    // what the record says, or an edited row could pass another
    // contribution's source off under this lineage.
    let field = |name: &str| match record.get(name) {
        Some(Value::String(text)) => Some(text.as_str()),
        _ => None,
    };
    if field("base") != Some(base.as_str()) || field("result") != Some(result.as_str()) {
        return Err(corrupt());
    }
    let snapshot = |text: &str| SourceSnapshotId::parse(text).map_err(|_| corrupt());
    let (Some(base), Some(result)) = (
        retained(store, &snapshot(&base)?)?,
        retained(store, &snapshot(&result)?)?,
    ) else {
        return Ok(None);
    };
    Ok(Some(RetainedContribution {
        base,
        result,
        lineage_record_id: lineage.clone(),
    }))
}

pub(crate) fn parse_digest(hex: &str) -> Option<ObjectDigest> {
    if !is_lower_hex(hex, &[64]) {
        return None;
    }
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(ObjectDigest(digest))
}
