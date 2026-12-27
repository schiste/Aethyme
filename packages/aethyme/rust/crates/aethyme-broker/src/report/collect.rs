//! Building a report snapshot.

use super::*;

impl<'a> ReportSnapshotBuilder<'a> {
    pub fn gate_observations(mut self, gates: &'a [ReportGateObservation<'a>]) -> Self {
        self.gates = gates;
        self
    }

    /// Opt in to task text and coordinated-operation authorization reasons.
    /// Future CLI capture must wire this only from an explicit
    /// `--include-task` invocation flag.
    pub fn include_task(mut self, include: bool) -> Self {
        self.include_task = include;
        self
    }

    pub fn build(self) -> ReportSnapshot {
        let session = self.session.map(|session| ReportSession {
            id: session.id,
            branch: session.branch.clone(),
            origin: session.origin,
            status: session.status,
            diff_base: session.diff_base.clone(),
            task: self.include_task.then(|| session.task.clone()).flatten(),
        });

        let mut recent_event_types = self
            .events
            .iter()
            .filter(|event| is_safe_event_kind(&event.kind))
            .map(|event| ReportEventType {
                id: event.id,
                recorded_at: event.ts,
                kind: event.kind.clone(),
                session_id: event.session_id,
            })
            .collect::<Vec<_>>();
        recent_event_types.sort_by(|left, right| {
            right
                .id
                .cmp(&left.id)
                .then_with(|| right.recorded_at.cmp(&left.recorded_at))
                .then_with(|| left.kind.cmp(&right.kind))
        });
        recent_event_types.truncate(REPORT_RECENT_EVENT_LIMIT);

        let mut operations = self
            .operations
            .iter()
            .map(|operation| ReportOperation {
                id: operation.id,
                session_id: operation.session_id,
                provider: operation.provider,
                repository: operation.repository.clone(),
                effect: operation.effect,
                status: operation.status,
                exit_code: operation.exit_code,
                started_at: operation.created_at,
                finished_at: operation.finished_at,
                authorization_reason: self
                    .include_task
                    .then(|| operation.authorization_reason.clone())
                    .flatten(),
            })
            .collect::<Vec<_>>();
        operations.sort_by(|left, right| {
            right
                .started_at
                .cmp(&left.started_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        operations.truncate(REPORT_RECENT_OPERATION_LIMIT);

        let mut gates = self
            .gates
            .iter()
            .map(|observation| ReportGateProvenance {
                gate: observation.outcome.gate.clone(),
                tree_hash: observation.outcome.tree_hash.clone(),
                status: observation.outcome.status,
                failure_class: observation.outcome.failure_class,
                cache_source: if observation.outcome.cached {
                    ReportGateCacheSource::CacheHit
                } else {
                    ReportGateCacheSource::Executed
                },
                exit_code: observation.outcome.exit_code,
                duration_ms: observation.outcome.duration_ms,
                recorded_at: observation.recorded_at,
                triggered_by: observation
                    .triggered_by
                    .filter(|path| is_safe_repo_relative(path))
                    .map(str::to_string),
            })
            .collect::<Vec<_>>();
        gates.sort_by(|left, right| {
            right
                .recorded_at
                .cmp(&left.recorded_at)
                .then_with(|| left.gate.cmp(&right.gate))
                .then_with(|| left.tree_hash.cmp(&right.tree_hash))
        });
        gates.truncate(REPORT_RECENT_GATE_LIMIT);

        let last_known_failure =
            last_known_failure(self.session, self.events, self.operations, self.gates);

        let mut graph_integrity = self
            .events
            .iter()
            .filter_map(report_graph_integrity_from_event)
            .collect::<Vec<_>>();
        graph_integrity.sort_by(|left, right| {
            right
                .recorded_at
                .cmp(&left.recorded_at)
                .then_with(|| left.tree_hash.cmp(&right.tree_hash))
                .then_with(|| left.policy_digest.cmp(&right.policy_digest))
        });
        graph_integrity.truncate(REPORT_RECENT_GATE_LIMIT);

        ReportSnapshot {
            schema_version: REPORT_SNAPSHOT_SCHEMA_VERSION,
            includes_task: self.include_task,
            build: ReportBuild {
                version: self.build.version.clone(),
                commit: self.build.commit.clone(),
            },
            platform: ReportPlatform {
                os: self.os.to_string(),
                arch: self.arch.to_string(),
            },
            session,
            recent_event_types,
            operations,
            gates,
            graph_integrity,
            last_known_failure,
        }
    }
}

fn report_graph_integrity_from_event(event: &Event) -> Option<ReportGraphIntegrity> {
    if event.kind != crate::events::GRAPH_INTEGRITY_CHECKED {
        return None;
    }
    let payload: serde_json::Value = serde_json::from_str(event.payload_json.as_deref()?).ok()?;
    let status = payload
        .get("status")
        .and_then(serde_json::Value::as_str)
        .and_then(crate::GraphIntegrityStatus::parse)?;
    let tree_hash = payload.get("tree")?.as_str()?.to_string();
    let policy_digest = payload.get("policy")?.as_str()?.to_string();
    let mut changed_paths = payload
        .get("changed_paths")?
        .as_array()?
        .iter()
        .filter_map(serde_json::Value::as_str)
        .filter(|path| is_safe_repo_relative(path))
        .map(str::to_string)
        .collect::<Vec<_>>();
    changed_paths.sort();
    changed_paths.dedup();
    Some(ReportGraphIntegrity {
        session_id: event.session_id,
        status,
        tree_hash,
        policy_digest,
        engine_version: payload
            .get("engine_version")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        changed_paths,
        recorded_at: event.ts,
    })
}
