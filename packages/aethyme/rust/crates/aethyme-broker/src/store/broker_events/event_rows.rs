//! Parse broker event rows.

use super::*;

pub(in super::super) fn broker_event_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<BrokerEvent> {
    let stage: String = row.get(6)?;
    let outcome: String = row.get(7)?;
    let files_json: String = row.get(12)?;
    let metadata_json: String = row.get(13)?;
    Ok(BrokerEvent {
        event_id: row.get(0)?,
        ts_utc: row.get(1)?,
        trace_id: row.get(2)?,
        session_id: row.get(3)?,
        train_id: row.get(4)?,
        jj_change_id: row.get(5)?,
        stage: parse_stage(&stage).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                6,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::other(format!(
                    "unknown broker event stage {stage:?}"
                ))),
            )
        })?,
        outcome: parse_outcome(&outcome).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                7,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::other(format!(
                    "unknown broker event outcome {outcome:?}"
                ))),
            )
        })?,
        duration_ms: row.get(8)?,
        base_target_sha: row.get(9)?,
        head_commit_sha: row.get(10)?,
        files_touched_count: row.get(11)?,
        conflicted_files_json: serde_json::from_str(&files_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                12,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        metadata_json: serde_json::from_str(&metadata_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                13,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
    })
}

fn parse_stage(value: &str) -> Option<BrokerStage> {
    Some(match value {
        "workspace_create" => BrokerStage::WorkspaceCreate,
        "agent_exec" => BrokerStage::AgentExec,
        "rebase_sync" => BrokerStage::RebaseSync,
        "conflict_detected" => BrokerStage::ConflictDetected,
        "conflict_resolved" => BrokerStage::ConflictResolved,
        "gate_run" => BrokerStage::GateRun,
        "train_assemble" => BrokerStage::TrainAssemble,
        "train_bisect" => BrokerStage::TrainBisect,
        "pr_push" => BrokerStage::PrPush,
        _ => return None,
    })
}

fn parse_outcome(value: &str) -> Option<BrokerOutcome> {
    Some(match value {
        "ok" => BrokerOutcome::Ok,
        "conflict" => BrokerOutcome::Conflict,
        "gate_failed" => BrokerOutcome::GateFailed,
        "bisected" => BrokerOutcome::Bisected,
        "timeout" => BrokerOutcome::Timeout,
        "error" => BrokerOutcome::Error,
        _ => return None,
    })
}
