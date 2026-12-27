//! Remove cohort rows and count page writes.

use super::*;

pub(super) fn remove_cleanup_cohort_row(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    session_id: i64,
) -> Result<Option<String>, BrokerError> {
    let canonical_path = tx
        .query_row(
            "SELECT canonical_path FROM cleanup_cohort_scan_rows
             WHERE namespace = ?1 AND session_id = ?2",
            params![namespace, session_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    tx.execute(
        "DELETE FROM cleanup_cohort_scan_path_ancestors
         WHERE namespace = ?1 AND session_id = ?2",
        params![namespace, session_id],
    )?;
    tx.execute(
        "DELETE FROM cleanup_cohort_scan_rows
         WHERE namespace = ?1 AND session_id = ?2",
        params![namespace, session_id],
    )?;
    Ok(canonical_path)
}

/// Phase counters for one committed discovery page: rows rewritten versus
/// left unchanged, ancestor and group rows written, and the commit itself.
pub(super) fn record_cleanup_cohort_page_writes(writes: &[CleanupCohortRowWrite]) {
    crate::phase_telemetry::add(
        "cleanup_cohort_scan_page_commits",
        std::time::Duration::ZERO,
    );
    record_cleanup_cohort_row_writes(writes);
}

/// Per-row counters for rows a page or a dirty page resolved: rewritten
/// versus unchanged, and the ancestor and group rows written.
pub(super) fn record_cleanup_cohort_row_writes(writes: &[CleanupCohortRowWrite]) {
    use crate::phase_telemetry::add;
    use std::time::Duration;
    for write in writes {
        add(
            if write.wrote_anything() {
                "cleanup_cohort_scan_rows_rewritten"
            } else {
                "cleanup_cohort_scan_rows_unchanged"
            },
            Duration::ZERO,
        );
        for _ in 0..write.ancestor_rows_written {
            add("cleanup_cohort_scan_ancestor_rows_written", Duration::ZERO);
        }
        for _ in 0..write.group_rows_written {
            add("cleanup_cohort_scan_group_rows_written", Duration::ZERO);
        }
    }
}

/// What one [`replace_cleanup_cohort_row`] call wrote.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CleanupCohortRowWrite {
    /// The session row itself was inserted or updated.
    pub(crate) row_written: bool,
    /// Ancestor rows inserted or deleted.
    pub(crate) ancestor_rows_written: usize,
    /// Group rows deleted or inserted.
    pub(crate) group_rows_written: usize,
}

impl CleanupCohortRowWrite {
    fn wrote_anything(self) -> bool {
        self.row_written || self.ancestor_rows_written > 0 || self.group_rows_written > 0
    }
}
