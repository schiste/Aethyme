//! Session and event projections.

use super::*;

pub(super) const SESSION_SELECT: &str = "SELECT id, worktree_path, branch, origin, status, task, \
     diff_base, adoption_base, adopted_head, accepted_session_head, \
     accepted_integration_commit, accepted_integration_tree, accepted_queue_entry_id, \
     accepted_at, repository_schema, deployment_state_digest, aethyme_version, \
     gate_definition_digest, repository_contract_backfilled, pid, command, log_path, \
     exit_code, created_at, updated_at, last_activity_at, cleanup_state, closed_at, \
     cleanup_completed_at, agent_identity, repository_name, tab_name, ai_provider, short_name \
     FROM sessions";

pub(super) fn event_from_row(row: &rusqlite::Row<'_>) -> Result<Event, rusqlite::Error> {
    Ok(Event {
        id: row.get(0)?,
        schema_version: row.get(1)?,
        ts: row.get(2)?,
        kind: row.get(3)?,
        session_id: row.get(4)?,
        payload_json: row.get(5)?,
    })
}

pub(super) fn session_from_row(row: &rusqlite::Row<'_>) -> RowResult<Session> {
    let origin: String = row.get(3)?;
    let stored_status: String = row.get(4)?;
    let cleanup_state: String = row.get(26)?;
    let cleanup_state = SessionCleanupState::parse(&cleanup_state);
    let repository_schema: Option<u32> = row.get(14)?;
    let deployment_state_digest: Option<String> = row.get(15)?;
    let aethyme_version: Option<String> = row.get(16)?;
    let gate_definition_digest: Option<String> = row.get(17)?;
    let repository_contract_backfilled: bool = row.get(18)?;
    let repository_contract = deployment_state_digest.zip(aethyme_version).map(
        |(deployment_state_digest, aethyme_version)| crate::RepositoryContract {
            repository_schema,
            deployment_state_digest,
            aethyme_version,
            gate_definition_digest,
            backfilled: repository_contract_backfilled,
        },
    );
    Ok((|| {
        let cleanup_state = cleanup_state?;
        Ok(Session {
            id: row.get(0)?,
            worktree_path: row.get(1)?,
            branch: row.get(2)?,
            origin: SessionOrigin::parse(&origin)?,
            status: match cleanup_state {
                SessionCleanupState::Closed => SessionStatus::Closed,
                SessionCleanupState::Cleaned => SessionStatus::Cleaned,
                SessionCleanupState::Open => SessionStatus::parse(&stored_status)?,
            },
            cleanup_state,
            closed_at: row.get(27)?,
            cleanup_completed_at: row.get(28)?,
            agent_identity: row.get(29)?,
            repository_name: row.get(30)?,
            tab_name: row.get(31)?,
            ai_provider: row.get(32)?,
            short_name: row.get(33)?,
            task: row.get(5)?,
            diff_base: row.get(6)?,
            adoption_base: row.get(7)?,
            adopted_head: row.get(8)?,
            accepted_session_head: row.get(9)?,
            accepted_integration_commit: row.get(10)?,
            accepted_integration_tree: row.get(11)?,
            accepted_queue_entry_id: row.get(12)?,
            accepted_at: row.get(13)?,
            repository_contract,
            pid: row.get(19)?,
            command: row.get(20)?,
            log_path: row.get(21)?,
            exit_code: row.get(22)?,
            created_at: row.get(23)?,
            updated_at: row.get(24)?,
            last_activity_at: row.get(25)?,
        })
    })())
}
