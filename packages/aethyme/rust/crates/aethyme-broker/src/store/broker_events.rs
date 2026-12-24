use super::*;
use crate::audit::{
    BrokerEvent, BrokerOutcome, BrokerStage, NewBrokerEvent, format_utc_ms, utc_now_ms,
};
use serde_json::Value;

mod audit_queries;
mod event_rows;
mod optimization_metrics;
mod recording;

pub(crate) use audit_queries::VerifiedTrainSession;
pub(super) use event_rows::broker_event_from_row;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{BrokerStage, NewBrokerEvent};
    use serde_json::json;

    fn init_repository(root: &Path) {
        let output = std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(output.status.success());
    }

    #[test]
    fn verified_train_candidates_excludes_published_and_ambiguous_trains() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let now = utc_now_ms();
        for session_id in 1..=3 {
            store
                .conn
                .execute(
                    "INSERT INTO sessions (
                         id, worktree_path, branch, origin, status, created_at,
                         updated_at, last_activity_at, jj_change_id
                     ) VALUES (?1, ?2, ?3, 'spawned', 'active', ?4, ?4, ?4, ?5)",
                    params![
                        session_id,
                        format!("/repo/{session_id}"),
                        format!("agent/{session_id}"),
                        now,
                        format!("change-{session_id}"),
                    ],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO merge_queue (
                         session_id, head_commit, base_commit, status, created_at, updated_at
                     ) VALUES (?1, ?2, 'base', 'verified', ?3, ?3)",
                    params![session_id, format!("head-{session_id}"), now],
                )
                .unwrap();
        }

        let mut published = NewBrokerEvent::new(BrokerStage::PrPush, BrokerOutcome::Ok, 10);
        published.session_id = Some(1);
        published.train_id = Some("train-already-published".into());
        store
            .record_broker_event(repository.path(), published)
            .unwrap();

        let mut assembled = NewBrokerEvent::new(BrokerStage::TrainAssemble, BrokerOutcome::Ok, 10);
        assembled.session_id = Some(3);
        assembled.train_id = Some("train-interrupted".into());
        store
            .record_broker_event(repository.path(), assembled)
            .unwrap();
        let publication = store
            .create_coordinated_operation(&NewCoordinatedOperation {
                session_id: 3,
                provider: OperationProvider::Git,
                repository: "fixture/project".into(),
                scope: "repository".into(),
                effect: OperationEffect::Write,
                authorization_reason: Some(
                    "publish verified integration train train-interrupted".into(),
                ),
                command_json: r#"["push","origin","head:refs/heads/agent/train-interrupted"]"#
                    .into(),
                pid: i64::from(std::process::id()),
                host_operation_id: None,
                identity_provenance: OperationIdentityProvenance::LocalRepository,
            })
            .unwrap();

        let eligible = |store: &BrokerStore| {
            store
                .verified_train_candidates(8)
                .unwrap()
                .into_iter()
                .map(|candidate| candidate.session_id)
                .collect::<Vec<_>>()
        };
        for status in [
            "prepared",
            "running",
            "outcome_unknown",
            "succeeded",
            "reconciled_succeeded",
        ] {
            store
                .conn
                .execute(
                    "UPDATE coordinated_operations SET status = ?1 WHERE id = ?2",
                    params![status, publication.id],
                )
                .unwrap();
            assert_eq!(eligible(&store), [2], "{status}");
        }
        for status in ["failed", "reconciled_failed"] {
            store
                .conn
                .execute(
                    "UPDATE coordinated_operations SET status = ?1 WHERE id = ?2",
                    params![status, publication.id],
                )
                .unwrap();
            assert_eq!(eligible(&store), [2, 3], "{status}");
        }
    }

    #[test]
    fn broker_event_insert_is_immutable_and_mirrored_to_jsonl() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let mut event =
            NewBrokerEvent::new(BrokerStage::ConflictDetected, BrokerOutcome::Conflict, 12);
        event.trace_id = Some("trace-test".into());
        event.conflicted_files = vec!["src/lib.rs".into(), "Cargo.toml".into()];
        event.metadata = json!({"rebase_count": 3});
        let recorded = store.record_broker_event(repository.path(), event).unwrap();

        assert_eq!(recorded.trace_id, "trace-test");
        assert_eq!(recorded.duration_ms, 12);
        assert_eq!(
            recorded.conflicted_files_json,
            vec!["src/lib.rs".to_string(), "Cargo.toml".to_string()]
        );
        let text =
            std::fs::read_to_string(repository.path().join(".aethyme/telemetry/events.jsonl"))
                .unwrap();
        let mirrored: BrokerEvent = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(mirrored.event_id, recorded.event_id);
        assert_eq!(mirrored.trace_id, "trace-test");

        let update = store.conn.execute(
            "UPDATE broker_events SET outcome = 'ok' WHERE event_id = ?1",
            [recorded.event_id],
        );
        assert!(update.is_err());
    }

    #[test]
    fn opening_the_store_retries_events_waiting_in_the_jsonl_outbox() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let ts_utc = format_utc_ms(utc_now_ms());
        let event_id = store
            .conn
            .query_row(
                "INSERT INTO broker_events (
                     ts_utc, trace_id, stage, outcome, duration_ms,
                     conflicted_files_json, metadata_json
                 ) VALUES (?1, 'trace-retry', 'workspace_create', 'ok', 17, '[]', '{}')
                 RETURNING event_id",
                [ts_utc],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        drop(store);

        let reopened = BrokerStore::open_in_repo(repository.path()).unwrap();
        let text =
            std::fs::read_to_string(repository.path().join(".aethyme/telemetry/events.jsonl"))
                .unwrap();
        let mirrored: BrokerEvent = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(mirrored.event_id, event_id);
        assert_eq!(mirrored.trace_id, "trace-retry");
        assert_eq!(mirrored.duration_ms, 17);
        let pending: i64 = reopened
            .conn
            .query_row(
                "SELECT COUNT(*) FROM broker_event_sink_outbox WHERE event_id = ?1",
                [event_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending, 0);
    }

    #[test]
    fn unresolved_conflict_keeps_start_and_all_file_paths_until_resolution() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO sessions (id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at)
                 VALUES (1, '/repo/1', 'agent/1', 'adopted', 'active', ?1, ?1, ?1)",
                [utc_now_ms()],
            )
            .unwrap();

        for path in ["src/a.rs", "src/b.rs"] {
            let mut conflict =
                NewBrokerEvent::new(BrokerStage::ConflictDetected, BrokerOutcome::Conflict, 1);
            conflict.session_id = Some(1);
            conflict.conflicted_files = vec![path.into()];
            store
                .record_broker_event(repository.path(), conflict)
                .unwrap();
        }
        let (started_at, files) = store
            .unresolved_conflict(1)
            .unwrap()
            .expect("conflict episode is open");
        assert!(started_at <= utc_now_ms());
        assert_eq!(files, ["src/a.rs", "src/b.rs"]);

        let mut resolved = NewBrokerEvent::new(BrokerStage::ConflictResolved, BrokerOutcome::Ok, 3);
        resolved.session_id = Some(1);
        store
            .record_broker_event(repository.path(), resolved)
            .unwrap();
        assert!(store.unresolved_conflict(1).unwrap().is_none());
    }

    #[test]
    fn train_conflict_bisection_remains_open_until_a_conflict_resolved_event() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO sessions (id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at)
                 VALUES (1, '/repo/1', 'agent/1', 'spawned', 'active', ?1, ?1, ?1)",
                [utc_now_ms()],
            )
            .unwrap();
        let mut bisected =
            NewBrokerEvent::new(BrokerStage::TrainBisect, BrokerOutcome::Bisected, 20);
        bisected.session_id = Some(1);
        bisected.conflicted_files = vec!["src/train-conflict.rs".into()];
        bisected.metadata = json!({"reason": "jj_conflict"});
        store
            .record_broker_event(repository.path(), bisected)
            .unwrap();

        let (started_at, files) = store
            .unresolved_conflict(1)
            .unwrap()
            .expect("train conflict remains open until the session syncs cleanly");
        assert!(started_at <= utc_now_ms());
        assert_eq!(files, ["src/train-conflict.rs"]);

        let mut resolved =
            NewBrokerEvent::new(BrokerStage::ConflictResolved, BrokerOutcome::Ok, 35);
        resolved.session_id = Some(1);
        store
            .record_broker_event(repository.path(), resolved)
            .unwrap();
        assert!(store.unresolved_conflict(1).unwrap().is_none());
    }

    #[test]
    fn every_vcs_stage_is_persisted_with_trace_duration_and_file_attribution() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let stages = [
            BrokerStage::WorkspaceCreate,
            BrokerStage::AgentExec,
            BrokerStage::RebaseSync,
            BrokerStage::ConflictDetected,
            BrokerStage::ConflictResolved,
            BrokerStage::GateRun,
            BrokerStage::TrainAssemble,
            BrokerStage::TrainBisect,
            BrokerStage::PrPush,
        ];
        let mut expected = Vec::new();
        for (index, stage) in stages.into_iter().enumerate() {
            let mut event = NewBrokerEvent::new(
                stage,
                if matches!(stage, BrokerStage::ConflictDetected) {
                    BrokerOutcome::Conflict
                } else if matches!(stage, BrokerStage::TrainBisect) {
                    BrokerOutcome::Bisected
                } else {
                    BrokerOutcome::Ok
                },
                i64::try_from(index + 1).unwrap(),
            );
            event.trace_id = Some("trace-stage-loop".into());
            event.session_id = None;
            event.train_id = Some("train-stage-loop".into());
            event.base_target_sha = Some("base-sha".into());
            event.head_commit_sha = Some("head-sha".into());
            event.conflicted_files = if matches!(
                stage,
                BrokerStage::ConflictDetected | BrokerStage::TrainBisect
            ) {
                vec!["src/conflicted.rs".into()]
            } else {
                Vec::new()
            };
            event.metadata = json!({"sequence": index});
            expected.push((
                stage.as_str(),
                event.duration_ms,
                event.conflicted_files.clone(),
            ));
            store.record_broker_event(repository.path(), event).unwrap();
        }

        let rows: Vec<BrokerEvent> = {
            let mut statement = store
                .conn
                .prepare(
                    "SELECT event_id, ts_utc, trace_id, session_id, train_id, jj_change_id,
                        stage, outcome, duration_ms, base_target_sha, head_commit_sha,
                        files_touched_count, conflicted_files_json, metadata_json
                 FROM broker_events ORDER BY event_id",
                )
                .unwrap();
            statement
                .query_map([], broker_event_from_row)
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(rows.len(), expected.len());
        for (row, (stage, duration, files)) in rows.iter().zip(expected) {
            assert_eq!(row.trace_id, "trace-stage-loop");
            assert_eq!(row.stage.as_str(), stage);
            assert_eq!(row.duration_ms, duration);
            assert_eq!(row.conflicted_files_json, files);
            assert!(crate::audit::parse_utc_ms(&row.ts_utc).is_some());
        }

        let jsonl =
            std::fs::read_to_string(repository.path().join(".aethyme/telemetry/events.jsonl"))
                .unwrap();
        let mirrored = jsonl
            .lines()
            .map(|line| serde_json::from_str::<BrokerEvent>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(mirrored.len(), stages.len());
        assert_eq!(
            mirrored
                .iter()
                .map(|event| event.event_id)
                .collect::<Vec<_>>(),
            rows.iter().map(|event| event.event_id).collect::<Vec<_>>()
        );
        assert_eq!(
            mirrored[3].conflicted_files_json,
            vec!["src/conflicted.rs".to_owned()]
        );
    }

    #[test]
    fn optimization_metrics_compute_compression_percentiles_starvation_and_hotspots() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        std::fs::create_dir_all(repository.path().join(".aethyme")).unwrap();
        std::fs::write(
            repository.path().join(".aethyme/config.toml"),
            "[metrics]\nstarvation_rebase_count = 5\nstarvation_age_hours = 24\n",
        )
        .unwrap();
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let now = utc_now_ms();
        for id in 1..=3 {
            store.conn.execute(
                "INSERT INTO sessions (id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, ?3, 'adopted', 'active', ?4, ?4, ?4)",
                params![id, format!("/repo/{id}"), format!("agent/{id}"), if id == 3 { now - 25 * 3_600_000 } else { now }],
            ).unwrap();
        }

        let add = |store: &mut BrokerStore,
                   session_id: i64,
                   stage: BrokerStage,
                   outcome: BrokerOutcome,
                   duration_ms: i64,
                   train_id: Option<&str>,
                   files: &[&str],
                   metadata: serde_json::Value| {
            let mut event = NewBrokerEvent::new(stage, outcome, duration_ms);
            event.session_id = Some(session_id);
            event.train_id = train_id.map(str::to_owned);
            event.conflicted_files = files.iter().map(|path| (*path).to_owned()).collect();
            event.metadata = metadata;
            store.record_broker_event(repository.path(), event).unwrap();
        };
        for session_id in [1, 2] {
            add(
                &mut store,
                session_id,
                BrokerStage::WorkspaceCreate,
                BrokerOutcome::Ok,
                1,
                None,
                &[],
                json!({}),
            );
            add(
                &mut store,
                session_id,
                BrokerStage::RebaseSync,
                BrokerOutcome::Ok,
                5,
                None,
                &[],
                json!({"rebased": true}),
            );
            add(
                &mut store,
                session_id,
                BrokerStage::PrPush,
                BrokerOutcome::Ok,
                9,
                Some("train-metrics"),
                &[],
                json!({"pr_number": 12}),
            );
        }
        add(
            &mut store,
            1,
            BrokerStage::ConflictDetected,
            BrokerOutcome::Conflict,
            1,
            None,
            &["src/lib.rs", "Cargo.toml"],
            json!({}),
        );
        add(
            &mut store,
            1,
            BrokerStage::ConflictDetected,
            BrokerOutcome::Conflict,
            2,
            None,
            &["src/lib.rs"],
            json!({}),
        );
        add(
            &mut store,
            1,
            BrokerStage::ConflictResolved,
            BrokerOutcome::Ok,
            45,
            None,
            &[],
            json!({}),
        );
        for duration in [10, 20, 30] {
            add(
                &mut store,
                1,
                BrokerStage::GateRun,
                BrokerOutcome::Ok,
                duration,
                Some("train-metrics"),
                &[],
                json!({"gate": "rust"}),
            );
        }
        add(
            &mut store,
            2,
            BrokerStage::TrainBisect,
            BrokerOutcome::Bisected,
            0,
            Some("train-metrics"),
            &["src/lib.rs"],
            json!({"reason": "jj_conflict"}),
        );
        add(
            &mut store,
            3,
            BrokerStage::RebaseSync,
            BrokerOutcome::Conflict,
            7,
            None,
            &["src/lib.rs"],
            json!({"rebased": false}),
        );
        add(
            &mut store,
            3,
            BrokerStage::ConflictDetected,
            BrokerOutcome::Conflict,
            2,
            None,
            &["src/lib.rs"],
            json!({}),
        );

        let since = format_utc_ms(now - 3_600_000);
        let metrics = store
            .broker_optimization_metrics(repository.path(), &since, 3_600, None)
            .unwrap();
        assert_eq!(metrics["throughput"]["sessions_pushed"], 2);
        assert_eq!(metrics["throughput"]["sessions_completed"], 2);
        assert_eq!(metrics["throughput"]["consolidated_prs_pushed"], 1);
        assert_eq!(metrics["throughput"]["compression_ratio"], 2.0);
        assert_eq!(
            metrics["latency_ms"]["session_lead_time"]["sample_count"],
            2
        );
        assert_eq!(metrics["latency_ms"]["gate_execution"]["p50"], 20);
        assert_eq!(metrics["latency_ms"]["gate_execution"]["p95"], 30);
        assert_eq!(metrics["latency_ms"]["gate_execution"]["p99"], 30);
        assert_eq!(metrics["conflicts"]["conflict_rate_pct"], 200.0 / 3.0);
        assert_eq!(metrics["conflicts"]["sessions_with_rebase_attempt"], 3);
        assert_eq!(
            metrics["conflicts"]["conflict_hotspots"][0]["path"],
            "src/lib.rs"
        );
        assert_eq!(metrics["conflicts"]["conflict_hotspots"][0]["count"], 4);
        assert_eq!(metrics["conflicts"]["train_bisections"], 1);
        assert_eq!(metrics["starvation"]["count"], 1);
        assert_eq!(metrics["starvation"]["sessions"][0]["session_id"], 3);
    }
}
