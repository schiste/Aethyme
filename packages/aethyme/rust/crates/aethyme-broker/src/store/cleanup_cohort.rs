//! Resumable, revision-bound inventory of session checkout paths.
//!
//! This cache is only a discovery index. Callers must re-read the current
//! session cohort, ownership witness, lifecycle state, and filesystem evidence
//! before any cleanup mutation.

use super::{BrokerStore, SESSION_SELECT, session_from_row};
use crate::error::BrokerError;
use crate::types::Session;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod alias_refresh;
mod closed_checkout_requests;
mod cohort_types;
mod compaction_queue;
mod dirty_marks;
mod dirty_pages;
mod due_times;
mod group_lookups;
mod group_pages;
mod pending_requests;
mod request_enqueue;
mod row_replacement;
mod row_writes;
mod scan_pages;
mod scan_state;

pub(crate) use cohort_types::CheckoutCleanupRequest;
pub(crate) use cohort_types::CleanupCohortDirtyResolvedRow;
pub(crate) use cohort_types::CleanupCohortDirtySession;
pub(crate) use cohort_types::CleanupCohortIndexedRow;
pub(crate) use cohort_types::CleanupCohortPendingDelta;
pub(crate) use cohort_types::CleanupCohortPendingRow;
pub(crate) use cohort_types::CleanupCohortPersistOutcome;
pub(crate) use cohort_types::CleanupCohortResolvedRow;
pub(crate) use cohort_types::CleanupCohortScanPage;
pub(crate) use cohort_types::CleanupCohortScanState;
pub(crate) use request_enqueue::enqueue_checkout_cleanup_in_tx;
use request_enqueue::enqueue_checkout_cleanup_in_tx_at;
use request_enqueue::latest_session_finish_marked_kept;
#[cfg(test)]
use row_replacement::STORED_ANCESTORS_SQL;
use row_replacement::replace_cleanup_cohort_row;
use row_replacement::sync_cleanup_cohort_groups;
pub(crate) use row_writes::CleanupCohortRowWrite;
use row_writes::record_cleanup_cohort_page_writes;
use row_writes::record_cleanup_cohort_row_writes;
use row_writes::remove_cleanup_cohort_row;

pub(crate) const CLEANUP_COHORT_NAMESPACE: &str = "session-worktrees";

pub(crate) const CHECKOUT_CLEANUP_RECONCILE_COOLDOWN_MS: i64 = 10 * 60 * 1_000;

#[cfg(test)]
fn insert_cleanup_cohort_row(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    row: &CleanupCohortResolvedRow,
) -> Result<(), BrokerError> {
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
    for path in [&row.raw_path, &row.canonical_path] {
        for ancestor in Path::new(path).ancestors() {
            let Some(ancestor) = ancestor.to_str() else {
                continue;
            };
            tx.execute(
                "INSERT OR IGNORE INTO cleanup_cohort_scan_path_ancestors (
                     namespace, ancestor_path, session_id
                 ) VALUES (?1, ?2, ?3)",
                params![namespace, ancestor, row.session_id],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
fn recompute_cleanup_cohort_group(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    canonical_path: &str,
) -> Result<(), BrokerError> {
    let first_session_id: Option<i64> = tx.query_row(
        "SELECT MIN(session_id) FROM cleanup_cohort_scan_rows
         WHERE namespace = ?1 AND canonical_path = ?2 AND cleanup_state = 'closed'",
        params![namespace, canonical_path],
        |row| row.get(0),
    )?;
    if let Some(first_session_id) = first_session_id {
        tx.execute(
            "INSERT INTO cleanup_cohort_scan_groups (
                 namespace, canonical_path, first_session_id
             ) VALUES (?1, ?2, ?3)",
            params![namespace, canonical_path, first_session_id],
        )?;
    }
    Ok(())
}

/// Test seam: log every write to the cohort index's row, ancestor and group
/// tables made through `conn`, with TEMP triggers that leave the database
/// schema untouched. Group rows log their first session id.
#[cfg(test)]
pub(crate) fn install_cohort_write_log_for_test(conn: &rusqlite::Connection) {
    let mut sql = String::from(
        "CREATE TEMP TABLE IF NOT EXISTS cohort_write_log (
             tbl TEXT NOT NULL, op TEXT NOT NULL, session_id INTEGER NOT NULL
         );",
    );
    for (table, short, column) in [
        ("cleanup_cohort_scan_rows", "rows", "session_id"),
        (
            "cleanup_cohort_scan_path_ancestors",
            "ancestors",
            "session_id",
        ),
        ("cleanup_cohort_scan_groups", "groups", "first_session_id"),
    ] {
        for (op, record) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
            sql.push_str(&format!(
                "CREATE TEMP TRIGGER IF NOT EXISTS cohort_write_log_{short}_{op}
                 AFTER {op} ON main.{table}
                 BEGIN
                     INSERT INTO cohort_write_log (tbl, op, session_id)
                     VALUES ('{short}', '{}', {record}.{column});
                 END;",
                op.to_ascii_lowercase()
            ));
        }
    }
    conn.execute_batch(&sql).unwrap();
}

/// Test seam: what [`install_cohort_write_log_for_test`] logged, in order.
#[cfg(test)]
pub(crate) fn cohort_writes_for_test(conn: &rusqlite::Connection) -> Vec<(String, String, i64)> {
    let mut stmt = conn
        .prepare("SELECT tbl, op, session_id FROM temp.cohort_write_log ORDER BY rowid")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Verifying one session reads that session's ancestor rows, not the
    /// whole namespace's.
    #[test]
    fn stored_ancestors_are_found_by_session() {
        let storage = tempfile::tempdir().unwrap();
        let store = BrokerStore::open(&storage.path().join("broker.db")).unwrap();
        let plan: String = store
            .conn
            .query_row(
                &format!("EXPLAIN QUERY PLAN {STORED_ANCESTORS_SQL}"),
                params!["checkouts", 1],
                |row| row.get(3),
            )
            .unwrap();
        assert!(plan.contains("session_id=?"), "{plan}");
    }

    type IndexSnapshot = (
        Vec<(i64, String, String, Option<String>, Option<String>, String)>,
        Vec<(String, i64)>,
        Vec<(String, i64)>,
    );

    /// Every stored row of the cohort index, ordered.
    fn index_snapshot(conn: &rusqlite::Connection) -> IndexSnapshot {
        let rows = conn
            .prepare(
                "SELECT session_id, raw_path, canonical_path, git_dir, resolution_error,
                        cleanup_state
                 FROM cleanup_cohort_scan_rows ORDER BY session_id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let ancestors = conn
            .prepare(
                "SELECT ancestor_path, session_id FROM cleanup_cohort_scan_path_ancestors
                 ORDER BY ancestor_path, session_id",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let groups = conn
            .prepare(
                "SELECT canonical_path, first_session_id FROM cleanup_cohort_scan_groups
                 ORDER BY canonical_path",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        (rows, ancestors, groups)
    }

    /// A store with one session (id 1) and the scan row the index hangs off.
    /// A store with `count` sessions (ids 1..=count) and the scan row.
    fn store_with_indexed_sessions(count: usize) -> (tempfile::TempDir, BrokerStore, Vec<i64>) {
        let (repository, mut store) = fixture_store();
        let ids = (0..count)
            .map(|index| insert_session(&mut store, &format!("diffed-{index}")))
            .collect::<Vec<_>>();
        store
            .conn
            .execute("DELETE FROM cleanup_cohort_dirty_sessions", [])
            .unwrap();
        store
            .cleanup_cohort_scan_page(CLEANUP_COHORT_NAMESPACE, 16, 0)
            .unwrap();
        (repository, store, ids)
    }

    fn row(
        session_id: i64,
        raw_path: &str,
        canonical_path: &str,
        cleanup_state: &str,
    ) -> CleanupCohortResolvedRow {
        CleanupCohortResolvedRow {
            session_id,
            raw_path: raw_path.into(),
            canonical_path: canonical_path.into(),
            git_dir: None,
            resolution_error: None,
            cleanup_state: cleanup_state.into(),
        }
    }

    /// Apply `initial` then `updates` through the diffed write, and require
    /// the index to equal what inserting the final rows into an empty index
    /// and recomputing every group (the old delete-and-reinsert) stores.
    /// Returns the writes the updates made.
    fn diff_matches_reinsertion(
        count: usize,
        initial: &[CleanupCohortResolvedRow],
        updates: &[CleanupCohortResolvedRow],
    ) -> Vec<(String, String, i64)> {
        let (_repository, mut store, _) = store_with_indexed_sessions(count);
        for row in initial {
            replace(&mut store, row);
        }
        install_cohort_write_log_for_test(&store.conn);
        for row in updates {
            replace(&mut store, row);
        }
        let mut last = BTreeMap::new();
        for row in initial.iter().chain(updates) {
            last.insert(row.session_id, row.clone());
        }
        let (_expected_repository, mut expected, _) = store_with_indexed_sessions(count);
        {
            let tx = expected.conn.transaction().unwrap();
            for row in last.values() {
                insert_cleanup_cohort_row(&tx, CLEANUP_COHORT_NAMESPACE, row).unwrap();
            }
            let paths = last
                .values()
                .flat_map(|row| [row.canonical_path.clone()])
                .chain(initial.iter().map(|row| row.canonical_path.clone()))
                .collect::<BTreeSet<_>>();
            for path in &paths {
                recompute_cleanup_cohort_group(&tx, CLEANUP_COHORT_NAMESPACE, path).unwrap();
            }
            tx.commit().unwrap();
        }
        assert_eq!(index_snapshot(&store.conn), index_snapshot(&expected.conn));
        cohort_writes_for_test(&store.conn)
    }

    fn group_writes(writes: &[(String, String, i64)]) -> Vec<(String, i64)> {
        writes
            .iter()
            .filter(|(table, _, _)| table == "groups")
            .map(|(_, op, first)| (op.clone(), *first))
            .collect()
    }

    #[test]
    fn the_first_of_two_sessions_leaving_a_shared_path_hands_the_group_on() {
        let writes = diff_matches_reinsertion(
            2,
            &[
                row(1, "/tmp/cohort/shared", "/tmp/cohort/shared", "closed"),
                row(2, "/tmp/cohort/shared", "/tmp/cohort/shared", "closed"),
            ],
            &[row(1, "/tmp/cohort/moved", "/tmp/cohort/moved", "closed")],
        );
        assert_eq!(
            group_writes(&writes),
            vec![
                ("delete".to_owned(), 1),
                ("insert".to_owned(), 1),
                ("insert".to_owned(), 2)
            ],
            "{writes:?}"
        );
    }

    #[test]
    fn a_session_reopening_on_its_path_leaves_its_group() {
        let writes = diff_matches_reinsertion(
            1,
            &[row(
                1,
                "/tmp/cohort/reopened",
                "/tmp/cohort/reopened",
                "closed",
            )],
            &[row(
                1,
                "/tmp/cohort/reopened",
                "/tmp/cohort/reopened",
                "open",
            )],
        );
        assert_eq!(
            writes,
            vec![
                ("rows".to_owned(), "update".to_owned(), 1),
                ("groups".to_owned(), "delete".to_owned(), 1)
            ],
            "only the state and the emptied group change"
        );
    }

    #[test]
    fn the_last_member_leaving_a_group_removes_it() {
        let writes = diff_matches_reinsertion(
            2,
            &[
                row(1, "/tmp/cohort/emptied", "/tmp/cohort/emptied", "closed"),
                row(2, "/tmp/cohort/emptied", "/tmp/cohort/emptied", "closed"),
            ],
            &[
                row(2, "/tmp/cohort/emptied", "/tmp/cohort/emptied", "open"),
                row(1, "/tmp/cohort/emptied", "/tmp/cohort/emptied", "open"),
            ],
        );
        // Session 2 leaving changes nothing (1 is still first); session 1
        // leaving empties the group.
        assert_eq!(
            group_writes(&writes),
            vec![("delete".to_owned(), 1)],
            "{writes:?}"
        );
    }

    #[test]
    fn a_raw_path_only_change_rewrites_only_raw_ancestors() {
        let writes = diff_matches_reinsertion(
            1,
            &[row(
                1,
                "/tmp/cohort/raw-one",
                "/private/tmp/cohort/canonical",
                "closed",
            )],
            &[row(
                1,
                "/tmp/cohort/raw-two",
                "/private/tmp/cohort/canonical",
                "closed",
            )],
        );
        assert_eq!(
            writes,
            vec![
                ("rows".to_owned(), "update".to_owned(), 1),
                ("ancestors".to_owned(), "delete".to_owned(), 1),
                ("ancestors".to_owned(), "insert".to_owned(), 1)
            ],
            "the group and the canonical ancestors are untouched"
        );
    }

    #[test]
    fn a_dirty_page_writes_only_what_changed() {
        let (_repository, mut store, ids) = store_with_indexed_sessions(2);
        let unchanged = row(
            ids[0],
            "/tmp/cohort/dirty-a",
            "/tmp/cohort/dirty-a",
            "closed",
        );
        let moved = row(
            ids[1],
            "/tmp/cohort/dirty-b",
            "/tmp/cohort/dirty-b",
            "closed",
        );
        replace(&mut store, &unchanged);
        replace(&mut store, &moved);
        // Complete the lap so the dirty page has a complete index to keep.
        let state = store
            .cleanup_cohort_scan_page(CLEANUP_COHORT_NAMESPACE, 16, 1)
            .unwrap()
            .state;
        store
            .persist_cleanup_cohort_scan_page(
                CLEANUP_COHORT_NAMESPACE,
                state.revision,
                state.generation,
                state.alias_refresh_generation,
                state.after_session_id,
                &[unchanged.clone(), moved.clone()],
                true,
                2,
            )
            .unwrap();
        store
            .mark_cleanup_cohort_rows_dirty(CLEANUP_COHORT_NAMESPACE, &ids)
            .unwrap();
        let page = store
            .cleanup_cohort_scan_page(CLEANUP_COHORT_NAMESPACE, 16, 3)
            .unwrap();
        assert_eq!(page.dirty_sessions.len(), 2);
        let moved_again = row(
            ids[1],
            "/tmp/cohort/dirty-c",
            "/tmp/cohort/dirty-c",
            "closed",
        );
        let items = page
            .dirty_sessions
            .iter()
            .map(|dirty| CleanupCohortDirtyResolvedRow {
                session_id: dirty.session_id,
                revision: dirty.revision,
                row: Some(if dirty.session_id == ids[0] {
                    unchanged.clone()
                } else {
                    moved_again.clone()
                }),
            })
            .collect::<Vec<_>>();

        install_cohort_write_log_for_test(&store.conn);
        store
            .persist_cleanup_cohort_dirty_page(
                CLEANUP_COHORT_NAMESPACE,
                page.state.generation,
                page.state.alias_refresh_generation,
                &items,
                4,
            )
            .unwrap();

        let writes = cohort_writes_for_test(&store.conn);
        assert!(
            writes.iter().all(|(_, _, session)| *session == ids[1]),
            "the unchanged dirty row writes nothing: {writes:?}"
        );
        assert_eq!(
            writes
                .iter()
                .filter(|(table, _, _)| table == "rows")
                .count(),
            1,
            "{writes:?}"
        );
        assert!(
            store
                .cleanup_cohort_scan_state(CLEANUP_COHORT_NAMESPACE)
                .unwrap()
                .unwrap()
                .complete
        );
    }

    #[test]
    fn a_dirty_page_removes_the_row_of_a_session_that_is_gone() {
        let (_repository, mut store, ids) = store_with_indexed_sessions(2);
        let kept = row(
            ids[0],
            "/tmp/cohort/gone-shared",
            "/tmp/cohort/gone-shared",
            "closed",
        );
        let gone = row(
            ids[1],
            "/tmp/cohort/gone-shared",
            "/tmp/cohort/gone-shared",
            "closed",
        );
        replace(&mut store, &kept);
        replace(&mut store, &gone);
        store.conn.execute("PRAGMA foreign_keys = OFF", []).unwrap();
        store
            .conn
            .execute("DELETE FROM sessions WHERE id = ?1", [ids[1]])
            .unwrap();
        store
            .conn
            .execute("DELETE FROM cleanup_cohort_dirty_sessions", [])
            .unwrap();
        assert_eq!(
            store
                .mark_cleanup_cohort_rows_dirty(CLEANUP_COHORT_NAMESPACE, &[ids[1]])
                .unwrap(),
            0,
            "a live-session mark cannot reach the orphan"
        );
        assert_eq!(
            store
                .mark_orphaned_cleanup_cohort_rows_dirty(CLEANUP_COHORT_NAMESPACE, &ids)
                .unwrap(),
            1,
            "only the row whose session is gone"
        );
        let page = store
            .cleanup_cohort_scan_page(CLEANUP_COHORT_NAMESPACE, 16, 5)
            .unwrap();
        let items = page
            .dirty_sessions
            .iter()
            .map(|dirty| CleanupCohortDirtyResolvedRow {
                session_id: dirty.session_id,
                revision: dirty.revision,
                row: None,
            })
            .collect::<Vec<_>>();
        assert_eq!(items.len(), 1);
        store
            .persist_cleanup_cohort_dirty_page(
                CLEANUP_COHORT_NAMESPACE,
                page.state.generation,
                page.state.alias_refresh_generation,
                &items,
                6,
            )
            .unwrap();
        let (rows, ancestors, groups) = index_snapshot(&store.conn);
        assert_eq!(rows.len(), 1);
        assert!(ancestors.iter().all(|(_, session)| *session == ids[0]));
        assert_eq!(
            groups,
            vec![("/tmp/cohort/gone-shared".to_owned(), ids[0])],
            "the group was already first-session 1 and is untouched"
        );
    }

    fn store_with_one_indexed_session() -> (tempfile::TempDir, BrokerStore, i64) {
        let (repository, mut store) = fixture_store();
        let id = insert_session(&mut store, "diffed");
        store
            .conn
            .execute("DELETE FROM cleanup_cohort_dirty_sessions", [])
            .unwrap();
        store
            .cleanup_cohort_scan_page(CLEANUP_COHORT_NAMESPACE, 16, 0)
            .unwrap();
        (repository, store, id)
    }

    fn closed_row(session_id: i64, canonical_path: &str) -> CleanupCohortResolvedRow {
        CleanupCohortResolvedRow {
            session_id,
            raw_path: "/tmp/aethyme-cleanup-cohort-diffed".into(),
            canonical_path: canonical_path.into(),
            git_dir: Some("/tmp/aethyme-cleanup-cohort-main/.git/worktrees/diffed".into()),
            resolution_error: None,
            cleanup_state: "closed".into(),
        }
    }

    fn replace(store: &mut BrokerStore, row: &CleanupCohortResolvedRow) -> CleanupCohortRowWrite {
        let tx = store.conn.transaction().unwrap();
        let write = replace_cleanup_cohort_row(&tx, CLEANUP_COHORT_NAMESPACE, row).unwrap();
        tx.commit().unwrap();
        write
    }

    #[test]
    fn replacing_an_unchanged_row_writes_nothing() {
        let (_repository, mut store, id) = store_with_one_indexed_session();
        let row = closed_row(id, "/private/tmp/aethyme-cleanup-cohort-diffed");
        let first = replace(&mut store, &row);
        assert!(first.row_written && first.ancestor_rows_written > 0);
        assert_eq!(first.group_rows_written, 1);
        let before = index_snapshot(&store.conn);

        install_cohort_write_log_for_test(&store.conn);
        let second = replace(&mut store, &row);

        // Delete-and-reinsert wrote the row, every ancestor and the group
        // again on every lap; an unchanged row now writes none of them.
        assert_eq!(second, CleanupCohortRowWrite::default());
        assert_eq!(cohort_writes_for_test(&store.conn), Vec::new());
        assert_eq!(index_snapshot(&store.conn), before);
    }

    #[test]
    fn an_unchanged_row_with_one_missing_ancestor_writes_only_that_ancestor() {
        let (_repository, mut store, id) = store_with_one_indexed_session();
        let row = closed_row(id, "/private/tmp/aethyme-cleanup-cohort-diffed");
        replace(&mut store, &row);
        let expected = index_snapshot(&store.conn);
        assert_eq!(
            store
                .conn
                .execute(
                    "DELETE FROM cleanup_cohort_scan_path_ancestors
                     WHERE session_id = ?1 AND ancestor_path = '/private'",
                    [id],
                )
                .unwrap(),
            1
        );

        install_cohort_write_log_for_test(&store.conn);
        let write = replace(&mut store, &row);

        assert_eq!(
            write,
            CleanupCohortRowWrite {
                row_written: false,
                ancestor_rows_written: 1,
                group_rows_written: 0,
            }
        );
        assert_eq!(
            cohort_writes_for_test(&store.conn),
            vec![("ancestors".to_owned(), "insert".to_owned(), id)]
        );
        assert_eq!(index_snapshot(&store.conn), expected);
    }

    #[test]
    fn a_moved_row_is_diffed_to_exactly_what_reinserting_it_stores() {
        let (_repository, mut store, id) = store_with_one_indexed_session();
        replace(&mut store, &closed_row(id, "/private/tmp/cohort/one"));
        let moved = closed_row(id, "/private/tmp/cohort/two");

        install_cohort_write_log_for_test(&store.conn);
        let write = replace(&mut store, &moved);

        // The old algorithm on a fresh index: insert the row, recompute its
        // group. The diff must leave the same rows, ancestors and groups.
        let (_expected_repository, mut expected_store, expected_id) =
            store_with_one_indexed_session();
        assert_eq!(expected_id, id);
        {
            let tx = expected_store.conn.transaction().unwrap();
            insert_cleanup_cohort_row(&tx, CLEANUP_COHORT_NAMESPACE, &moved).unwrap();
            recompute_cleanup_cohort_group(&tx, CLEANUP_COHORT_NAMESPACE, &moved.canonical_path)
                .unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(
            index_snapshot(&store.conn),
            index_snapshot(&expected_store.conn)
        );
        // Only the changed canonical leaf moves: one row update, one stale
        // and one new ancestor, the old group cleared and the new one added.
        assert_eq!(
            write,
            CleanupCohortRowWrite {
                row_written: true,
                ancestor_rows_written: 2,
                group_rows_written: 2,
            }
        );
        let writes = cohort_writes_for_test(&store.conn);
        assert_eq!(writes.len(), 5, "{writes:?}");
        assert!(
            writes.iter().all(|(_, _, session)| *session == id),
            "{writes:?}"
        );
    }

    fn fixture_store() -> (tempfile::TempDir, BrokerStore) {
        let repository = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.name", "Cleanup cohort test"],
            vec!["config", "user.email", "cleanup-cohort@example.invalid"],
            vec!["commit", "--allow-empty", "-qm", "fixture"],
        ] {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(repository.path())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let store = BrokerStore::open_in_repo(repository.path()).unwrap();
        (repository, store)
    }

    fn insert_session(store: &mut BrokerStore, name: &str) -> i64 {
        store
            .conn
            .execute(
                "INSERT INTO sessions (
                     worktree_path, branch, origin, status, created_at,
                     updated_at, last_activity_at
                 ) VALUES (?1, ?2, 'spawned', 'active', 1, 1, 1)",
                params![
                    format!("/tmp/aethyme-cleanup-cohort-{name}"),
                    format!("agent/{name}")
                ],
            )
            .unwrap();
        store.conn.last_insert_rowid()
    }

    fn resolved_row(session: &Session) -> CleanupCohortResolvedRow {
        CleanupCohortResolvedRow {
            session_id: session.id,
            raw_path: session.worktree_path.clone(),
            canonical_path: session.worktree_path.clone(),
            git_dir: None,
            resolution_error: None,
            cleanup_state: session.cleanup_state.as_str().to_owned(),
        }
    }

    #[test]
    fn paged_discovery_finishes_under_heartbeat_and_witness_churn() {
        let (_repository, mut store) = fixture_store();
        for index in 0..900 {
            insert_session(&mut store, &format!("legacy-{index}"));
        }
        // These rows predate the cache, so the initial build must discover
        // the complete history instead of treating the trigger queue as the
        // history itself.
        store
            .conn
            .execute("DELETE FROM cleanup_cohort_dirty_sessions", [])
            .unwrap();

        let namespace = CLEANUP_COHORT_NAMESPACE;
        let mut generation = None;
        let mut next_id = 0usize;
        let mut scanned_pages = 0usize;
        let mut complete = false;
        for step in 0..256 {
            let page = store.cleanup_cohort_scan_page(namespace, 17, step).unwrap();
            generation.get_or_insert(page.state.generation);
            assert_eq!(Some(page.state.generation), generation);
            if !page.dirty_sessions.is_empty() {
                let rows = page
                    .dirty_sessions
                    .iter()
                    .map(|dirty| CleanupCohortDirtyResolvedRow {
                        session_id: dirty.session_id,
                        revision: dirty.revision,
                        row: dirty.session.as_ref().map(resolved_row),
                    })
                    .collect::<Vec<_>>();
                store
                    .persist_cleanup_cohort_dirty_page(
                        namespace,
                        page.state.generation,
                        page.state.alias_refresh_generation,
                        &rows,
                        step,
                    )
                    .unwrap();
                continue;
            }
            if page.sessions.is_empty() {
                complete = page.state.complete;
                break;
            }

            let revision_before_heartbeats = store.cleanup_authority_revisions().unwrap().0;
            for session in &page.sessions {
                let next_status = if session.status.as_str() == "active" {
                    "idle"
                } else {
                    "active"
                };
                store
                    .conn
                    .execute(
                        "UPDATE sessions SET status = ?2, updated_at = updated_at + 1,
                             last_activity_at = last_activity_at + 1 WHERE id = ?1",
                        params![session.id, next_status],
                    )
                    .unwrap();
            }
            assert_eq!(
                revision_before_heartbeats,
                store.cleanup_authority_revisions().unwrap().0,
                "live status and heartbeat churn must not restart checkout discovery"
            );

            let rows = page.sessions.iter().map(resolved_row).collect::<Vec<_>>();
            let reached_high_water = rows
                .last()
                .is_some_and(|row| row.session_id >= page.state.high_water_session_id);
            store
                .persist_cleanup_cohort_scan_page(
                    namespace,
                    page.state.revision,
                    page.state.generation,
                    page.state.alias_refresh_generation,
                    page.state.after_session_id,
                    &rows,
                    reached_high_water,
                    step,
                )
                .unwrap();
            scanned_pages += 1;

            if scanned_pages.is_multiple_of(5) && next_id < 12 {
                let before = store.cleanup_authority_revisions().unwrap();
                let id = insert_session(&mut store, &format!("concurrent-{next_id}"));
                store
                    .conn
                    .execute(
                        "INSERT INTO spawned_worktree_instances (session_id, witness_json)
                         VALUES (?1, '{}')",
                        [id],
                    )
                    .unwrap();
                let after = store.cleanup_authority_revisions().unwrap();
                assert_eq!(before.0 + 1, after.0, "new session is one dirty path row");
                assert_eq!(
                    before.1 + 1,
                    after.1,
                    "witness insertion has its own generation and does not restart path indexing"
                );
                next_id += 1;
            }
        }

        assert!(
            complete,
            "the incremental scanner must finish its finite high-water lap"
        );
        assert_eq!(
            Some(1),
            generation,
            "concurrent starts must not reset the generation"
        );
        let indexed: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM cleanup_cohort_scan_rows WHERE namespace = ?1",
                [namespace],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 900 + next_id as i64);
        assert_eq!(
            0,
            store
                .cleanup_cohort_scan_state(namespace)
                .unwrap()
                .unwrap()
                .pending_dirty_rows
        );

        let changed_id: i64 = store
            .conn
            .query_row("SELECT MIN(id) FROM sessions", [], |row| row.get(0))
            .unwrap();
        let changed_path = format!("/tmp/aethyme-cleanup-cohort-path-change-{changed_id}");
        store
            .conn
            .execute(
                "UPDATE sessions SET worktree_path = ?2 WHERE id = ?1",
                params![changed_id, changed_path],
            )
            .unwrap();
        assert!(
            !store
                .cleanup_cohort_scan_state(namespace)
                .unwrap()
                .unwrap()
                .complete,
            "a path mutation makes the prior complete cache unavailable"
        );
        let dirty_page = store.cleanup_cohort_scan_page(namespace, 17, 300).unwrap();
        assert_eq!(dirty_page.dirty_sessions.len(), 1);
        let dirty_rows = dirty_page
            .dirty_sessions
            .iter()
            .map(|dirty| CleanupCohortDirtyResolvedRow {
                session_id: dirty.session_id,
                revision: dirty.revision,
                row: dirty.session.as_ref().map(resolved_row),
            })
            .collect::<Vec<_>>();
        store
            .persist_cleanup_cohort_dirty_page(
                namespace,
                dirty_page.state.generation,
                dirty_page.state.alias_refresh_generation,
                &dirty_rows,
                301,
            )
            .unwrap();
        let indexed_path: String = store
            .conn
            .query_row(
                "SELECT canonical_path FROM cleanup_cohort_scan_rows
                 WHERE namespace = ?1 AND session_id = ?2",
                params![namespace, changed_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed_path, changed_path);
        assert!(
            store
                .cleanup_cohort_scan_state(namespace)
                .unwrap()
                .unwrap()
                .complete
        );
    }

    #[test]
    fn compact_outbox_due_is_separate_from_full_checkout_grace() {
        let (_repository, mut store) = fixture_store();
        let id = insert_session(&mut store, "compact-outbox");
        store
            .conn
            .execute(
                "UPDATE sessions SET status = 'cleaned', cleanup_state = 'closed', closed_at = 1000
                 WHERE id = ?1",
                [id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO spawned_worktree_instances(session_id, witness_json)
                 VALUES (?1, '{}')",
                [id],
            )
            .unwrap();
        let tx = store.conn.transaction().unwrap();
        enqueue_checkout_cleanup_in_tx(&tx, id, 1000, 360, true).unwrap();
        tx.commit().unwrap();

        let full_due = 1000 + 360 * 3_600_000;
        let request = store.pending_checkout_cleanup_request(id).unwrap().unwrap();
        assert_eq!(request.not_before_ms, full_due);
        assert_eq!(request.compact_requested_at_ms, Some(1000));
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(true)
                .unwrap(),
            Some(1000)
        );
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(false)
                .unwrap(),
            Some(full_due),
            "disabled compaction ignores old immediate compact requests"
        );
        assert_eq!(
            store.next_pending_checkout_compaction_at().unwrap(),
            Some(1000)
        );

        let tx = store.conn.transaction().unwrap();
        enqueue_checkout_cleanup_in_tx(&tx, id, 1000, 24, false).unwrap();
        tx.commit().unwrap();
        let repeated = store.pending_checkout_cleanup_request(id).unwrap().unwrap();
        assert_eq!(
            repeated.not_before_ms, full_due,
            "a repeated close cannot shorten the full-removal grace"
        );
        assert_eq!(repeated.compact_requested_at_ms, Some(1000));

        store
            .defer_checkout_cleanup_compactions(&[id], 2000, 1500)
            .unwrap();
        assert_eq!(
            store
                .request_closed_spawned_checkout_compactions(&[id], 360, 1800)
                .unwrap(),
            1,
            "legacy reconciliation is idempotent for an already queued row"
        );
        assert_eq!(
            store
                .pending_checkout_cleanup_request(id)
                .unwrap()
                .unwrap()
                .compact_retry_after_ms,
            Some(2000),
            "reconciliation must not erase the bounded retry cooldown"
        );
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(true)
                .unwrap(),
            Some(2000)
        );
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(false)
                .unwrap(),
            Some(full_due)
        );
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(false)
                .unwrap(),
            Some(full_due)
        );

        // Tried and failed: a quarter of the request's age, from ten
        // minutes up to a day.
        let (minute, day) = (60_000, 86_400_000);
        for (age, wait) in [
            (0, 10 * minute),
            (40 * minute, 10 * minute),
            (day, day / 4),
            (58 * day, day),
        ] {
            let now = 1000 + age;
            assert_eq!(
                store
                    .back_off_failed_checkout_compactions(&[id], now)
                    .unwrap(),
                1
            );
            assert_eq!(
                store.next_pending_checkout_compaction_at().unwrap(),
                Some(now + wait),
                "a request {age} ms old"
            );
        }
    }

    #[test]
    fn compact_removal_completes_both_independent_outbox_lanes() {
        let (_repository, mut store) = fixture_store();
        let id = insert_session(&mut store, "compact-removal");
        store
            .conn
            .execute(
                "UPDATE sessions SET status = 'cleaned', cleanup_state = 'closed', closed_at = 1000
                 WHERE id = ?1",
                [id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO spawned_worktree_instances(session_id, witness_json)
                 VALUES (?1, '{}')",
                [id],
            )
            .unwrap();

        assert_eq!(
            store
                .request_closed_spawned_checkout_compactions(&[id], 360, 1000)
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(true)
                .unwrap(),
            Some(1000)
        );
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(false)
                .unwrap(),
            Some(1000 + 360 * 3_600_000)
        );

        store
            .conn
            .execute(
                "UPDATE sessions SET status = 'active', cleanup_state = 'open' WHERE id = ?1",
                [id],
            )
            .unwrap();
        assert_eq!(
            store
                .complete_checkout_cleanup_requests_after_removal(&[id], 1500)
                .unwrap(),
            0,
            "a delayed removal result cannot complete a reactivated session's obligation"
        );
        store
            .conn
            .execute(
                "UPDATE sessions SET status = 'cleaned', cleanup_state = 'cleaned' WHERE id = ?1",
                [id],
            )
            .unwrap();

        assert_eq!(
            store
                .pending_terminal_checkout_cleanup_ids(2000, 0, 10)
                .unwrap(),
            vec![id],
            "a crash between terminal session update and outbox settlement is recoverable"
        );
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(true)
                .unwrap(),
            Some(1000)
        );
        store
            .defer_terminal_checkout_cleanup_reconciliation(&[id], 2000)
            .unwrap();
        assert!(
            store
                .pending_terminal_checkout_cleanup_ids(2000, 0, 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .pending_terminal_checkout_cleanup_ids(
                    2001 + CHECKOUT_CLEANUP_RECONCILE_COOLDOWN_MS,
                    0,
                    10
                )
                .unwrap(),
            vec![id]
        );

        store
            .complete_checkout_cleanup_requests_after_removal(&[id], 2000)
            .unwrap();
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(true)
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .next_pending_checkout_cleanup_at_with_compaction(false)
                .unwrap(),
            None,
            "an early verified checkout removal must not create a 15-day no-op wake"
        );
    }

    #[test]
    fn bounded_legacy_closed_checkout_backfill_uses_original_close_time() {
        let (_repository, mut store) = fixture_store();
        let closed_id = insert_session(&mut store, "legacy-backfill-closed");
        let active_id = insert_session(&mut store, "legacy-backfill-active");
        let kept_id = insert_session(&mut store, "legacy-backfill-kept");
        store
            .conn
            .execute(
                "UPDATE sessions SET status = 'cleaned', cleanup_state = 'closed', closed_at = 2000
                 WHERE id = ?1",
                [closed_id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET status = 'cleaned', cleanup_state = 'closed', closed_at = 3000
                 WHERE id = ?1",
                [kept_id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO events (schema_version, ts, kind, session_id, payload_json)
                 VALUES (?1, 3000, ?2, ?3, '{\"cleanup\":{\"kept\":true}}')",
                params![
                    crate::schema::EVENTS_SCHEMA_VERSION,
                    crate::events::SESSION_FINISHED,
                    kept_id
                ],
            )
            .unwrap();

        assert_eq!(
            store
                .request_closed_spawned_checkout_cleanups(
                    &[closed_id, active_id, kept_id],
                    360,
                    9000
                )
                .unwrap(),
            1
        );
        let request = store
            .pending_checkout_cleanup_request(closed_id)
            .unwrap()
            .unwrap();
        assert_eq!(request.requested_at_ms, 9000);
        assert_eq!(request.not_before_ms, 2000 + 360 * 3_600_000);
        assert!(
            store
                .pending_checkout_cleanup_request(active_id)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .pending_checkout_cleanup_request(kept_id)
                .unwrap()
                .is_none()
        );

        store
            .request_closed_spawned_checkout_cleanups(&[closed_id], 24, 10_000)
            .unwrap();
        let repeated = store
            .pending_checkout_cleanup_request(closed_id)
            .unwrap()
            .unwrap();
        assert_eq!(repeated.requested_at_ms, 9000);
        assert_eq!(
            repeated.not_before_ms,
            2000 + 360 * 3_600_000,
            "reconciliation keeps the original due time and cannot shorten its grace"
        );
    }

    #[test]
    fn terminal_outbox_reconciliation_is_keyset_bounded_and_cooldown_aware() {
        let (_repository, mut store) = fixture_store();
        let first = insert_session(&mut store, "terminal-reconcile-first");
        let second = insert_session(&mut store, "terminal-reconcile-second");
        for id in [first, second] {
            store
                .conn
                .execute(
                    "UPDATE sessions SET status = 'cleaned', cleanup_state = 'closed', closed_at = 500
                     WHERE id = ?1",
                    [id],
                )
                .unwrap();
            store
                .request_closed_spawned_checkout_cleanups(&[id], 360, 500)
                .unwrap();
            store
                .conn
                .execute(
                    "UPDATE sessions SET cleanup_state = 'cleaned' WHERE id = ?1",
                    [id],
                )
                .unwrap();
        }
        assert_eq!(
            store
                .pending_terminal_checkout_cleanup_ids(500, 0, 1)
                .unwrap(),
            vec![first]
        );
        assert_eq!(
            store
                .pending_terminal_checkout_cleanup_ids(500, first, 1)
                .unwrap(),
            vec![second]
        );
        store
            .defer_terminal_checkout_cleanup_reconciliation(&[first], 800)
            .unwrap();
        assert_eq!(
            store
                .pending_terminal_checkout_cleanup_ids(800, 0, 10)
                .unwrap(),
            vec![second],
            "a terminal path that still exists is retried after a bounded cooldown"
        );
        assert_eq!(
            store.next_pending_checkout_cleanup_at().unwrap(),
            Some(500),
            "the second terminal record remains due until its own reconciliation"
        );
        store
            .defer_terminal_checkout_cleanup_reconciliation(&[second], 800)
            .unwrap();
        assert_eq!(
            store.next_pending_checkout_cleanup_at().unwrap(),
            Some(800 + CHECKOUT_CLEANUP_RECONCILE_COOLDOWN_MS)
        );
    }
}
