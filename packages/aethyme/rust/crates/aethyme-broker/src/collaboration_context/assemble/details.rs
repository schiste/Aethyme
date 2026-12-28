//! What is read about each chosen candidate.

use super::*;

/// The chosen candidates with their changed paths, provenance and brief, and
/// those the index no longer describes.
pub(super) fn read_details(
    connection: &rusqlite::Connection,
    by_key: &BTreeMap<Vec<u8>, BTreeSet<Posted>>,
    chosen: &[String],
) -> Result<(Vec<Detail>, Vec<String>), ContextError> {
    let briefs_by_id: BTreeMap<&str, Option<&String>> = by_key
        .values()
        .flatten()
        .map(|posted| (posted.id.as_str(), posted.brief.as_ref()))
        .collect();
    let mut details = Vec::new();
    let mut stale_index = Vec::new();
    for id in chosen {
        let changed = changed_of(connection, id)?;
        let Some(provenance) = provenance_of(connection, id)? else {
            stale_index.push(id.clone());
            continue;
        };
        let until = by_key
            .values()
            .flatten()
            .find(|posted| &posted.id == id)
            .and_then(|posted| posted.until_ms);
        // The brief the index was built with must still be the attached
        // one; otherwise this contribution is reported, not guessed at.
        let brief = match briefs_by_id.get(id.as_str()).copied().flatten() {
            None => None,
            Some(brief) => match attached_sha(connection, id, brief)? {
                Some(sha) => Some((brief.clone(), sha)),
                None => {
                    stale_index.push(id.clone());
                    continue;
                }
            },
        };
        details.push((
            id.clone(),
            changed,
            Provenance {
                until_ms: until,
                ..provenance
            },
            brief,
        ));
    }
    Ok((details, stale_index))
}

/// The paths the index says the contribution changed.
fn changed_of(connection: &rusqlite::Connection, id: &str) -> Result<Vec<Vec<u8>>, ContextError> {
    let changed: Vec<Vec<u8>> = connection
        .prepare_cached(
            "SELECT key FROM context_postings WHERE lineage_record_id = ?1
             AND substr(key, 1, 1) = ?2 ORDER BY key",
        )?
        .query_map((id, vec![TAG_PATH]), |row| row.get::<_, Vec<u8>>(0))?
        .map(|key| key.map(|key| key[1..].to_vec()))
        .collect::<Result<_, _>>()?;
    Ok(changed)
}

/// The first capture receipt of the contribution; its retention is filled in
/// from the postings.
fn provenance_of(
    connection: &rusqlite::Connection,
    id: &str,
) -> rusqlite::Result<Option<Provenance>> {
    connection
        .query_row(
            "SELECT rowid, base_snapshot, result_snapshot, receipt_record_id, durability
             FROM capture_receipts WHERE lineage_record_id = ?1
             ORDER BY rowid LIMIT 1",
            [id],
            |row| {
                Ok(Provenance {
                    seq: row.get(0)?,
                    base: row.get(1)?,
                    result: row.get(2)?,
                    receipt: row.get(3)?,
                    durability: row.get(4)?,
                    until_ms: None,
                })
            },
        )
        .optional()
}

/// The archive digest of `brief`, if it is still the one attached.
fn attached_sha(
    connection: &rusqlite::Connection,
    id: &str,
    brief: &str,
) -> rusqlite::Result<Option<String>> {
    connection
        .query_row(
            "SELECT brief_sha256 FROM contribution_briefs
             WHERE lineage_record_id = ?1 AND brief_record_id = ?2",
            [id, brief],
            |row| row.get::<_, String>(0),
        )
        .optional()
}
