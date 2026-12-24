//! Move and release a session's accepted checkpoint.

use super::*;

pub(super) fn update_accepted_checkpoint(
    conn: &Connection,
    session_id: i64,
    session_head: &str,
    integration_commit: &str,
    integration_tree: &str,
    queue_entry_id: i64,
    accepted_at: i64,
) -> Result<(), BrokerError> {
    let updated = conn.execute(
        "UPDATE sessions
         SET accepted_session_head = ?2,
             accepted_integration_commit = ?3,
             accepted_integration_tree = ?4,
             accepted_queue_entry_id = ?5,
             accepted_at = ?6,
             updated_at = ?6
         WHERE id = ?1",
        params![
            session_id,
            session_head,
            integration_commit,
            integration_tree,
            queue_entry_id,
            accepted_at,
        ],
    )?;
    if updated != 1 {
        return Err(BrokerError::SessionNotFound(session_id));
    }
    Ok(())
}

pub(super) fn release_checkpoint_pin_in_tx(
    conn: &Connection,
    session_id: i64,
    released_at: i64,
) -> Result<bool, BrokerError> {
    let Some(queue_entry_id) = conn
        .query_row(
            "SELECT accepted_queue_entry_id
             FROM sessions
             WHERE id = ?1 AND status = 'cleaned'
               AND accepted_queue_entry_id IS NOT NULL",
            [session_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(false);
    };
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO gc_checkpoint_pin_releases
             (session_id, queue_entry_id, released_at)
         VALUES (?1, ?2, ?3)",
        params![session_id, queue_entry_id, released_at],
    )?;
    if inserted > 0 {
        let payload = serde_json::json!({
            "session_id": session_id,
            "queue_entry_id": queue_entry_id,
            "committed_work_untouched": true,
            "automatic_terminal_transition": true,
        })
        .to_string();
        insert_event(
            conn,
            released_at,
            "gc.checkpoint_pin_released",
            Some(session_id),
            Some(&payload),
        )?;
    }
    Ok(inserted > 0)
}
