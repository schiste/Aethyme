//! Which event rows garbage collection must inspect.

use super::*;

pub(super) const GC_EVENT_CANDIDATES_SQL: &str = "SELECT e.id, e.ts,
                    length(e.kind) + COALESCE(length(e.payload_json), 0) + 32
             FROM events e
             WHERE e.ts < ?1
               AND NOT EXISTS (
                   SELECT 1 FROM sessions s
                   WHERE s.id = e.session_id AND s.cleanup_state = 'open'
               )
               AND (?2 = 0 OR e.kind NOT LIKE 'advisory.%')
               AND (?3 = 0 OR e.kind NOT LIKE 'exposure.%')
               AND (?4 = 0 OR e.kind NOT LIKE 'operation.%')
               AND (?5 = 0 OR e.kind NOT LIKE 'merge.%')";

fn gc_event_blocker_needs(kinds: impl IntoIterator<Item = String>) -> [bool; 4] {
    let prefixes = ["advisory.", "exposure.", "operation.", "merge."];
    let mut needed = [false; 4];
    for kind in kinds {
        for (index, prefix) in prefixes.iter().enumerate() {
            needed[index] |= kind
                .get(..prefix.len())
                .is_some_and(|value| value.eq_ignore_ascii_case(prefix));
        }
    }
    needed
}

pub(super) fn gc_event_blocker_needs_for_ids(
    conn: &rusqlite::Connection,
    event_ids: Option<&[i64]>,
) -> Result<[bool; 4], BrokerError> {
    let Some(event_ids) = event_ids else {
        return Ok([true; 4]);
    };
    if event_ids.is_empty() {
        return Ok([false; 4]);
    }

    let mut sql = String::from("SELECT kind FROM events WHERE 1 = 1");
    let mut values = Vec::new();
    let mut next_parameter = 1;
    append_gc_id_filter(
        &mut sql,
        "id",
        Some(event_ids),
        &mut next_parameter,
        &mut values,
    );
    let mut statement = conn.prepare(&sql)?;
    let kinds = statement
        .query_map(rusqlite::params_from_iter(values.iter()), |row| {
            row.get::<_, String>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(gc_event_blocker_needs(kinds))
}
