//! Acknowledge session and automation notes.

use super::*;

impl BrokerStore {
    pub fn acknowledge_session_note(&mut self, id: i64) -> Result<SessionNote, BrokerError> {
        let existing = self
            .session_note(id)?
            .ok_or(BrokerError::SessionNoteNotFound(id))?;
        if existing.acknowledged_at.is_some() {
            return Ok(existing);
        }
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE session_notes SET acknowledged_at = ?2
             WHERE id = ?1 AND acknowledged_at IS NULL",
            params![id, now],
        )?;
        let payload = serde_json::json!({
            "note_id": id,
            "sender_session_id": existing.sender_session_id,
            "recipient_session_id": existing.recipient_session_id,
        })
        .to_string();
        insert_event(
            &tx,
            now,
            "session.note.acknowledged",
            Some(existing.recipient_session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        self.session_note(id)?
            .ok_or(BrokerError::SessionNoteNotFound(id))
    }

    pub fn acknowledge_automation_note(
        &mut self,
        id: i64,
    ) -> Result<crate::types::AutomationNote, BrokerError> {
        let existing = self
            .automation_note(id)?
            .ok_or(BrokerError::AutomationNoteNotFound(id))?;
        if existing.acknowledged_at.is_some() {
            return Ok(existing);
        }
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE automation_notes SET acknowledged_at = ?2
             WHERE id = ?1 AND acknowledged_at IS NULL",
            params![id, now],
        )?;
        let payload = serde_json::json!({
            "note_id": id,
            "sender": existing.sender,
            "recipient_session_id": existing.recipient_session_id,
        })
        .to_string();
        insert_event(
            &tx,
            now,
            "automation.note.acknowledged",
            Some(existing.recipient_session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        self.automation_note(id)?
            .ok_or(BrokerError::AutomationNoteNotFound(id))
    }
}
