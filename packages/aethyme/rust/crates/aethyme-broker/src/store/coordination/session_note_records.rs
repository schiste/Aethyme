//! Notes addressed to sessions.

use super::*;

impl BrokerStore {
    // ── local session notes ─────────────────────────────────────────

    pub fn record_session_note(
        &mut self,
        sender_session_id: i64,
        recipient_session_id: i64,
        message: &str,
    ) -> Result<SessionNote, BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO session_notes (
                 sender_session_id, recipient_session_id, message, created_at
             ) VALUES (?1, ?2, ?3, ?4)",
            params![sender_session_id, recipient_session_id, message, now],
        )?;
        let id = tx.last_insert_rowid();
        let payload = serde_json::json!({
            "note_id": id,
            "sender_session_id": sender_session_id,
            "recipient_session_id": recipient_session_id,
            "message_bytes": message.len(),
        })
        .to_string();
        insert_event(
            &tx,
            now,
            "session.note.sent",
            Some(recipient_session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        self.session_note(id)?
            .ok_or(BrokerError::SessionNoteNotFound(id))
    }

    pub fn session_note(&self, id: i64) -> Result<Option<SessionNote>, BrokerError> {
        self.conn
            .query_row(
                &(SESSION_NOTE_SELECT.to_owned() + " WHERE id = ?1"),
                [id],
                session_note_from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn session_notes(
        &self,
        recipient_session_id: i64,
    ) -> Result<Vec<SessionNote>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_NOTE_SELECT} WHERE recipient_session_id = ?1 ORDER BY id DESC"
        ))?;
        let rows = stmt.query_map([recipient_session_id], session_note_from_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn unread_session_notes(
        &self,
        recipient_session_id: i64,
    ) -> Result<Vec<SessionNote>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_NOTE_SELECT}
             WHERE recipient_session_id = ?1 AND acknowledged_at IS NULL
             ORDER BY id"
        ))?;
        let rows = stmt.query_map([recipient_session_id], session_note_from_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }
}
