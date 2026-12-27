//! Session and automation note projections.

use super::*;

pub(super) const AUTOMATION_NOTE_SELECT: &str = "SELECT id, sender, recipient_session_id, message, \
     fingerprint, created_at, acknowledged_at FROM automation_notes";

pub(super) const SESSION_NOTE_SELECT: &str = "SELECT id, sender_session_id, recipient_session_id, message, \
     created_at, acknowledged_at FROM session_notes";

pub(super) fn automation_note_from_row(
    row: &rusqlite::Row<'_>,
) -> Result<crate::types::AutomationNote, rusqlite::Error> {
    Ok(crate::types::AutomationNote {
        id: row.get(0)?,
        sender: row.get(1)?,
        recipient_session_id: row.get(2)?,
        message: row.get(3)?,
        fingerprint: row.get(4)?,
        created_at: row.get(5)?,
        acknowledged_at: row.get(6)?,
    })
}

pub(super) fn session_note_from_row(
    row: &rusqlite::Row<'_>,
) -> Result<SessionNote, rusqlite::Error> {
    Ok(SessionNote {
        id: row.get(0)?,
        sender_session_id: row.get(1)?,
        recipient_session_id: row.get(2)?,
        message: row.get(3)?,
        created_at: row.get(4)?,
        acknowledged_at: row.get(5)?,
    })
}
