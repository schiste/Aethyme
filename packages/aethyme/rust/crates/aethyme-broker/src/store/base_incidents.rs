use crate::BrokerError;
use crate::base_incidents::{
    BaseFailureIncident, MAX_OPEN_BASE_FAILURE_INCIDENTS, RETAIN_RESOLVED_BASE_FAILURE_INCIDENTS,
    invalid, normalize_test_ids,
};
use rusqlite::{OptionalExtension as _, TransactionBehavior, params};

mod gate_proofs;
mod incident_rows;
mod incident_transitions;

use gate_proofs::proof;
use incident_rows::COLUMNS;
use incident_rows::check_oid;
use incident_rows::from_row;
use incident_rows::get;

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> super::super::BrokerStore {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::schema::migrate(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO sessions (
            id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at)
            VALUES (1, '/repo/one', 'agent/one', 'adopted', 'active', 1, 1, 1),
                   (2, '/repo/two', 'agent/two', 'adopted', 'active', 1, 1, 1);",
        )
        .unwrap();
        super::super::BrokerStore {
            conn,
            path: ":memory:".into(),
            _snapshot_dir: None,
            binding_scope: None,
        }
    }

    fn run(
        store: &super::super::BrokerStore,
        status: &str,
        tree: &str,
        profile: Option<&str>,
        class: Option<&str>,
    ) -> i64 {
        store
            .conn
            .execute(
                "INSERT INTO gate_results (
            gate_name, tree_hash, definition_hash, execution_profile_hash, status,
            failure_class, exit_code, created_at)
            VALUES ('unit', ?1, 'definition', ?2, ?3, ?4, ?5, 100)",
                params![
                    tree,
                    profile,
                    status,
                    class,
                    if status == "pass" { 0 } else { 1 }
                ],
            )
            .unwrap();
        store.conn.last_insert_rowid()
    }

    fn confirm(
        store: &mut super::super::BrokerStore,
        owner: i64,
        run: i64,
    ) -> Result<BaseFailureIncident, BrokerError> {
        store.confirm_base_incident(
            owner,
            run,
            &"a".repeat(40),
            &"b".repeat(40),
            &["unit::regression".into()],
            Some(17),
        )
    }

    #[test]
    fn first_incident_owner_and_declared_tests_are_immutable_on_duplicate_confirmation() {
        let mut store = fixture();
        let run = run(
            &store,
            "fail",
            &"b".repeat(40),
            Some(&format!("sha256:{}", "c".repeat(64))),
            Some("test_failure"),
        );
        let first = confirm(&mut store, 1, run).unwrap();
        let second = store
            .confirm_base_incident(
                2,
                run,
                &first.base_commit,
                &first.tree_hash,
                &["different_test".into()],
                Some(99),
            )
            .unwrap();
        assert_eq!(second, first);
        assert_eq!(store.base_incidents().unwrap(), vec![first]);
    }

    #[test]
    fn confirmation_refuses_unqualified_or_nonbase_failures_without_recording() {
        let mut store = fixture();
        for (status, tree, profile, class) in [
            (
                "fail",
                "d".repeat(40),
                Some(format!("sha256:{}", "c".repeat(64))),
                Some("test_failure"),
            ),
            (
                "pass",
                "b".repeat(40),
                Some(format!("sha256:{}", "c".repeat(64))),
                None,
            ),
            ("fail", "b".repeat(40), None, Some("test_failure")),
            (
                "fail",
                "b".repeat(40),
                Some(format!("sha256:{}", "c".repeat(64))),
                Some("cached_prior_fail"),
            ),
            (
                "fail",
                "b".repeat(40),
                Some(format!("sha256:{}", "c".repeat(64))),
                Some("environment"),
            ),
        ] {
            let run = run(&store, status, &tree, profile.as_deref(), class);
            assert!(confirm(&mut store, 1, run).is_err());
        }
        let bare_digest = run(
            &store,
            "fail",
            &"b".repeat(40),
            Some(&"c".repeat(64)),
            Some("test_failure"),
        );
        assert!(confirm(&mut store, 1, bare_digest).is_err());
        let valid = run(
            &store,
            "fail",
            &"b".repeat(40),
            Some(&format!("sha256:{}", "c".repeat(64))),
            Some("test_failure"),
        );
        assert!(confirm(&mut store, 99, valid).is_err());
        assert!(store.base_incidents().unwrap().is_empty());
    }

    #[test]
    fn only_matching_profile_and_current_base_pass_resolves_and_retry_is_idempotent() {
        let mut store = fixture();
        let failed = run(
            &store,
            "fail",
            &"b".repeat(40),
            Some(&format!("sha256:{}", "c".repeat(64))),
            Some("test_failure"),
        );
        let incident = confirm(&mut store, 1, failed).unwrap();
        let wrong_profile = run(
            &store,
            "pass",
            &"e".repeat(40),
            Some(&format!("sha256:{}", "d".repeat(64))),
            None,
        );
        assert!(
            store
                .resolve_base_incident(incident.id, wrong_profile, &"f".repeat(40), &"e".repeat(40))
                .is_err()
        );
        let pass = run(
            &store,
            "pass",
            &"e".repeat(40),
            Some(&format!("sha256:{}", "c".repeat(64))),
            None,
        );
        assert!(
            store
                .resolve_base_incident(incident.id, pass, &"f".repeat(40), &"b".repeat(40))
                .is_err()
        );
        assert_eq!(store.base_incidents().unwrap()[0], incident);
        let resolved = store
            .resolve_base_incident(incident.id, pass, &"f".repeat(40), &"e".repeat(40))
            .unwrap();
        assert_eq!(resolved.resolved_run_id, Some(pass));
        assert_eq!(
            resolved.resolved_base_commit.as_deref(),
            Some("f".repeat(40).as_str())
        );
        assert_eq!(
            store
                .resolve_base_incident(incident.id, pass, &"f".repeat(40), &"e".repeat(40))
                .unwrap(),
            resolved
        );
        assert!(
            store
                .resolve_base_incident(incident.id, wrong_profile, &"f".repeat(40), &"e".repeat(40))
                .is_err()
        );
    }

    #[test]
    fn active_incident_capacity_is_bounded_and_not_silently_reaped() {
        let mut store = fixture();
        let run = run(
            &store,
            "fail",
            &"b".repeat(40),
            Some(&format!("sha256:{}", "c".repeat(64))),
            Some("build_failure"),
        );
        for i in 0..MAX_OPEN_BASE_FAILURE_INCIDENTS {
            store
                .confirm_base_incident(
                    1,
                    run,
                    &format!("{i:040x}"),
                    &"b".repeat(40),
                    &["compile".into()],
                    None,
                )
                .unwrap();
        }
        assert!(
            store
                .confirm_base_incident(
                    2,
                    run,
                    &"f".repeat(40),
                    &"b".repeat(40),
                    &["compile".into()],
                    None
                )
                .is_err()
        );
        assert_eq!(
            store.base_incidents().unwrap().len(),
            MAX_OPEN_BASE_FAILURE_INCIDENTS
        );
        assert!(
            store
                .base_incidents()
                .unwrap()
                .iter()
                .all(|r| r.resolved_at.is_none())
        );
    }

    #[test]
    fn test_identifiers_are_bounded_normalized_and_do_not_accept_control_text() {
        assert!(normalize_test_ids(&[]).is_err());
        assert!(normalize_test_ids(&["bad\nidentifier".into()]).is_err());
        assert!(normalize_test_ids(&[" test".into()]).is_err());
        assert!(normalize_test_ids(&["x".repeat(201)]).is_err());
        assert!(normalize_test_ids(&vec!["x".into(); 65]).is_err());
        assert_eq!(
            normalize_test_ids(&["z".into(), "a".into(), "z".into()]).unwrap(),
            vec!["a", "z"]
        );
    }

    #[test]
    fn resolved_history_is_bounded_while_open_incidents_survive() {
        let mut store = fixture();
        let failed = run(
            &store,
            "fail",
            &"b".repeat(40),
            Some(&format!("sha256:{}", "c".repeat(64))),
            Some("test_failure"),
        );
        let pass = run(
            &store,
            "pass",
            &"b".repeat(40),
            Some(&format!("sha256:{}", "c".repeat(64))),
            None,
        );
        let open = confirm(&mut store, 1, failed).unwrap();
        for i in 0..=RETAIN_RESOLVED_BASE_FAILURE_INCIDENTS {
            let incident = store
                .confirm_base_incident(
                    1,
                    failed,
                    &format!("{i:040x}"),
                    &"b".repeat(40),
                    &["compile".into()],
                    None,
                )
                .unwrap();
            store
                .resolve_base_incident(incident.id, pass, &"f".repeat(40), &"b".repeat(40))
                .unwrap();
        }
        let records = store.base_incidents().unwrap();
        assert_eq!(records.len(), 1 + RETAIN_RESOLVED_BASE_FAILURE_INCIDENTS);
        assert_eq!(records.iter().find(|r| r.id == open.id), Some(&open));
    }

    #[test]
    fn handoff_is_explicit_cas_preserves_proof_and_rolls_back_when_audit_fails() {
        let mut store = fixture();
        let failed = run(
            &store,
            "fail",
            &"b".repeat(40),
            Some(&format!("sha256:{}", "c".repeat(64))),
            Some("test_failure"),
        );
        let first = confirm(&mut store, 1, failed).unwrap();
        assert!(
            store
                .handoff_base_incident(first.id, 99, 2, "operator handoff")
                .is_err()
        );
        assert!(
            store
                .handoff_base_incident(first.id, 1, 99, "operator handoff")
                .is_err()
        );
        assert!(
            store
                .handoff_base_incident(first.id, 1, 2, "bad\nreason")
                .is_err()
        );
        assert_eq!(store.base_incidents().unwrap(), vec![first.clone()]);
        let handed = store
            .handoff_base_incident(first.id, 1, 2, "operator handoff")
            .unwrap();
        let mut expected = first.clone();
        expected.owner_session_id = 2;
        assert_eq!(handed, expected);
        let events = store.events_after(0, 1000).unwrap();
        let event = events
            .iter()
            .find(|event| event.kind == "base_failure.handoff")
            .unwrap();
        let payload: serde_json::Value =
            serde_json::from_str(event.payload_json.as_deref().unwrap()).unwrap();
        assert_eq!(payload["previous_owner_session_id"], 1);
        assert_eq!(payload["owner_session_id"], 2);
        assert_eq!(payload["reason"], "operator handoff");
        assert!(
            store
                .handoff_base_incident(first.id, 1, 2, "stale retry")
                .is_err()
        );
        store.conn.execute_batch("CREATE TRIGGER refuse_incident_handoff BEFORE INSERT ON events
            WHEN NEW.kind = 'base_failure.handoff' BEGIN SELECT RAISE(ABORT, 'synthetic audit failure'); END;").unwrap();
        assert!(
            store
                .handoff_base_incident(first.id, 2, 1, "audit must persist")
                .is_err()
        );
        assert_eq!(store.base_incidents().unwrap(), vec![handed]);
    }

    #[test]
    fn schema_56_repairs_its_advisory_table_without_raising_the_floor() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::schema::migrate(&conn).unwrap();
        let floor: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute_batch("DROP TABLE base_failure_incidents")
            .unwrap();
        crate::schema::migrate(&conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM base_failure_incidents", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
        let after: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(after, floor);
    }
}
