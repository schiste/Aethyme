use super::*;

mod advisory_deliveries;
mod advisory_reads;
mod advisory_records;
mod automation_note_records;
mod entry_exposures;
mod external_event_handling;
mod external_event_records;
mod holder_leases;
mod note_acknowledgements;
mod operation_liveness;
mod operation_lookups;
mod operation_queue;
mod operation_reconciliation;
mod operation_settlement;
mod operation_transitions;
mod session_note_records;
mod task_leases;
mod watch_records;
mod watch_status;

/// Every coordinated `git`/`gh` operation runs this to learn what holds its
/// repository's lock, so it must stay proportional to the unresolved rows,
/// not to the repository's history.
///
/// `ORDER BY +id` is deliberate. With a plain `ORDER BY id` SQLite satisfies
/// the ordering from `coordinated_operations_history_by_repository
/// (repository, id DESC)`, then visits every row the repository ever recorded
/// to test `status` and `effect`: 3.7 s over 113k rows, measured on
/// 2026-11-11. The unary plus makes the ordering unusable as an index hint, so
/// the planner seeks `coordinated_operations_by_repository
/// (repository, status, id)` and sorts the handful of unresolved rows.
const UNRESOLVED_COORDINATED_OPERATIONS_SQL: &str =
    "SELECT id, session_id, provider, repository, scope, effect,
            status, authorization_reason, command_json, pid,
            exit_code, details_json,
            created_at, updated_at, finished_at,
            host_operation_id, identity_provenance, agent_provenance_json
     FROM coordinated_operations
     WHERE repository = ?1
       AND effect <> 'read'
       AND status IN ('prepared', 'running', 'outcome_unknown')
     ORDER BY +id";

impl BrokerStore {
    /// Whether this session still owns a durable operation without a settled
    /// outcome. These journals survive a broker crash while a coordinated
    /// `git`/`gh` write or guarded command may still be running. Retirement
    /// uses `session_has_unresolved_operations_since_boot`, which also
    /// discounts receipts of an earlier boot; this unfiltered form remains
    /// for tests.
    #[cfg(test)]
    pub(crate) fn session_has_unresolved_operations(
        &self,
        session_id: i64,
    ) -> Result<bool, BrokerError> {
        self.conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM coordinated_operations
                    WHERE session_id = ?1 AND effect <> 'read'
                      AND status IN ('prepared', 'running', 'outcome_unknown')
                 ) OR EXISTS(
                    SELECT 1 FROM guarded_exec_receipts
                    WHERE session_id = ?1
                      AND phase IN ('starting', 'running', 'outcome_unknown')
                 )",
                [session_id],
                |row| row.get(0),
            )
            .map_err(BrokerError::from)
    }
}

#[cfg(test)]
mod finish_lease_query_tests {
    use super::*;

    fn new_session(name: &str, root: &std::path::Path) -> NewSession {
        NewSession {
            worktree_path: root
                .join(format!("{name}-worktree"))
                .to_string_lossy()
                .into_owned(),
            branch: format!("agent/finish-lease-{name}"),
            origin: SessionOrigin::Spawned,
            task: Some(name.to_owned()),
            diff_base: None,
            adoption_base: None,
            adopted_head: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            agent_identity: None,
        }
    }

    #[test]
    fn guarded_heartbeat_upgrades_renews_and_rejects_another_holder() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = BrokerStore::open(&temp.path().join("broker.db")).unwrap();
        let session = store
            .register_session(&new_session("task-lease", temp.path()))
            .unwrap();
        let holder = crate::session_holder::AgentProcess {
            pid: 3731,
            started: "Fri Oct 23 08:42:41 2026".into(),
            command: "/opt/codex agent --session 7".into(),
        };
        let other = crate::session_holder::AgentProcess {
            pid: 5000,
            started: "Fri Oct 23 09:01:00 2026".into(),
            command: "/opt/codex agent --session 8".into(),
        };
        store
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&crate::events::session_holder_bound_payload(
                    &holder,
                    "registered",
                    None,
                )),
            )
            .unwrap();
        let now = now_ms();

        assert_eq!(
            store
                .heartbeat_session_task_lease(session.id, &holder, now)
                .unwrap(),
            crate::session_holder::TaskLeaseHeartbeat::Upgraded
        );
        let upgraded = store
            .latest_session_holder_event(session.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            crate::session_holder::task_lease(&upgraded),
            Some(crate::session_holder::TaskLease::current())
        );
        let upgraded_payload: serde_json::Value =
            serde_json::from_str(upgraded.payload_json.as_deref().unwrap()).unwrap();
        assert_eq!(upgraded_payload["reason"], "registered");
        assert!(upgraded_payload.get("previous_pid").is_some());
        assert_eq!(
            store
                .heartbeat_session_task_lease(session.id, &holder, now + 1_000)
                .unwrap(),
            crate::session_holder::TaskLeaseHeartbeat::Current
        );
        assert_eq!(
            store
                .latest_session_holder_event(session.id)
                .unwrap()
                .unwrap()
                .id,
            upgraded.id,
            "renewal writes stay at most once per five minutes"
        );
        assert_eq!(
            store
                .heartbeat_session_task_lease(
                    session.id,
                    &holder,
                    now + crate::session_holder::TASK_LEASE_RENEWAL_INTERVAL_MS,
                )
                .unwrap(),
            crate::session_holder::TaskLeaseHeartbeat::Renewed
        );
        let renewed = store
            .latest_session_holder_event(session.id)
            .unwrap()
            .unwrap();
        assert!(renewed.id > upgraded.id);
        let renewed_payload: serde_json::Value =
            serde_json::from_str(renewed.payload_json.as_deref().unwrap()).unwrap();
        assert_eq!(renewed_payload["reason"], "registered");
        assert_eq!(
            renewed_payload["previous_pid"],
            upgraded_payload["previous_pid"]
        );
        assert_eq!(
            crate::session_holder::task_lease(&renewed),
            Some(crate::session_holder::TaskLease::current())
        );
        assert_eq!(
            store
                .heartbeat_session_task_lease(session.id, &other, now + 400_000)
                .unwrap(),
            crate::session_holder::TaskLeaseHeartbeat::NotHolder
        );
        assert_eq!(
            store
                .latest_session_holder_event(session.id)
                .unwrap()
                .unwrap()
                .id,
            renewed.id
        );
    }

    #[test]
    fn downgrade_and_reupgrade_preserve_binding_provenance() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = BrokerStore::open(&temp.path().join("broker.db")).unwrap();
        let session = store
            .register_session(&new_session("task-lease-downgrade", temp.path()))
            .unwrap();
        let holder = crate::session_holder::AgentProcess {
            pid: 3731,
            started: "Fri Oct 23 08:42:41 2026".into(),
            command: "/opt/codex agent --session 7".into(),
        };
        let other = crate::session_holder::AgentProcess {
            pid: 5000,
            started: "Fri Oct 23 09:01:00 2026".into(),
            command: "/opt/codex agent --session 8".into(),
        };
        let previous = crate::session_holder::AgentProcess {
            pid: 2700,
            started: "Fri Oct 23 08:00:00 2026".into(),
            command: "/opt/codex previous-holder".into(),
        };
        let mut payload: serde_json::Value = serde_json::from_str(
            &crate::events::session_holder_bound_payload(&holder, "take_over", Some(&previous)),
        )
        .unwrap();
        payload["binding_annotation"] = serde_json::json!("preserve-me");
        payload["task_lease"] = serde_json::json!({"version": 2, "duration_ms": 86_400_000});
        store
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&payload.to_string()),
            )
            .unwrap();
        let before = store
            .latest_session_holder_event(session.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .heartbeat_session_task_lease(session.id, &holder, now_ms())
                .unwrap(),
            crate::session_holder::TaskLeaseHeartbeat::LegacyProtected
        );
        assert_eq!(
            store
                .latest_session_holder_event(session.id)
                .unwrap()
                .unwrap()
                .id,
            before.id
        );
        assert_eq!(
            store
                .downgrade_session_task_lease_for_holder(session.id, Some(&other), now_ms())
                .unwrap(),
            crate::session_holder::TaskLeaseDowngrade::NotHolder
        );
        assert_eq!(
            store
                .downgrade_session_task_lease_for_holder(session.id, Some(&holder), now_ms())
                .unwrap(),
            crate::session_holder::TaskLeaseDowngrade::Downgraded
        );
        let downgraded = store
            .latest_session_holder_event(session.id)
            .unwrap()
            .unwrap();
        assert_eq!(crate::session_holder::task_lease(&downgraded), None);
        let downgraded_payload: serde_json::Value =
            serde_json::from_str(downgraded.payload_json.as_deref().unwrap()).unwrap();
        assert_eq!(downgraded_payload["reason"], "take_over");
        assert_eq!(downgraded_payload["previous_pid"], previous.pid);
        assert_eq!(downgraded_payload["previous_started"], previous.started);
        assert_eq!(downgraded_payload["binding_annotation"], "preserve-me");
        assert!(downgraded_payload.get("task_lease").is_none());

        assert_eq!(
            store
                .heartbeat_session_task_lease(session.id, &holder, now_ms())
                .unwrap(),
            crate::session_holder::TaskLeaseHeartbeat::Upgraded
        );
        let reupgraded = store
            .latest_session_holder_event(session.id)
            .unwrap()
            .unwrap();
        let reupgraded_payload: serde_json::Value =
            serde_json::from_str(reupgraded.payload_json.as_deref().unwrap()).unwrap();
        assert_eq!(reupgraded_payload["reason"], "take_over");
        assert_eq!(reupgraded_payload["previous_pid"], previous.pid);
        assert_eq!(reupgraded_payload["previous_started"], previous.started);
        assert_eq!(reupgraded_payload["binding_annotation"], "preserve-me");
        assert_eq!(
            crate::session_holder::task_lease(&reupgraded),
            Some(crate::session_holder::TaskLease::current())
        );
    }

    #[test]
    fn unresolved_operations_lookup_seeks_by_status_instead_of_walking_history() {
        let temp = tempfile::tempdir().unwrap();
        let store = BrokerStore::open(&temp.path().join("broker.db")).unwrap();
        let plan: Vec<String> = store
            .conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN {UNRESOLVED_COORDINATED_OPERATIONS_SQL}"
            ))
            .unwrap()
            .query_map(["repository"], |row| row.get::<_, String>(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(
            plan.iter().any(|step| step.contains(
                "USING INDEX coordinated_operations_by_repository (repository=? AND status=?)"
            )),
            "the lookup must seek the unresolved statuses, not scan the repository's history: {plan:?}"
        );
    }

    #[test]
    fn unresolved_guarded_exec_receipts_are_retirement_witnesses() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = BrokerStore::open(&temp.path().join("broker.db")).unwrap();
        let session = store
            .register_session(&new_session("task-lease-exec-witness", temp.path()))
            .unwrap();
        assert!(!store.session_has_unresolved_operations(session.id).unwrap());

        let starting = store.begin_guarded_exec_receipt(session.id).unwrap();
        assert!(store.session_has_unresolved_operations(session.id).unwrap());
        store
            .mark_guarded_exec_not_started(session.id, &starting)
            .unwrap();
        assert!(!store.session_has_unresolved_operations(session.id).unwrap());

        let running = store.begin_guarded_exec_receipt(session.id).unwrap();
        store
            .mark_guarded_exec_running(session.id, &running)
            .unwrap();
        assert!(store.session_has_unresolved_operations(session.id).unwrap());
        store
            .complete_guarded_exec_command(session.id, &running, "succeeded", Some(0), "verified")
            .unwrap();
        assert!(!store.session_has_unresolved_operations(session.id).unwrap());
    }

    #[test]
    fn post_close_lease_lookup_is_session_scoped_and_checks_closed_rows() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = BrokerStore::open(&temp.path().join("broker.db")).unwrap();
        let target = store
            .register_session(&new_session("target", temp.path()))
            .unwrap();
        let unrelated = store
            .register_session(&new_session("unrelated", temp.path()))
            .unwrap();

        store
            .set_session_status(target.id, SessionStatus::Closed, None)
            .unwrap();
        store
            .claim_lease(target.id, "unreleased-after-close", None)
            .unwrap();
        for index in 0..128 {
            store
                .claim_lease(unrelated.id, &format!("unrelated-lease-{index}"), None)
                .unwrap();
        }

        let now = now_ms();
        assert!(
            !store
                .active_leases_at(now)
                .unwrap()
                .iter()
                .any(|lease| lease.session_id == target.id),
            "active_leases intentionally excludes closed sessions"
        );
        assert!(
            store
                .has_unreleased_unexpired_lease_for_session_at(target.id, now)
                .unwrap(),
            "post-close verification must still see an unreleased target row"
        );
        let scoped = store
            .unreleased_unexpired_leases_for_sessions_at(&[target.id], now)
            .unwrap();
        assert_eq!(scoped.len(), 1, "unrelated lease history stays out");
        assert_eq!(scoped[0].session_id, target.id);
        assert_eq!(scoped[0].path, "unreleased-after-close");
        let mut chunked_ids = (-900..0).collect::<Vec<_>>();
        chunked_ids.push(target.id);
        let chunked = store
            .unreleased_unexpired_leases_for_sessions_at(&chunked_ids, now)
            .unwrap();
        assert_eq!(chunked.len(), 1, "the final ID chunk is queried");
        assert_eq!(chunked[0].session_id, target.id);
        let repeated_ids = vec![target.id; 901];
        assert_eq!(
            store
                .unreleased_unexpired_leases_for_sessions_at(&repeated_ids, now)
                .unwrap()
                .len(),
            1,
            "duplicate IDs across query chunks must not duplicate leases"
        );

        store
            .release_lease(target.id, "unreleased-after-close")
            .unwrap();
        assert!(
            !store
                .has_unreleased_unexpired_lease_for_session_at(target.id, now_ms())
                .unwrap(),
            "released target rows should no longer count"
        );
        assert!(
            store
                .unreleased_unexpired_leases_for_sessions_at(&[target.id], now_ms())
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .has_unreleased_unexpired_lease_for_session_at(unrelated.id, now_ms())
                .unwrap(),
            "unrelated active rows should be queried independently"
        );

        let expired = store
            .claim_lease(target.id, "expired-after-close", Some(1))
            .unwrap();
        assert!(
            !store
                .has_unreleased_unexpired_lease_for_session_at(
                    target.id,
                    expired.expires_at.unwrap(),
                )
                .unwrap(),
            "a row expiring at the query snapshot is no longer active"
        );
        assert!(
            store
                .unreleased_unexpired_leases_for_sessions_at(
                    &[target.id],
                    expired.expires_at.unwrap(),
                )
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn generic_path_release_still_releases_explicit_and_implicit_rows() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = BrokerStore::open(&temp.path().join("broker.db")).unwrap();
        let session = store
            .register_session(&new_session("path-wide-release", temp.path()))
            .unwrap();
        let path = "src/shared.rs";

        store.claim_lease(session.id, path, None).unwrap();
        store
            .set_implicit_leases(session.id, &[path.to_owned()])
            .unwrap();
        store.release_lease(session.id, path).unwrap();

        let leases = store.session_leases(session.id).unwrap();
        assert_eq!(leases.len(), 2);
        assert!(leases.iter().all(|lease| lease.released_at.is_some()));
    }
}
