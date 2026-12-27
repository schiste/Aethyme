use super::*;

mod lifecycle_creation;
mod lifecycle_records;
mod lifecycle_transitions;
mod observations;
mod operation_listing;
mod operation_records;
mod request_completion;
mod request_overrides;
mod request_queries;
mod request_records;

#[cfg(test)]
pub(crate) use operation_listing::GcUnresolvedOperation;

#[cfg(test)]
mod gc_operation_projection_tests {
    use super::*;

    #[test]
    fn gc_reads_all_unresolved_statuses_without_decoding_payloads_and_rejects_unknown_status() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE coordinated_operations (id INTEGER PRIMARY KEY, status TEXT NOT NULL, created_at INTEGER NOT NULL, agent_provenance_json TEXT);
            INSERT INTO coordinated_operations VALUES
                (1, 'prepared', 10, 'not-json'),
                (2, 'running', 20, 'not-json'),
                (3, 'outcome_unknown', 30, 'not-json'),
                (4, 'succeeded', 40, 'not-json'),
                (5, 'failed', 50, 'not-json'),
                (6, 'reconciled_succeeded', 60, 'not-json'),
                (7, 'reconciled_failed', 70, 'not-json');").unwrap();
        let store = BrokerStore {
            conn,
            path: PathBuf::from(":memory:"),
            _snapshot_dir: None,
            binding_scope: None,
        };
        assert_eq!(
            store.gc_unresolved_operations().unwrap(),
            vec![
                GcUnresolvedOperation {
                    id: 1,
                    created_at: 10
                },
                GcUnresolvedOperation {
                    id: 2,
                    created_at: 20
                },
                GcUnresolvedOperation {
                    id: 3,
                    created_at: 30
                },
            ]
        );
        store
            .conn
            .execute(
                "INSERT INTO coordinated_operations VALUES (8, 'future_status', 80, NULL)",
                [],
            )
            .unwrap();
        assert!(matches!(
            store.gc_unresolved_operations(),
            Err(BrokerError::InvalidEnumValue { .. })
        ));
    }
}
