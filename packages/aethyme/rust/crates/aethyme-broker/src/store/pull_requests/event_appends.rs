//! Append events.

use super::*;

impl BrokerStore {
    /// Record the request and its holder notification together. If the
    /// process stops after commit, the hook can still deliver the note.
    pub(crate) fn append_release_request_with_note(
        &mut self,
        requester: i64,
        holder: i64,
        payload: &str,
    ) -> Result<i64, BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let id = insert_event(
            &tx,
            now,
            crate::events::LEASE_RELEASE_REQUESTED,
            Some(requester),
            Some(payload),
        )?;
        let message = format!(
            "Session {requester} sent you an optional heads-up about a lease (request {id}). No reply is needed and nothing is waiting on you: a lease never stops anyone editing, and the sender keeps working in its own worktree. Release it only if you are done with the path (aethyme broker advanced leases ack {id} --session {holder}); otherwise ignore this note or decline: aethyme broker advanced leases decline {id} --session {holder} --reason \"<reason>\". Details: aethyme broker status --session {holder}."
        );
        let fingerprint = format!("lease-release-request:{id}");
        tx.execute(
            "INSERT INTO automation_notes (sender, recipient_session_id, message, fingerprint, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params!["automation:lease-release", holder, message, fingerprint, now],
        )?;
        let note_id = tx.last_insert_rowid();
        let note_payload = serde_json::json!({"note_id": note_id, "sender": "automation:lease-release", "recipient_session_id": holder, "message_bytes": message.len()}).to_string();
        insert_event(
            &tx,
            now,
            "automation.note.sent",
            Some(holder),
            Some(&note_payload),
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn append_event(
        &mut self,
        kind: &str,
        session_id: Option<i64>,
        payload_json: Option<&str>,
    ) -> Result<i64, BrokerError> {
        let tx = self.conn.transaction()?;
        let id = insert_event(&tx, now_ms(), kind, session_id, payload_json)?;
        tx.commit()?;
        Ok(id)
    }

    /// Newest event timestamp in the log, or 0 when it is empty.
    #[doc(hidden)]
    pub fn newest_event_ts(&self) -> i64 {
        self.conn
            .query_row("SELECT COALESCE(MAX(ts), 0) FROM events", [], |row| {
                row.get(0)
            })
            .expect("events query")
    }
}
