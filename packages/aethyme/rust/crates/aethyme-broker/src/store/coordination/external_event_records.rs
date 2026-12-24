//! Record and read external events.

use super::*;

impl BrokerStore {
    // ── authenticated external coordination events ─────────────────

    /// Insert one strict normalized event idempotently. The provider/event ID
    /// pair is immutable; a different digest is an identity conflict.
    pub(crate) fn record_external_event(
        &mut self,
        event: &NewExternalEventRecord,
    ) -> Result<(ExternalEventRecord, bool), BrokerError> {
        let tx = self.conn.transaction()?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO external_coordination_events (
                 provider, provider_event_id, event_type, repository,
                 target_branch, pr_number, commit_sha, occurred_at,
                 verification_method, verified_at, normalized_digest, status,
                 session_id, queue_entry_id, received_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                       ?13, ?14, ?15)",
            params![
                event.envelope.provider.as_str(),
                event.envelope.provider_event_id,
                event.envelope.event_type,
                event.envelope.repository,
                event.envelope.target_branch,
                event.envelope.pr_number,
                event.envelope.commit_sha,
                event.envelope.occurred_at,
                event.envelope.verified_source.method.as_str(),
                event.envelope.verified_source.verified_at,
                event.envelope.normalized_digest,
                event.status.as_str(),
                event.session_id,
                event.queue_entry_id,
                event.received_at,
            ],
        )?;
        if inserted > 0 {
            let payload = serde_json::json!({
                "external_event_id": tx.last_insert_rowid(),
                "event_type": event.envelope.event_type,
                "status": event.status.as_str(),
            })
            .to_string();
            insert_event(
                &tx,
                event.received_at,
                "external_event.ingested",
                event.session_id,
                Some(&payload),
            )?;
        }
        tx.commit()?;
        let stored = self
            .external_event_by_identity(
                event.envelope.provider.as_str(),
                &event.envelope.provider_event_id,
            )?
            .expect("inserted or existing external event identity must resolve");
        if stored.normalized_digest != event.envelope.normalized_digest {
            return Err(BrokerError::ExternalEventIdentityConflict {
                provider: event.envelope.provider.as_str().into(),
                event_id: event.envelope.provider_event_id.clone(),
            });
        }
        Ok((stored, inserted == 0))
    }

    pub fn external_event(&self, id: i64) -> Result<Option<ExternalEventRecord>, BrokerError> {
        self.conn
            .query_row(
                &(EXTERNAL_EVENT_SELECT.to_owned() + " WHERE id = ?1"),
                [id],
                external_event_from_row,
            )
            .optional()?
            .transpose()
    }

    pub(in super::super) fn external_event_by_identity(
        &self,
        provider: &str,
        provider_event_id: &str,
    ) -> Result<Option<ExternalEventRecord>, BrokerError> {
        self.conn
            .query_row(
                &(EXTERNAL_EVENT_SELECT.to_owned()
                    + " WHERE provider = ?1 AND provider_event_id = ?2"),
                params![provider, provider_event_id],
                external_event_from_row,
            )
            .optional()?
            .transpose()
    }

    pub fn external_events(
        &self,
        include_all: bool,
    ) -> Result<Vec<ExternalEventRecord>, BrokerError> {
        let sql = if include_all {
            EXTERNAL_EVENT_SELECT.to_owned() + " ORDER BY id DESC LIMIT 500"
        } else {
            EXTERNAL_EVENT_SELECT.to_owned()
                + " WHERE status NOT IN ('advisory_created', 'ignored') ORDER BY id DESC LIMIT 500"
        };
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map([], external_event_from_row)?;
        rows.map(|row| row?).collect()
    }
}
