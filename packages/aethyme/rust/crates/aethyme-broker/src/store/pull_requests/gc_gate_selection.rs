//! Which gate results may be cleared, and their fingerprints.

use super::*;

/// How a caller narrows the shared gate result selection. The reviewed
/// `gc plan` and `gc apply` take all of it, in id order.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GateSelection {
    /// At most this many rows, oldest id first.
    pub(crate) limit: Option<usize>,
    /// Keep a clearing marker row while an older row of the same gate and
    /// tree remains: the marker is what stops that older row from satisfying
    /// the gate cache, so it must outlive the row it overrides.
    pub(crate) keep_clear_markers_over_older_rows: bool,
    /// Only rows with an id above this.
    pub(crate) after_id: Option<i64>,
}

impl GateSelection {
    pub(crate) const REVIEWED: GateSelection = GateSelection {
        limit: None,
        keep_clear_markers_over_older_rows: false,
        after_id: None,
    };
}

pub(super) const GATE_CLEAR_MARKER_GUARD_SQL: &str = "
               AND NOT (
                   r.cleared_at IS NOT NULL
                   AND EXISTS (
                       SELECT 1 FROM gate_results older
                       WHERE older.gate_name = r.gate_name
                         AND older.tree_hash = r.tree_hash
                         AND older.id < r.id
                         AND older.cleared_at IS NULL
                   )
               )";

pub(super) fn attach_gc_row_content_fingerprints(
    conn: &rusqlite::Connection,
    candidates: &mut [crate::GcRowCandidate],
) -> Result<(), BrokerError> {
    candidates.sort_by_key(|candidate| (candidate.kind, candidate.id));
    let mut start = 0;
    while start < candidates.len() {
        let kind = candidates[start].kind;
        let mut end = start + 1;
        while end < candidates.len() && candidates[end].kind == kind {
            end += 1;
        }
        let kind_candidates = &mut candidates[start..end];
        start = end;
        if kind_candidates.is_empty() {
            continue;
        }

        let (table, _) = gc_row_table(kind);
        let placeholders = (1..=crate::error::GC_ROW_DELETE_BATCH_SIZE)
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut statement = conn.prepare(&format!(
            "SELECT * FROM {table} WHERE id IN ({placeholders}) ORDER BY id"
        ))?;
        let column_names = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let id_column = column_names
            .iter()
            .position(|name| name == "id")
            .ok_or_else(|| BrokerError::GcRowEligibilityChanged {
                kind: table.into(),
                id: kind_candidates[0].id,
            })?;
        for chunk in kind_candidates.chunks_mut(crate::error::GC_ROW_DELETE_BATCH_SIZE) {
            let mut parameters =
                vec![rusqlite::types::Value::Null; crate::error::GC_ROW_DELETE_BATCH_SIZE];
            for (index, candidate) in chunk.iter().enumerate() {
                parameters[index] = rusqlite::types::Value::Integer(candidate.id);
            }
            let mut rows = statement
                .query_map(rusqlite::params_from_iter(parameters.iter()), |row| {
                    let id = row.get::<_, i64>(id_column)?;
                    let fingerprint = gc_row_content_fingerprint(kind, &column_names, row)?;
                    Ok((id, fingerprint))
                })?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter();
            for candidate in chunk {
                candidate.content_fingerprint = Some(match rows.next() {
                    Some((id, fingerprint)) if id == candidate.id => fingerprint,
                    _ => {
                        return Err(BrokerError::GcRowEligibilityChanged {
                            kind: table.into(),
                            id: candidate.id,
                        });
                    }
                });
            }
            if let Some((id, _)) = rows.next() {
                return Err(BrokerError::GcRowEligibilityChanged {
                    kind: table.into(),
                    id,
                });
            }
        }
    }
    debug_assert_eq!(start, candidates.len());
    Ok(())
}
