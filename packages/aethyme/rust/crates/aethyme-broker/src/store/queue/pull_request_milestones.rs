//! Record pull request milestones and read them for insights.

use super::*;

impl BrokerStore {
    /// Read every milestone with its linked session IDs in ascending order.
    pub(crate) fn insight_pull_requests(
        &self,
    ) -> Result<Vec<crate::InsightsPullRequest>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.rowid, m.repository, m.pr_number, m.opened_at, m.merged_at, l.session_id
             FROM pull_request_milestones m
             LEFT JOIN pull_request_session_links l
               ON l.repository = m.repository AND l.pr_number = m.pr_number
             ORDER BY COALESCE(m.merged_at, m.opened_at, m.first_seen_at), m.rowid, l.session_id",
        )?;
        let mut rows = stmt.query([])?;
        let mut pull_requests = Vec::new();
        let mut last_rowid = None;
        // The rowid keeps each milestone's links together even when timestamps tie.
        while let Some(row) = rows.next()? {
            let rowid = row.get::<_, i64>(0)?;
            if last_rowid != Some(rowid) {
                pull_requests.push(crate::InsightsPullRequest {
                    repository: row.get(1)?,
                    pr_number: row.get(2)?,
                    opened_at: row.get(3)?,
                    merged_at: row.get(4)?,
                    session_ids: Vec::new(),
                });
                last_rowid = Some(rowid);
            }
            if let Some(pr) = pull_requests.last_mut() {
                pr.session_ids.extend(row.get::<_, Option<i64>>(5)?);
            }
        }
        Ok(pull_requests)
    }

    /// Record when a pull request opened, first sighting wins.
    ///
    /// Idempotent on the pull request, because several observers can report the
    /// same pull request and the earliest `opened_at` any of them saw is the
    /// best answer available — later polls see a pull request that already
    /// exists and cannot recover when it was created.
    pub fn record_pull_request_opened(
        &mut self,
        repository: &str,
        pr_number: i64,
        session_id: Option<i64>,
        opened_at: i64,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        upsert_pull_request_milestone_in_tx(
            &tx,
            repository,
            pr_number,
            session_id,
            Some(opened_at),
            None,
            now,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Record when a pull request merged.
    pub fn record_pull_request_merged(
        &mut self,
        repository: &str,
        pr_number: i64,
        session_id: Option<i64>,
        merged_at: i64,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        upsert_pull_request_milestone_in_tx(
            &tx,
            repository,
            pr_number,
            session_id,
            None,
            Some(merged_at),
            now,
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[test]
fn insight_pull_requests_use_one_statement_for_any_history_size() {
    use std::cell::Cell;

    thread_local! {
        static STATEMENTS: Cell<usize> = const { Cell::new(0) };
    }

    let dir = tempfile::tempdir().unwrap();
    let mut store = BrokerStore::open(&dir.path().join("broker.db")).unwrap();
    // Only the link keys are relevant here. No session records are needed.
    store
        .conn
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    for count in [0_usize, 1, 1000] {
        let tx = store.conn.transaction().unwrap();
        tx.execute("DELETE FROM pull_request_milestones", [])
            .unwrap();
        for number in 1..=count - usize::from(count == 1000) {
            tx.execute(
                "INSERT INTO pull_request_milestones
                 (repository, pr_number, first_seen_at, updated_at) VALUES ('z', ?1, 10, 10)",
                [number],
            )
            .unwrap();
        }
        if count == 1000 {
            tx.execute_batch(
                "INSERT INTO pull_request_milestones
                 (repository, pr_number, opened_at, merged_at, first_seen_at, updated_at)
                 VALUES ('a', 1, 1, 10, 1, 10);
                 INSERT INTO pull_request_session_links
                 (repository, pr_number, session_id, linked_at)
                 VALUES ('z', 1, 9, 10), ('a', 1, 4, 10), ('z', 1, 2, 10), ('orphan', 1, 7, 10);",
            )
            .unwrap();
        }
        tx.commit().unwrap();

        STATEMENTS.set(0);
        store
            .conn
            .trace(Some(|_| STATEMENTS.set(STATEMENTS.get() + 1)));
        let rows = store.insight_pull_requests().unwrap();
        store.conn.trace(None);
        assert_eq!(STATEMENTS.get(), 1);
        assert_eq!(rows.len(), count);
        if count == 1 {
            assert!(rows[0].session_ids.is_empty());
        } else if count == 1000 {
            assert_eq!(rows[0].repository, "z");
            assert_eq!(rows[0].session_ids, [2, 9]);
            assert_eq!((rows[0].opened_at, rows[0].merged_at), (None, None));
            assert_eq!(rows[999].repository, "a");
            assert_eq!(rows[999].session_ids, [4]);
            assert_eq!(
                (rows[999].opened_at, rows[999].merged_at),
                (Some(1), Some(10))
            );
        }
    }
}
