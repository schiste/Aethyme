//! The last known failure.

use super::*;

pub(super) fn last_known_failure(
    session: Option<&Session>,
    events: &[Event],
    operations: &[CoordinatedOperation],
    gates: &[ReportGateObservation<'_>],
) -> Option<ReportLastFailure> {
    let mut candidates = Vec::new();
    let mut command_outcomes = BTreeMap::<(Option<i64>, String), &Event>::new();
    for event in events {
        if !matches!(
            event.kind.as_str(),
            crate::events::BROKER_COMMAND_FAILED | crate::events::BROKER_COMMAND_SUCCEEDED
        ) {
            continue;
        }
        let Some(payload) = event
            .payload_json
            .as_deref()
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
        else {
            continue;
        };
        let Some(surface) = payload
            .get("command_surface")
            .and_then(serde_json::Value::as_str)
            .filter(|surface| safe_command_surface(surface))
        else {
            continue;
        };
        let key = (event.session_id, surface.to_string());
        if command_outcomes
            .get(&key)
            .is_none_or(|current| event.id > current.id)
        {
            command_outcomes.insert(key, event);
        }
    }
    for ((session_id, command_surface), event) in command_outcomes {
        if event.kind != crate::events::BROKER_COMMAND_FAILED {
            continue;
        }
        let Some(payload) = event
            .payload_json
            .as_deref()
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
        else {
            continue;
        };
        let Some(failure_class) = payload
            .get("failure_class")
            .and_then(serde_json::Value::as_str)
            .filter(|class| safe_failure_class(class))
        else {
            continue;
        };
        let Some(exit_code) = payload
            .get("exit_code")
            .and_then(serde_json::Value::as_u64)
            .and_then(|code| u8::try_from(code).ok())
        else {
            continue;
        };
        let operation_id = payload
            .get("operation_id")
            .and_then(serde_json::Value::as_i64);
        let queue_entry_id = payload
            .get("queue_entry_id")
            .and_then(serde_json::Value::as_i64);
        candidates.push(FailureCandidate {
            recorded_at: event.ts,
            source_rank: 3,
            stable_key: format!("{session_id:?}:{command_surface}"),
            failure: ReportLastFailure::BrokerCommand {
                command_surface,
                failure_class: failure_class.to_string(),
                session_id,
                operation_id,
                queue_entry_id,
                recorded_at: event.ts,
                exit_code,
            },
        });
    }
    if let Some(session) = session
        && let Some(exit_code) = session.exit_code.filter(|code| *code != 0)
    {
        candidates.push(FailureCandidate {
            recorded_at: session.updated_at,
            source_rank: 0,
            stable_key: session.id.to_string(),
            failure: ReportLastFailure::Session {
                session_id: session.id,
                recorded_at: session.updated_at,
                exit_code,
            },
        });
    }

    for operation in operations {
        if !operation_failed(operation) {
            continue;
        }
        let recorded_at = operation.finished_at.unwrap_or(operation.updated_at);
        candidates.push(FailureCandidate {
            recorded_at,
            source_rank: 1,
            stable_key: operation.id.to_string(),
            failure: ReportLastFailure::Operation {
                operation_id: operation.id,
                recorded_at,
                status: operation.status,
                exit_code: operation.exit_code,
            },
        });
    }

    for observation in gates {
        if !gate_failed(observation.outcome) {
            continue;
        }
        candidates.push(FailureCandidate {
            recorded_at: observation.recorded_at,
            source_rank: 2,
            stable_key: format!(
                "{}:{}",
                observation.outcome.gate, observation.outcome.tree_hash
            ),
            failure: ReportLastFailure::Gate {
                gate: observation.outcome.gate.clone(),
                tree_hash: observation.outcome.tree_hash.clone(),
                recorded_at: observation.recorded_at,
                status: observation.outcome.status,
                failure_class: observation.outcome.failure_class,
                exit_code: observation.outcome.exit_code,
                cache_source: if observation.outcome.cached {
                    ReportGateCacheSource::CacheHit
                } else {
                    ReportGateCacheSource::Executed
                },
            },
        });
    }

    candidates
        .into_iter()
        .max_by(compare_failure_candidates)
        .map(|candidate| candidate.failure)
}
