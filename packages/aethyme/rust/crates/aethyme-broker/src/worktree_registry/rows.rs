//! Matching marker owners and decoding rows.

use super::*;

pub(super) fn marker_owner_matches(
    record: &RootRecord,
    marker: &WorktreeRootMarker,
) -> io::Result<()> {
    if marker.repository_key != record.repository_key
        || marker.repository_root != record.repository_root
    {
        return Err(invalid("worktree marker differs from registered owner"));
    }
    Ok(())
}

pub(super) fn decode(key: &str, payload: &str) -> io::Result<RootRecord> {
    if payload.len() > MAX_RECORD_BYTES {
        return Err(invalid("registry record exceeds byte limit"));
    }
    let record: RootRecord = serde_json::from_str(payload).map_err(invalid)?;
    if record.schema_version != 1
        || !record.root.is_absolute()
        || !record.repository_root.is_absolute()
        || record.repository_key.is_empty()
        || record_key(&record.root) != key
    {
        return Err(invalid("registry record identity or schema is invalid"));
    }
    Ok(record)
}
