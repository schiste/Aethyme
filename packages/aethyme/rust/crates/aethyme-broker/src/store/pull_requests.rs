use super::*;

mod artifact_sweep_namespace;
mod delivery_claims;
mod delivery_context;
mod delivery_subscriptions;
mod event_appends;
mod event_reads;
mod fixture_adjustments;
mod gc_candidates;
mod gc_deletion;
mod gc_event_needs;
mod gc_gate_candidates;
mod gc_gate_selection;
mod gc_row_fingerprints;
mod gc_row_selection;
mod holder_events;
mod lease_release_events;
mod lease_requests;
mod meta_values;
mod recent_events;
mod retirement_meta;
mod session_events;
mod watch_polls;

use gc_event_needs::GC_EVENT_CANDIDATES_SQL;
use gc_event_needs::gc_event_blocker_needs_for_ids;
use gc_gate_selection::GATE_CLEAR_MARKER_GUARD_SQL;
pub(crate) use gc_gate_selection::GateSelection;
use gc_gate_selection::attach_gc_row_content_fingerprints;
use gc_row_fingerprints::append_gc_id_filter;
use gc_row_fingerprints::gc_row_content_fingerprint;
use gc_row_fingerprints::gc_row_table;

const ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY: &str = "gc.artifact_sweep.v2.context_registry";

const ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX: usize = 64;

const ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX_BYTES: usize = 8 * 1024;

#[cfg(test)]
mod gc_event_blocker_needs_tests {
    use super::gc_event_blocker_needs_for_ids;

    #[test]
    fn bounded_batches_probe_only_blockers_for_current_event_prefixes() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE events (id INTEGER PRIMARY KEY, kind TEXT NOT NULL);
             INSERT INTO events (id, kind) VALUES
                 (1, 'gate.pass'),
                 (2, 'Advisory.fixture'),
                 (3, 'exposure.fixture'),
                 (4, 'operation.fixture'),
                 (5, 'merge.fixture');",
        )
        .unwrap();

        assert_eq!(
            gc_event_blocker_needs_for_ids(&conn, Some(&[1])).unwrap(),
            [false; 4]
        );
        assert_eq!(
            gc_event_blocker_needs_for_ids(&conn, Some(&[])).unwrap(),
            [false; 4]
        );
        assert_eq!(
            gc_event_blocker_needs_for_ids(&conn, Some(&[2, 5])).unwrap(),
            [true, false, false, true]
        );
        assert_eq!(
            gc_event_blocker_needs_for_ids(&conn, Some(&[2, 3, 4, 5])).unwrap(),
            [true; 4]
        );
        assert_eq!(
            gc_event_blocker_needs_for_ids(&conn, Some(&[999])).unwrap(),
            [false; 4]
        );
        assert_eq!(
            gc_event_blocker_needs_for_ids(&conn, None).unwrap(),
            [true; 4]
        );
    }
}

#[cfg(test)]
mod artifact_sweep_namespace_tests {
    use super::*;
    use crate::broker::ArtifactSweepNamespaceRegistration;
    use std::sync::{Arc, Barrier};

    fn namespace(value: u64) -> String {
        format!("{value:064x}")
    }

    #[test]
    fn registry_cap_is_atomic_and_existing_namespaces_are_never_evicted() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("broker.db");
        drop(BrokerStore::open(&database).unwrap());

        let retained = namespace(0);
        {
            let mut store = BrokerStore::open(&database).unwrap();
            for value in 0..ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX - 1 {
                assert_eq!(
                    store
                        .register_artifact_sweep_namespace(&namespace(value as u64))
                        .unwrap(),
                    ArtifactSweepNamespaceRegistration::Registered
                );
            }
            store
                .meta_set(
                    &format!("gc.artifact_sweep.v2.{retained}.cursor_session_id"),
                    "17",
                )
                .unwrap();
        }

        let barrier = Arc::new(Barrier::new(3));
        let contenders = [namespace(1_000), namespace(1_001)];
        let handles = contenders.map(|candidate| {
            let database = database.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                let mut store = BrokerStore::open(&database).unwrap();
                store.register_artifact_sweep_namespace(&candidate).unwrap()
            })
        });
        barrier.wait();
        let outcomes = handles.map(|handle| handle.join().unwrap());
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| **outcome == ArtifactSweepNamespaceRegistration::Registered)
                .count(),
            1
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| **outcome == ArtifactSweepNamespaceRegistration::AtCapacity)
                .count(),
            1
        );

        let mut store = BrokerStore::open(&database).unwrap();
        let registry: Vec<String> = serde_json::from_str(
            &store
                .meta_get(ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(registry.len(), ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX);
        assert!(registry.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(
            store.register_artifact_sweep_namespace(&retained).unwrap(),
            ArtifactSweepNamespaceRegistration::Registered
        );
        assert_eq!(
            store
                .meta_get(&format!(
                    "gc.artifact_sweep.v2.{retained}.cursor_session_id"
                ))
                .unwrap()
                .as_deref(),
            Some("17")
        );
    }

    #[test]
    fn meta_compare_and_set_rejects_a_second_handle_with_a_stale_value() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("broker.db");
        drop(BrokerStore::open(&database).unwrap());
        let first = BrokerStore::open(&database).unwrap();
        let second = BrokerStore::open(&database).unwrap();
        let key = "auto_cleanup.cursor";

        let first_read = first.meta_get(key).unwrap();
        let second_read = second.meta_get(key).unwrap();
        assert_eq!(first_read, None);
        assert_eq!(second_read, first_read);

        assert!(
            first
                .meta_compare_and_set(key, first_read.as_deref(), "first")
                .unwrap()
        );
        assert!(
            !second
                .meta_compare_and_set(key, second_read.as_deref(), "stale-second")
                .unwrap()
        );
        assert_eq!(first.meta_get(key).unwrap().as_deref(), Some("first"));

        assert!(
            second
                .meta_compare_and_set(key, Some("first"), "second")
                .unwrap()
        );
        assert!(
            !first
                .meta_compare_and_set(key, Some("first"), "stale-third")
                .unwrap()
        );
        assert_eq!(second.meta_get(key).unwrap().as_deref(), Some("second"));
    }

    #[test]
    fn malformed_or_oversized_registry_is_preserved_and_refuses_registration() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();

        for invalid in [
            "not-json".to_string(),
            "x".repeat(ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX_BYTES + 1),
            serde_json::json!([namespace(2), namespace(1)]).to_string(),
            serde_json::json!([namespace(1), namespace(1)]).to_string(),
            serde_json::json!(["A".repeat(64)]).to_string(),
            serde_json::json!(["too-short"]).to_string(),
        ] {
            store
                .meta_set(ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY, &invalid)
                .unwrap();
            assert_eq!(
                store
                    .register_artifact_sweep_namespace(&namespace(3))
                    .unwrap(),
                ArtifactSweepNamespaceRegistration::InvalidRegistry
            );
            assert_eq!(
                store
                    .meta_get(ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY)
                    .unwrap()
                    .as_deref(),
                Some(invalid.as_str())
            );
        }
        let valid_registry = serde_json::json!([namespace(3)]).to_string();
        store
            .meta_set(ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY, &valid_registry)
            .unwrap();
        assert_eq!(
            store
                .register_artifact_sweep_namespace("invalid-namespace")
                .unwrap(),
            ArtifactSweepNamespaceRegistration::InvalidRegistry
        );
        assert_eq!(
            store
                .meta_get(ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY)
                .unwrap()
                .as_deref(),
            Some(valid_registry.as_str())
        );

        let blob = vec![0xff; 16];
        store
            .conn
            .execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![
                    ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY,
                    rusqlite::types::Value::Blob(blob.clone()),
                ],
            )
            .unwrap();
        assert_eq!(
            store
                .register_artifact_sweep_namespace(&namespace(3))
                .unwrap(),
            ArtifactSweepNamespaceRegistration::InvalidRegistry
        );
        let value_type: String = store
            .conn
            .query_row(
                "SELECT typeof(value) FROM meta WHERE key = ?1",
                [ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(value_type, "blob");
        let raw_value: rusqlite::types::Value = store
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw_value, rusqlite::types::Value::Blob(blob));
    }
}

#[cfg(test)]
mod gc_event_age_index_tests {
    use super::*;

    #[test]
    fn event_inventory_uses_age_index_and_preserves_id_order() {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO events (id, schema_version, ts, kind) VALUES
            (1, 1, 20, 'fixture'), (2, 1, 10, 'fixture'), (3, 1, 30, 'fixture');",
        )
        .unwrap();
        let sql = format!("EXPLAIN QUERY PLAN {GC_EVENT_CANDIDATES_SQL} ORDER BY e.ts, e.id");
        let details: Vec<String> = conn
            .prepare(&sql)
            .unwrap()
            .query_map(params![25, 0, 0, 0, 0], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            details
                .iter()
                .any(|detail| detail.contains("events_by_retention_age")),
            "{details:?}"
        );
        let store = BrokerStore {
            conn,
            path: PathBuf::from(":memory:"),
            _snapshot_dir: None,
            binding_scope: None,
        };
        let ids: Vec<_> = store
            .gc_row_candidates_for_health(25, 0, 0)
            .unwrap()
            .into_iter()
            .filter(|row| row.kind == crate::GcRowKind::Event)
            .map(|row| row.id)
            .collect();
        assert_eq!(ids, [1, 2]);
        // A missing index must still produce the same candidate order.
        store
            .conn
            .execute("DROP INDEX events_by_retention_age", [])
            .unwrap();
        let ids: Vec<_> = store
            .gc_row_candidates_for_health(25, 0, 0)
            .unwrap()
            .into_iter()
            .filter(|row| row.kind == crate::GcRowKind::Event)
            .map(|row| row.id)
            .collect();
        assert_eq!(ids, [1, 2]);
    }
}
