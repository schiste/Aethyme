//! Listing and acknowledging notes.

use super::*;

impl Broker {
    pub fn acknowledge_automation_note(
        &mut self,
        recipient_session_id: i64,
        note_id: i64,
    ) -> Result<crate::types::AutomationNote, BrokerOpError> {
        let recipient = self.store.session(recipient_session_id)?;
        if recipient.status.is_closed() {
            return Err(BrokerOpError::InvalidSessionNote {
                reason: format!("recipient session {recipient_session_id} is closed"),
            });
        }
        let note = self
            .store
            .automation_note(note_id)?
            .ok_or(BrokerError::AutomationNoteNotFound(note_id))?;
        if note.recipient_session_id != recipient_session_id {
            return Err(BrokerOpError::SessionNoteRecipientMismatch {
                session_id: recipient_session_id,
                note_id,
                recipient_session_id: note.recipient_session_id,
            });
        }
        Ok(self.store.acknowledge_automation_note(note_id)?)
    }

    pub fn session_note_list(
        &self,
        recipient_session_id: i64,
    ) -> Result<SessionNoteList, BrokerOpError> {
        self.store.session(recipient_session_id)?;
        let notes = self.store.session_notes(recipient_session_id)?;
        let automation_notes = self.store.automation_notes(recipient_session_id)?;
        let unread_count = notes
            .iter()
            .filter(|note| note.acknowledged_at.is_none())
            .count()
            + automation_notes
                .iter()
                .filter(|note| note.acknowledged_at.is_none())
                .count();
        Ok(SessionNoteList {
            notes,
            automation_notes,
            unread_count,
        })
    }

    pub fn acknowledge_session_note(
        &mut self,
        recipient_session_id: i64,
        note_id: i64,
    ) -> Result<SessionNote, BrokerOpError> {
        let recipient = self.store.session(recipient_session_id)?;
        if recipient.status.is_closed() {
            return Err(BrokerOpError::InvalidSessionNote {
                reason: format!("recipient session {recipient_session_id} is closed"),
            });
        }
        let note = self
            .store
            .session_note(note_id)?
            .ok_or(BrokerError::SessionNoteNotFound(note_id))?;
        if note.recipient_session_id != recipient_session_id {
            return Err(BrokerOpError::SessionNoteRecipientMismatch {
                session_id: recipient_session_id,
                note_id,
                recipient_session_id: note.recipient_session_id,
            });
        }
        Ok(self.store.acknowledge_session_note(note_id)?)
    }
}
