//! Replace one cohort row and keep its group in step.

use super::*;

/// The ancestor rows [`insert_cleanup_cohort_row`] stores for `row`.
fn cleanup_cohort_row_ancestors(row: &CleanupCohortResolvedRow) -> BTreeSet<String> {
    let mut ancestors = BTreeSet::new();
    for path in [&row.raw_path, &row.canonical_path] {
        for ancestor in Path::new(path).ancestors() {
            if let Some(ancestor) = ancestor.to_str() {
                ancestors.insert(ancestor.to_owned());
            }
        }
    }
    ancestors
}

/// The ancestor rows stored for one session. The index is named because the
/// planner otherwise prefers the primary key, which covers the column read but
/// narrows by namespace alone: it walked every ancestor row of the history
/// (143,798 on the busiest repository) for each session row verified.
pub(super) const STORED_ANCESTORS_SQL: &str = "SELECT ancestor_path
     FROM cleanup_cohort_scan_path_ancestors
     INDEXED BY cleanup_cohort_scan_path_ancestors_session
     WHERE namespace = ?1 AND session_id = ?2";

/// Bring the stored row, its ancestor rows and the groups of its old and new
/// canonical paths to exactly what removing the row and inserting `row`
/// would leave, writing only what differs. A full re-verification lap over an
/// unchanged history then reads every row and writes none of them.
pub(super) fn replace_cleanup_cohort_row(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    row: &CleanupCohortResolvedRow,
) -> Result<CleanupCohortRowWrite, BrokerError> {
    let mut write = CleanupCohortRowWrite::default();
    let stored = tx
        .query_row(
            "SELECT raw_path, canonical_path, git_dir, resolution_error, cleanup_state
             FROM cleanup_cohort_scan_rows
             WHERE namespace = ?1 AND session_id = ?2",
            params![namespace, row.session_id],
            |stored| {
                Ok(CleanupCohortResolvedRow {
                    session_id: row.session_id,
                    raw_path: stored.get(0)?,
                    canonical_path: stored.get(1)?,
                    git_dir: stored.get(2)?,
                    resolution_error: stored.get(3)?,
                    cleanup_state: stored.get(4)?,
                })
            },
        )
        .optional()?;
    match &stored {
        Some(stored) if stored == row => {}
        Some(_) => {
            tx.execute(
                "UPDATE cleanup_cohort_scan_rows
                 SET raw_path = ?3, canonical_path = ?4, git_dir = ?5,
                     resolution_error = ?6, cleanup_state = ?7
                 WHERE namespace = ?1 AND session_id = ?2",
                params![
                    namespace,
                    row.session_id,
                    row.raw_path,
                    row.canonical_path,
                    row.git_dir,
                    row.resolution_error,
                    row.cleanup_state,
                ],
            )?;
            write.row_written = true;
        }
        None => {
            tx.execute(
                "INSERT INTO cleanup_cohort_scan_rows (
                     namespace, session_id, raw_path, canonical_path, git_dir,
                     resolution_error, cleanup_state
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    namespace,
                    row.session_id,
                    row.raw_path,
                    row.canonical_path,
                    row.git_dir,
                    row.resolution_error,
                    row.cleanup_state,
                ],
            )?;
            write.row_written = true;
        }
    }

    let wanted = cleanup_cohort_row_ancestors(row);
    let existing = {
        let mut stmt = tx.prepare(STORED_ANCESTORS_SQL)?;
        let rows = stmt.query_map(params![namespace, row.session_id], |ancestor| {
            ancestor.get::<_, String>(0)
        })?;
        rows.collect::<Result<BTreeSet<_>, _>>()?
    };
    for stale in existing.difference(&wanted) {
        tx.execute(
            "DELETE FROM cleanup_cohort_scan_path_ancestors
             WHERE namespace = ?1 AND ancestor_path = ?2 AND session_id = ?3",
            params![namespace, stale, row.session_id],
        )?;
        write.ancestor_rows_written += 1;
    }
    for missing in wanted.difference(&existing) {
        tx.execute(
            "INSERT OR IGNORE INTO cleanup_cohort_scan_path_ancestors (
                 namespace, ancestor_path, session_id
             ) VALUES (?1, ?2, ?3)",
            params![namespace, missing, row.session_id],
        )?;
        write.ancestor_rows_written += 1;
    }

    // Removing and re-inserting cleared and recomputed the group of the old
    // and the new canonical path; recompute both and touch only a group
    // whose stored first session differs. Clear every differing group before
    // inserting any, as the old order did, so a session moving between two
    // paths never collides on the per-namespace first-session key.
    let mut paths = BTreeSet::new();
    if let Some(stored) = &stored {
        paths.insert(stored.canonical_path.clone());
    }
    paths.insert(row.canonical_path.clone());
    write.group_rows_written = sync_cleanup_cohort_groups(tx, namespace, &paths)?;
    Ok(write)
}

/// Bring the group row of each canonical path to its recomputed first
/// closed session, writing only groups that differ. Every differing group is
/// cleared before any is inserted, so a session moving between two of the
/// paths never collides on the per-namespace first-session key. Returns the
/// group rows written.
pub(super) fn sync_cleanup_cohort_groups(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    paths: &BTreeSet<String>,
) -> Result<usize, BrokerError> {
    let mut written = 0usize;
    let mut changed_groups = Vec::new();
    for path in paths {
        let wanted_first: Option<i64> = tx.query_row(
            "SELECT MIN(session_id) FROM cleanup_cohort_scan_rows
             WHERE namespace = ?1 AND canonical_path = ?2 AND cleanup_state = 'closed'",
            params![namespace, path],
            |group| group.get(0),
        )?;
        let stored_first: Option<i64> = tx
            .query_row(
                "SELECT first_session_id FROM cleanup_cohort_scan_groups
                 WHERE namespace = ?1 AND canonical_path = ?2",
                params![namespace, path],
                |group| group.get(0),
            )
            .optional()?;
        if wanted_first != stored_first {
            changed_groups.push((path, stored_first.is_some(), wanted_first));
        }
    }
    for (path, stored, _) in &changed_groups {
        if *stored {
            clear_cleanup_cohort_group(tx, namespace, path)?;
            written += 1;
        }
    }
    for (path, _, wanted_first) in &changed_groups {
        if let Some(first_session_id) = wanted_first {
            tx.execute(
                "INSERT INTO cleanup_cohort_scan_groups (
                     namespace, canonical_path, first_session_id
                 ) VALUES (?1, ?2, ?3)",
                params![namespace, path, first_session_id],
            )?;
            written += 1;
        }
    }
    Ok(written)
}

fn clear_cleanup_cohort_group(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    canonical_path: &str,
) -> Result<(), BrokerError> {
    tx.execute(
        "DELETE FROM cleanup_cohort_scan_groups
         WHERE namespace = ?1 AND canonical_path = ?2",
        params![namespace, canonical_path],
    )?;
    Ok(())
}
