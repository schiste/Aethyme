//! Loading contributions and their briefs.

use super::*;

/// A contribution's changed paths and its brief, read from the archive.
pub(super) struct Loaded {
    pub(super) changed: Vec<Vec<u8>>,
    pub(super) brief: Option<(String, Brief)>,
}

pub(super) fn load(
    store: &CollaborationStore,
    contribution: &str,
) -> Result<Option<Loaded>, ContextError> {
    let connection = store.read_connection();
    let Some((base, result)) = connection
        .query_row(
            "SELECT base_snapshot, result_snapshot FROM retained_contributions
             WHERE lineage_record_id = ?1",
            [contribution],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let entries = |id: &str| -> Result<Option<Entries>, ContextError> {
        match SourceSnapshotId::parse(id) {
            Ok(id) => snapshot_entries(store, &id),
            Err(_) => Ok(None),
        }
    };
    let (Some(base), Some(result)) = (entries(&base)?, entries(&result)?) else {
        return Ok(None);
    };
    let attached: Option<(String, String)> = connection
        .query_row(
            "SELECT brief_record_id, brief_sha256 FROM contribution_briefs
             WHERE lineage_record_id = ?1",
            [contribution],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let brief = match attached {
        None => None,
        Some((id, sha)) => match read_brief(store, &sha)? {
            Some((brief, _)) => Some((id, brief)),
            None => return Ok(None),
        },
    };
    Ok(Some(Loaded {
        changed: changed_paths(&base, &result).into_iter().collect(),
        brief,
    }))
}

/// A brief record by its archive digest, or `None` if it cannot be read.
pub(super) fn read_brief(
    store: &CollaborationStore,
    sha: &str,
) -> Result<Option<(Brief, Value)>, ContextError> {
    let Some(digest) = hex_digest(sha) else {
        return Ok(None);
    };
    let bytes = match read_object(store, &digest) {
        Ok(bytes) => bytes,
        Err(ArchiveError::MissingObject { .. } | ArchiveError::CorruptObject { .. }) => {
            return Ok(None);
        }
        Err(other) => return Err(other.into()),
    };
    match (Brief::from_record(&bytes), canonical_json::parse(&bytes)) {
        (Ok((brief, _)), Ok(value)) => Ok(Some((brief, value))),
        _ => Ok(None),
    }
}

pub(crate) fn hex_digest(text: &str) -> Option<ObjectDigest> {
    if text.len() != 64 {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(ObjectDigest::from_bytes(bytes))
}

/// The store's capture generation: it advances whenever a receipt is
/// committed. An unreadable contribution is retried only after it moves.
pub(super) fn generation(connection: &rusqlite::Connection) -> rusqlite::Result<i64> {
    connection.query_row(
        "SELECT coalesce(max(rowid), 0) FROM capture_receipts",
        [],
        |row| row.get(0),
    )
}
