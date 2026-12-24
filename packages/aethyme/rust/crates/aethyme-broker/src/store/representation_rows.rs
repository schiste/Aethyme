//! Representation and pull request watch state projections.

use super::*;

pub(super) const SESSION_REPRESENTATION_SELECT: &str = "SELECT id, session_id, session_head, \
     representing_commit, representing_ref, discovery, pr_number, paths_json, evidence, \
     created_at FROM session_representations";

pub(super) const PR_WATCH_SELECT: &str = "SELECT id, target_branch, pr_number, activity_fingerprint, \
     marker, last_dispatch_at, last_agent_session_id, updated_at FROM pr_watch_state";

pub(super) fn session_representation_from_row(
    row: &rusqlite::Row<'_>,
) -> RowResult<SessionRepresentation> {
    let raw: String = row.get(5)?;
    let Some(discovery) = RepresentationDiscovery::parse(&raw) else {
        return Ok(Err(BrokerError::InvalidRepresentationDiscovery(raw)));
    };
    Ok(Ok(SessionRepresentation {
        id: row.get(0)?,
        session_id: row.get(1)?,
        session_head: row.get(2)?,
        representing_commit: row.get(3)?,
        representing_ref: row.get(4)?,
        discovery,
        pr_number: row.get(6)?,
        paths_json: row.get(7)?,
        evidence: row.get(8)?,
        created_at: row.get(9)?,
    }))
}

pub(super) fn pr_watch_from_row(row: &rusqlite::Row<'_>) -> RowResult<PrWatchState> {
    Ok(Ok(PrWatchState {
        id: row.get(0)?,
        target_branch: row.get(1)?,
        pr_number: row.get(2)?,
        activity_fingerprint: row.get(3)?,
        marker: row.get(4)?,
        last_dispatch_at: row.get(5)?,
        last_agent_session_id: row.get(6)?,
        updated_at: row.get(7)?,
    }))
}
