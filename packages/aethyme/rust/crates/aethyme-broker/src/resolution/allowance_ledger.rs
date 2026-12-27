//! Reading the attempts charged to a decision.

use super::*;

/// Idempotent initialization for existing callers. Collaboration schema 7
/// adopts this ledger without resetting already charged attempts (#666).
pub(super) const LEDGER: &str = "CREATE TABLE IF NOT EXISTS resolution_attempts (
     attempt_id INTEGER PRIMARY KEY,
     decision_key TEXT NOT NULL,
     kind TEXT NOT NULL,
     members TEXT NOT NULL,
     paths TEXT NOT NULL,
     request_record_id TEXT NOT NULL,
     resolver TEXT NOT NULL,
     outcome TEXT,
     charged_ms INTEGER NOT NULL
 ) STRICT;";

fn split_set(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

pub(super) fn join_set(set: &BTreeSet<String>) -> String {
    set.iter().cloned().collect::<Vec<_>>().join("\n")
}

/// Attempts charged to `decision`, or to any decision of its kind whose
/// contributions and paths contain or are contained in its own.
pub(super) fn comparable_attempts(
    connection: &rusqlite::Connection,
    decision: &Decision,
) -> Result<u32, ResolutionError> {
    let mut statement =
        connection.prepare("SELECT members, paths FROM resolution_attempts WHERE kind = ?1")?;
    let rows = statement.query_map([decision.kind], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut count = 0u32;
    for row in rows {
        let (members, paths) = row?;
        if decision.comparable(&split_set(&members), &split_set(&paths)) {
            count = count.saturating_add(1);
        }
    }
    Ok(count)
}

pub(super) fn decode_canonical_decision_set(
    value: &str,
) -> Result<BTreeSet<String>, ResolutionError> {
    if value.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid(
            "managed attempt decision set exceeds the size limit",
        ));
    }
    let set = split_set(value);
    if join_set(&set) != value {
        return Err(invalid("managed attempt decision set is not canonical"));
    }
    Ok(set)
}
